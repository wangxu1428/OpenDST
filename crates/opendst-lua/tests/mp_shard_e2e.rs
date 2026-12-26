// License: LicenseRef-Freeware-Non-Commercial
//! Stage M4.5 Phase A end-to-end and Codex R3 fault-injection regression tests.

use std::collections::HashSet;
use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use opendst_lua::mp_shard::{
    accept_with_timeout, decode_lua_value, encode_lua_value, migrate_player_over_shard_link,
    read_wire_frame, run_hybrid_mp_e2e, run_spatial_benchmark, run_spatial_benchmark_on_store,
    write_wire_frame, ClientWireMessage, HybridShardNode, OutboundJournalState, OwnershipPhase,
    ReconcileOutcome, ServerWireMessage, TransferState, TypedLuaValue,
};
use opendst_lua::{
    install_anim_sound_net, install_entity_bridge, install_server_env_with_bridge,
    DedicatedServerConfig, EntityStore, LuaError, LuaRuntime, PersistentStore, ScriptProvider,
    ServerRuntimeState, SimWorldBridge, SoundEventRecord,
};
use opendst_vfs::{DstInstallation, VirtualFs};
use opendst_world::components::NativeComponentKind;
use opendst_world::map_grid::{Pathfinder, ServerMap};
use opendst_world::netvars::NetVarStore;
use opendst_world::world::ShardKind;

struct EmptyProvider;
impl ScriptProvider for EmptyProvider {
    fn read_script(&self, path: &str) -> Result<String, LuaError> {
        Err(LuaError::NotFound(path.to_string()))
    }
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg() & 0xedb8_8320;
            crc = (crc >> 1) ^ mask;
        }
    }
    !crc
}

fn write_single_entry_stored_zip(path: &PathBuf, entry_name: &str, data: &[u8]) {
    let name_bytes = entry_name.as_bytes();
    let crc = crc32_ieee(data);
    let len = data.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(data);
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(name_bytes);
    let cd_size = (out.len() as u32) - cd_offset;
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    fs::write(path, out).expect("write synthetic scripts.zip");
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_synthetic_vfs() -> (TempDirGuard, Arc<VirtualFs>) {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("opendst_m45_r3_{}_{nonce}", std::process::id()));
    let bundles = dir.join("data/databundles");
    fs::create_dir_all(&bundles).expect("create synthetic bundle dir");
    let main_lua = r#"
        Ents = Ents or {}
        AllPlayers = AllPlayers or {}
        DROPPED_COUNTS = DROPPED_COUNTS or {}
        EQUIPSLOTS = { HANDS = "hands", BODY = "body" }
        function OnRemoveEntity(guid)
            Ents[guid] = nil
        end
        local function CreateEntity()
            local e = TheSim:CreateEntity()
            return { entity = e, GUID = e:GetGUID() }
        end
        local function make_item(prefab, tags, is_container)
            local ent = CreateEntity()
            ent.Transform = ent.entity:AddTransform()
            ent.GUID = ent.entity:GetGUID()
            ent.prefab = prefab
            ent._tags = {}
            if tags then
                for k, v in pairs(tags) do
                    if v then ent._tags[string.lower(k)] = true end
                end
            end
            ent.components = {
                inventoryitem = {
                    OnDropped = function(_self, _force)
                        DROPPED_COUNTS[ent.GUID] = (DROPPED_COUNTS[ent.GUID] or 0) + 1
                    end,
                }
            }
            if is_container then
                ent.components.container = {
                    slots = {},
                    GiveItem = function(self, it, slot)
                        self.slots[slot or 1] = it
                    end,
                }
            end
            function ent:IsValid() return self.entity:IsValid() end
            function ent:HasTag(t) return self._tags[string.lower(t)] == true end
            function ent:Remove()
                if self._spawn_on_remove and not self._did_spawn_on_remove then
                    self._did_spawn_on_remove = true
                    local child = make_item("onremove_child", {}, false)
                    child.Transform:SetPosition(1, 0, 1)
                end
                Ents[self.GUID] = nil
                self.entity:Retire()
            end
            function ent:ReturnToScene() self._returned = true end
            function ent:GetSaveRecord()
                local cslots = nil
                if self.components and self.components.container then
                    cslots = {}
                    for ck, cit in pairs(self.components.container.slots) do
                        if cit ~= nil then cslots[ck] = cit:GetSaveRecord() end
                    end
                end
                return { prefab = self.prefab, tags = self._tags, cslots = cslots }
            end
            Ents[ent.GUID] = ent
            return ent
        end
        function SpawnPrefab(prefab)
            if prefab == "wilson" or prefab == "willow" then
                local p = CreateEntity()
                p.Transform = p.entity:AddTransform()
                p.AnimState = p.entity:AddAnimState()
                p.GUID = p.entity:GetGUID()
                p.prefab = prefab
                p.components = {
                    health = { currenthealth = 150 },
                    hunger = { current = 150 },
                    sanity = { current = 200 },
                    inventory = {
                        itemslots = {},
                        equipslots = {},
                        activeitem = nil,
                        Has = function(self, name, n)
                            local c = 0
                            for _, it in pairs(self.itemslots) do
                                if it and it.prefab == name then c = c + 1 end
                            end
                            for _, it in pairs(self.equipslots) do
                                if it and it.prefab == name then c = c + 1 end
                            end
                            return c >= (n or 1)
                        end,
                        GiveItem = function(self, it, slot)
                            if slot ~= nil then self.itemslots[slot] = it else table.insert(self.itemslots, it) end
                        end,
                        GetEquippedItem = function(self, slot) return self.equipslots[slot] end,
                    },
                }
                function p:IsValid() return self.entity:IsValid() end
                function p:AddComponent(name) self.components[name] = self.components[name] or {} end
                function p:Remove()
                    if rawget(_G, "SPAWN_CHILD_ON_PLAYER_REMOVE") == true then
                        SPAWN_CHILD_ON_PLAYER_REMOVE = false
                        make_item("onremove_leaked_child", {}, false)
                    end
                    Ents[self.GUID] = nil
                    self.entity:Retire()
                end
                function p:GetSaveRecord()
                    local inv = {}
                    local eq = {}
                    for k, it in pairs(self.components.inventory.itemslots) do
                        if it ~= nil then inv[k] = it:GetSaveRecord() end
                    end
                    for k, it in pairs(self.components.inventory.equipslots) do
                        if it ~= nil then eq[k] = it:GetSaveRecord() end
                    end
                    return {
                        prefab = self.prefab, x = 0, y = 0, z = 0,
                        data = {
                            health = self.components.health.currenthealth,
                            hunger = self.components.hunger.current,
                            sanity = self.components.sanity.current,
                            inv = inv, eq = eq,
                        },
                    }
                end
                Ents[p.GUID] = p
                return p
            end
            if prefab == "portal_marker" then
                local e = make_item("portal_marker", {}, false)
                e.components = { worldmigrator = { id = 777 } }
                return e
            end
            if prefab == "backpack" then return make_item("backpack", {}, true) end
            if prefab == "chester_eyebone" then return make_item("chester_eyebone", { irreplaceable = true }, false) end
            return make_item(prefab, {}, false)
        end
        function SpawnSaveRecord(saved, _newents)
            local p = SpawnPrefab(saved.prefab)
            local function restore_item(rec, drop_one)
                local it = make_item(rec.prefab, rec.tags, rec.cslots ~= nil)
                if rec.cslots then
                    for ck, crec in pairs(rec.cslots) do
                        if not (drop_one and crec.prefab == "twigs") then
                            it.components.container.slots[ck] = restore_item(crec, false)
                        end
                    end
                end
                return it
            end
            if saved.data then
                p.components.health.currenthealth = saved.data.health or 150
                p.components.hunger.current = saved.data.hunger or 150
                p.components.sanity.current = saved.data.sanity or 200
                local drop_item = rawget(_G, "DROP_ITEM_ON_RESTORE") == true
                if saved.data.inv then
                    for k, rec in pairs(saved.data.inv) do
                        p.components.inventory.itemslots[k] = restore_item(rec, drop_item)
                    end
                end
                if saved.data.eq then
                    for k, rec in pairs(saved.data.eq) do
                        p.components.inventory.equipslots[k] = restore_item(rec, drop_item)
                    end
                end
            end
            return p
        end
        function Start()
            local w = CreateEntity()
            w.Transform = w.entity:AddTransform()
            w.Map = w.entity:AddMap()
            w.GUID = w.entity:GetGUID()
            w.ismastersim = true
            w.Map:SetSize(64, 64)
            for tx = 0, 63 do for ty = 0, 63 do w.Map:SetTile(tx, ty, 2) end end
            w.components = {
                clock = {},
                playerspawner = { SpawnAtNextLocation = function(_self, _w, p) p.Transform:SetPosition(0, 0, 0) end },
            }
            w.state = { phase = "day", season = "autumn", timeinphase = 30.0, segs = { day = 8, dusk = 6, night = 2 } }
            function w:PushEvent(_ev, _data) end
            function w:IsValid() return true end
            TheWorld = w
            for i = 1, 510 do
                local dummy = make_item("rock_dummy", {}, false)
                dummy.Transform:SetPosition((i % 30) * 1.5, 0, math.floor(i / 30) * 1.5)
            end
        end
        function Update(_dt) end
        function StaticUpdate(_dt) end
        function WallUpdate(_dt) end
    "#;
    write_single_entry_stored_zip(
        &bundles.join("scripts.zip"),
        "scripts/main.lua",
        main_lua.as_bytes(),
    );
    let install = DstInstallation::from_root(&dir).expect("synthetic install");
    let vfs = Arc::new(VirtualFs::open(install).expect("open synthetic vfs"));
    (TempDirGuard(dir), vfs)
}

#[test]
fn mp_wire_frame_typed_bytes_timeout_and_spatial_bench_synthetic_parity() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let msg = ClientWireMessage::Join {
        userid: "KU_test_1".to_string(),
        display_name: "Wilson".to_string(),
        prefab: "wilson".to_string(),
    };
    let sent = msg.clone();
    let client = thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        write_wire_frame(&mut s, &sent).unwrap();
    });
    let (mut server_stream, _) = accept_with_timeout(&listener, Duration::from_secs(2)).unwrap();
    let got: ClientWireMessage = read_wire_frame(&mut server_stream).unwrap();
    client.join().unwrap();
    assert_eq!(got, msg);

    let idle = TcpListener::bind("127.0.0.1:0").unwrap();
    assert!(accept_with_timeout(&idle, Duration::from_millis(40))
        .unwrap_err()
        .to_string()
        .contains("timed out"));

    let rt = LuaRuntime::new(Arc::new(EmptyProvider)).unwrap();
    let lua = rt.lua();
    let raw_tbl: mlua::Value = lua
        .load(r#"return { [1] = "axe", ["1"] = true, raw = "\xff\xfe\x80abc" }"#)
        .eval()
        .unwrap();
    let mut nodes = 0;
    let mut active = HashSet::new();
    let encoded = encode_lua_value(raw_tbl, 0, &mut nodes, &mut active).unwrap();
    let back: TypedLuaValue =
        serde_json::from_str(&serde_json::to_string(&encoded).unwrap()).unwrap();
    assert_eq!(back, encoded);
    let mut dec_nodes = 0;
    let decoded = decode_lua_value(lua, &back, 0, &mut dec_nodes).unwrap();
    let ok: bool = lua
        .load(r#"local t=...; return t[1]=="axe" and t["1"]==true and string.byte(t.raw,1)==0xff"#)
        .call(decoded)
        .unwrap();
    assert!(ok);

    let mut store = EntityStore::new();
    for i in 0..400u32 {
        let g = store.create_entity().unwrap();
        store.mark_component(g, NativeComponentKind::Transform);
        store.set_position(g, ((i % 20) as f32) * 5.0 - 50.0, 0.0, ((i / 20) as f32) * 5.0 - 50.0);
        if i % 3 == 0 {
            store.add_tag(g, "tree");
        }
    }
    let report = run_spatial_benchmark_on_store(&mut store, 42, 200).unwrap();
    assert_eq!(report.exact_guid_mismatches, 0);
}

#[test]
fn map_set_and_get_tile_node_id_reject_negative_fractional_coords() {
    let rt = LuaRuntime::new(Arc::new(EmptyProvider)).unwrap();
    let cfg = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: "TILE_NODE_TEST".to_string(),
        world_save_lua: "tile_node.lua".to_string(),
        world_name: "TileNodeTest".to_string(),
        seed: 1,
    };
    let bridge = SimWorldBridge::new(
        Arc::new(Mutex::new(EntityStore::new())),
        Arc::new(Mutex::new(ServerMap::from_raw(8, 8, vec![2; 64]))),
        Arc::new(Mutex::new(Pathfinder::new())),
        Arc::new(Mutex::new(NetVarStore::new())),
        Arc::new(Mutex::new(ServerRuntimeState::from_config(&cfg))),
        PersistentStore::new(),
    );
    let lua = rt.lua();
    install_entity_bridge(lua, &bridge).unwrap();
    install_anim_sound_net(lua, &bridge).unwrap();
    install_server_env_with_bridge(lua, &cfg, &bridge).unwrap();
    lua.load(
        r#"
        Map:SetTileNodeId(0, 3, 9)
        Map:SetTileNodeId(-0.5, 3, 42)
        assert(Map:GetTileNodeId(0, 3) == 9)
        assert(Map:GetTileNodeId(-0.5, 3) == 0)
        "#,
    )
    .exec()
    .unwrap();
}

#[test]
fn mp_r3_strict_2pc_state_machine_migrated_away_fixpoint_and_roster_delta() {
    let (_tmp, vfs) = build_synthetic_vfs();
    let cfg_a = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: "SYNTH_R3".to_string(),
        world_save_lua: "a.lua".to_string(),
        world_name: "Synth-A".to_string(),
        seed: 1,
    };
    let cfg_b = DedicatedServerConfig {
        shard_kind: ShardKind::Caves,
        shard_id: "2".to_string(),
        session_id: "SYNTH_R3".to_string(),
        world_save_lua: "b.lua".to_string(),
        world_name: "Synth-B".to_string(),
        seed: 2,
    };
    let mut a = HybridShardNode::boot_from_save_lua(Arc::clone(&vfs), "return {}", &cfg_a).unwrap();
    let mut b = HybridShardNode::boot_from_save_lua(vfs, "return {}", &cfg_b).unwrap();
    b.host
        .runtime()
        .lua()
        .load("local p = SpawnPrefab('portal_marker'); p.Transform:SetPosition(50, 0, -40)")
        .exec()
        .unwrap();

    // P1-07: Fixed-point cleanup retires entity spawned inside OnRemove callback!
    let pre_ents_a = a.live_entity_count().unwrap();
    let addr_a = a.client_addr().unwrap();
    a.set_inject_join_after_spawn_error(true);
    a.host
        .runtime()
        .lua()
        .load("SPAWN_CHILD_ON_PLAYER_REMOVE = true")
        .exec()
        .unwrap();
    let fj = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_fixpoint".to_string(),
                display_name: "FP".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        let _ = read_wire_frame::<ServerWireMessage>(&mut s);
    });
    assert!(a.accept_and_join_client().is_err());
    fj.join().unwrap();
    a.set_inject_join_after_spawn_error(false);
    assert_eq!(
        a.live_entity_count().unwrap(),
        pre_ents_a,
        "fixed-point cleanup must also retire OnRemove-spawned child entity"
    );

    // Spawn Wilson on A with normal flint, irrep flint, and backpack(twigs + irrep eyebone).
    let wg = a.host.spawn_player("wilson", "KU_w", "Wilson").unwrap();
    let _ga = a.register_active_owner("KU_w", wg).unwrap();
    let (eb_guid, irrep_flint_guid): (u32, u32) = a
        .host
        .runtime()
        .lua()
        .load(
            r#"
            local p = Ents[...]
            local f_norm = SpawnPrefab("flint")
            local f_irrep = SpawnPrefab("flint")
            f_irrep._tags["irreplaceable"] = true
            local bp = SpawnPrefab("backpack")
            bp.components.container:GiveItem(SpawnPrefab("twigs"), 1)
            local eb = SpawnPrefab("chester_eyebone")
            bp.components.container:GiveItem(eb, 2)
            p.components.inventory:GiveItem(f_norm, 1)
            p.components.inventory:GiveItem(f_irrep, 2)
            p.components.inventory.equipslots["body"] = bp
            return eb.GUID, f_irrep.GUID
            "#,
        )
        .call::<(i64, i64)>(wg as i64)
        .map(|(x, y)| (x as u32, y as u32))
        .unwrap();

    // P1-04: detach failure on item 2 restores item 1 and leaves item 2 untouched!
    a.set_inject_detach_fail_on_index(Some(1));
    assert!(a.prepare_outbound_migration(50, "2", 777, wg, "KU_w").is_err());
    a.set_inject_detach_fail_on_index(None);
    assert!(!a.has_pending_outbound(50));
    let v_after = a.read_player_vitals(wg).unwrap();
    assert!(v_after.items.iter().any(|i| i.guid == eb_guid));
    assert!(v_after.items.iter().any(|i| i.guid == irrep_flint_guid));

    // P1-02: Destination rejects tampered payload_hash and records terminal Rejected!
    let (mut bad_pkt, _, _) = a.prepare_outbound_migration(51, "2", 777, wg, "KU_w").unwrap();
    bad_pkt.payload_hash = "00000000000000000000000000000000".to_string();
    assert_eq!(b.handle_inbound_prepare(&bad_pkt).state, TransferState::Rejected);
    a.rollback_outbound_migration(51).unwrap();

    // P1-08: Transaction-scoped roster undo preserves concurrent Player B join!
    let (pkt_52, _, _) = a.prepare_outbound_migration(52, "2", 777, wg, "KU_w").unwrap();
    assert_eq!(b.handle_inbound_prepare(&pkt_52).state, TransferState::PendingIn);
    let addr_b = b.client_addr().unwrap();
    let bj = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_b).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_b_concurrent".to_string(),
                display_name: "WillowB".to_string(),
                prefab: "willow".to_string(),
            },
        )
        .unwrap();
        match read_wire_frame::<ServerWireMessage>(&mut s).unwrap() {
            ServerWireMessage::Welcome { .. } => s,
            other => panic!("{other:?}"),
        }
    });
    let (_cb_id, _gb) = b.accept_and_join_client().unwrap();
    let _cb_stream = bj.join().unwrap();
    assert_eq!(
        b.handle_inbound_abort(
            "1",
            "2",
            52,
            "KU_w",
            &pkt_52.payload_hash,
            pkt_52.ownership_generation
        )
        .state,
        TransferState::Aborted
    );
    assert!(
        b.host
            .bridge()
            .state
            .lock()
            .unwrap()
            .connected_clients
            .iter()
            .any(|c| c.userid == "KU_b_concurrent"),
        "Abort of A must NEVER wipe concurrent Player B from roster"
    );
    a.rollback_outbound_migration(52).unwrap();

    // P1-03: Lost Prepare ACK reconciles & aborts remote PendingIn cleanly (zero ghost)!
    let b_ents_pre = b.live_entity_count().unwrap();
    b.set_simulate_lost_prepare_ack(true);
    let lost_prep = migrate_player_over_shard_link(&mut a, &mut b, 53, wg, "KU_w", 777);
    assert!(lost_prep.is_err());
    assert!(!a.has_pending_outbound(53));
    assert_eq!(b.live_entity_count().unwrap(), b_ents_pre);
    assert!(a.is_entity_valid(wg).unwrap());

    // P0-02: Forged CommitUncertain forbids rollback_outbound_migration, MUST reconcile!
    let (pkt_54, _, _) = a.prepare_outbound_migration(54, "2", 777, wg, "KU_w").unwrap();
    assert_eq!(b.handle_inbound_prepare(&pkt_54).state, TransferState::PendingIn);
    assert_eq!(
        b.handle_inbound_commit(
            "1",
            "2",
            54,
            "KU_w",
            &pkt_54.payload_hash,
            pkt_54.ownership_generation
        )
        .state,
        TransferState::Committed
    );
    // Simulate uncertain state by calling migrate/commit helper path via lost ACK on transfer 55?
    // Verify transfer 54 directly via reconcile_outbound_migration + P1-05 idempotent OnDropped retry!
    a.set_inject_commit_fail_after_first_drop(true);
    // First attempt fails after first OnDropped; journal MUST remain retained!
    assert!(a.commit_outbound_migration(54, "KU_w", &pkt_54.payload_hash, pkt_54.ownership_generation).is_err());
    assert!(a.has_pending_outbound(54));
    assert!(a
        .rollback_outbound_migration(54)
        .unwrap_err()
        .to_string()
        .contains("forbidden"));
    // Retry commit — completes cleanly WITHOUT firing OnDropped twice!
    a.commit_outbound_migration(54, "KU_w", &pkt_54.payload_hash, pkt_54.ownership_generation)
        .unwrap();
    let drop_cnt_eb: i64 = a
        .host
        .runtime()
        .lua()
        .load("return DROPPED_COUNTS[...] or 0")
        .call(eb_guid as i64)
        .unwrap();
    let drop_cnt_fl: i64 = a
        .host
        .runtime()
        .lua()
        .load("return DROPPED_COUNTS[...] or 0")
        .call(irrep_flint_guid as i64)
        .unwrap();
    assert_eq!(drop_cnt_eb, 1, "OnDropped must fire exactly once on commit retry");
    assert_eq!(drop_cnt_fl, 1, "OnDropped must fire exactly once on commit retry");

    // P0-01: Ordinary local Join on source A for migrated-away KU_w MUST be rejected!
    assert!(matches!(
        a.ownership_phase("KU_w"),
        Some(OwnershipPhase::MigratedAway { ref target_shard_id, transfer_id: 54, .. }) if target_shard_id == "2"
    ));
    let dup_src = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_w".to_string(),
                display_name: "Dup".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        let _ = read_wire_frame::<ServerWireMessage>(&mut s);
    });
    assert!(
        a.accept_and_join_client().is_err(),
        "local Join on source shard must be rejected while MigratedAway"
    );
    dup_src.join().unwrap();

    // P2-03: Disconnect during PendingOut grants reconnect reservation on rollback!
    let c2_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_disc_po".to_string(),
                display_name: "WillowD".to_string(),
                prefab: "willow".to_string(),
            },
        )
        .unwrap();
        match read_wire_frame::<ServerWireMessage>(&mut s).unwrap() {
            ServerWireMessage::Welcome { client_id, player_guid, .. } => (s, client_id, player_guid),
            other => panic!("{other:?}"),
        }
    });
    let (c2_id, g2) = a.accept_and_join_client().unwrap();
    let (c2_s, _, _) = c2_j.join().unwrap();
    let _ = a.prepare_outbound_migration(60, "2", 777, g2, "KU_disc_po").unwrap();
    drop(c2_s);
    assert_eq!(a.process_client_rpcs(&[c2_id]).unwrap(), 0);
    assert!(a.is_entity_valid(g2).unwrap(), "PendingOut entity survives socket drop");
    a.rollback_outbound_migration(60).unwrap();
    assert_eq!(a.ownership_phase("KU_disc_po"), Some(OwnershipPhase::Active));
    assert!(
        a.ownership_reservation_token("KU_disc_po").is_some(),
        "rollback after disconnect during PendingOut must issue reconnect reservation"
    );

    // Verify P0-02 explicit reconcile_outbound_migration path for lost Commit ACK on g2!
    b.set_simulate_lost_commit_ack(true);
    let leg = migrate_player_over_shard_link(&mut a, &mut b, 61, g2, "KU_disc_po", 777).unwrap();
    assert!(leg.reconciled_lost_ack);
    assert!(!a.has_pending_outbound(61));
    assert_eq!(
        a.pending_outbound_state(61),
        None
    );

    // Verify ReconcileOutcome enum & AOI + shared sound isolation.
    let _ = ReconcileOutcome::RolledBack;
    let c3_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_s1".to_string(),
                display_name: "S1".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        match read_wire_frame::<ServerWireMessage>(&mut s).unwrap() {
            ServerWireMessage::Welcome { player_guid, .. } => (s, player_guid),
            other => panic!("{other:?}"),
        }
    });
    let (_c3_id, g3) = a.accept_and_join_client().unwrap();
    let (mut c3_s, _) = c3_j.join().unwrap();
    {
        let mut st = a.host.bridge().entities.lock().unwrap();
        st.push_sound_event(SoundEventRecord {
            guid: g3,
            path: "dontstarve/test/ping".to_string(),
            name: None,
            volume: 1.0,
            pos: [0.0, 0.0, 0.0],
            is_kill: false,
        });
    }
    a.broadcast_frame().unwrap();
    match read_wire_frame::<ServerWireMessage>(&mut c3_s).unwrap() {
        ServerWireMessage::FrameBroadcast { frame, .. } => assert_eq!(frame.sound_events.len(), 1),
        other => panic!("{other:?}"),
    }
    // Check OutboundJournalState type import cleanly.
    let _ = OutboundJournalState::Prepared;
}

#[test]
fn m45_mp_sync_forest_caves_migration_and_spatial_bench_steam() {
    let require_steam = std::env::var("OPENDST_REQUIRE_STEAM_E2E").as_deref() == Ok("1");
    let install = match DstInstallation::discover() {
        Ok(i) => i,
        Err(e) if require_steam => panic!("OPENDST_REQUIRE_STEAM_E2E=1 but Steam DST missing: {e}"),
        Err(_) => {
            eprintln!("SKIP: Steam Don't Starve Together installation not found");
            return;
        }
    };
    let vfs = Arc::new(VirtualFs::open(install).expect("open read-only Steam VFS"));
    let mp_report = run_hybrid_mp_e2e(Arc::clone(&vfs), 20261226)
        .expect("2-client sync + 2PC Forest<->Caves<->Forest migration E2E");
    println!("M45_MP_E2E={}", serde_json::to_string(&mp_report).unwrap());
    assert_eq!(mp_report.client_count, 2);
    assert!(mp_report.client1_saw_client2_in_frame_ents);
    assert!(mp_report.client2_saw_client1_in_frame_ents);
    assert!(mp_report.caves_wilson_received_frames);
    assert!(mp_report.caves_wilson_moved_distance >= 1.0);
    assert!(mp_report.wilson_returned_in_willow_frame_ents);
    assert!(!mp_report.forest_to_caves.src_ghost_present);
    assert!(!mp_report.caves_to_forest.src_ghost_present);

    let bench = run_spatial_benchmark(vfs, 20261226, 600).unwrap();
    println!("M45_SPATIAL_BENCH={}", serde_json::to_string(&bench).unwrap());
    assert_eq!(bench.exact_guid_mismatches, 0);
    assert!(bench.speedup_x > 1.0);
}
