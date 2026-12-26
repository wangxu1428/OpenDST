// License: LicenseRef-Freeware-Non-Commercial
//! Stage M4.5 Phase A end-to-end and Codex R3/R4 fault-injection regression tests.

use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use opendst_lua::mp_shard::{
    accept_with_timeout, decode_lua_value, encode_lua_value, migrate_player_over_shard_link,
    read_wire_frame, read_wire_frame_deadline, run_hybrid_mp_e2e, run_spatial_benchmark,
    run_spatial_benchmark_on_store, write_wire_frame, write_wire_frame_deadline_progress,
    ClientWireMessage, DropCallbackState, HybridShardNode, OutboundJournalState, OwnershipPhase,
    ReconcileOutcome, ServerWireMessage, ShardLinkMessage, TransferState, TypedLuaValue,
    DEFAULT_MP_CULL_RADIUS,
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
        MS_PLAYERSPAWN_COUNT = MS_PLAYERSPAWN_COUNT or 0
        THROW_ON_DROPPED_GUID = nil
        THROW_ON_REMOVE_ONCE_GUID = nil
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
            ent.entity:SetPrefabName(prefab)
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
                        if rawget(_G, "THROW_ON_DROPPED_GUID") == ent.GUID then
                            THROW_ON_DROPPED_GUID = nil
                            error("injected throw inside OnDropped", 0)
                        end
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
                if rawget(_G, "THROW_ON_REMOVE_ONCE_GUID") == self.GUID then
                    THROW_ON_REMOVE_ONCE_GUID = nil
                    error("injected throw inside item Remove", 0)
                end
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
                p.entity:SetPrefabName(prefab)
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
            function w:PushEvent(ev, data)
                if ev == "ms_playerspawn" then
                    MS_PLAYERSPAWN_COUNT = (MS_PLAYERSPAWN_COUNT or 0) + 1
                    if rawget(_G, "SPAWN_TWIG_ON_MS_PLAYERSPAWN_THROW") == true then
                        SPAWN_TWIG_ON_MS_PLAYERSPAWN_THROW = false
                        local t = make_item("twigs", {}, false)
                        t.Transform:SetPosition(2, 0, 2)
                        error("injected throw after spawning twig in ms_playerspawn", 0)
                    end
                    if data ~= nil and rawget(_G, "ALIAS_FLINT_ON_MS_PLAYERSPAWN") == true then
                        ALIAS_FLINT_ON_MS_PLAYERSPAWN = false
                        data.components.inventory.itemslots[2] = data.components.inventory.itemslots[1]
                    end
                    if data ~= nil and rawget(_G, "INVALIDATE_ON_MS_PLAYERSPAWN_GUID") == data.GUID then
                        INVALIDATE_ON_MS_PLAYERSPAWN_GUID = nil
                        Ents[data.GUID] = nil
                        data.entity:Retire()
                    end
                end
            end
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

    // P1-02: Destination rejects tampered payload_hash and records terminal TerminalRejected!
    let (mut bad_pkt, _, _) = a.prepare_outbound_migration(51, "2", 777, wg, "KU_w").unwrap();
    bad_pkt.payload_hash = "00000000000000000000000000000000".to_string();
    assert_eq!(b.handle_inbound_prepare(&bad_pkt).state, TransferState::TerminalRejected);
    assert_eq!(a.pending_outbound_state(51), Some(OutboundJournalState::PreparedLocal));
    a.rollback_outbound_migration(51).unwrap();

    // P1-08: Transaction-scoped roster undo preserves concurrent Player B join!
    let (pkt_52, _, _) = a.prepare_outbound_migration(52, "2", 777, wg, "KU_w").unwrap();
    a.mark_outbound_prepare_dispatched(52).unwrap();
    let prep_52 = b.handle_inbound_prepare(&pkt_52);
    assert_eq!(prep_52.state, TransferState::PendingIn);
    a.mark_outbound_prepared_remote(52, &prep_52).unwrap();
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
    let abort_52 = b.handle_inbound_abort(
        "1",
        "2",
        52,
        "KU_w",
        &pkt_52.payload_hash,
        pkt_52.ownership_generation,
    );
    assert_eq!(abort_52.state, TransferState::TerminalAborted);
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
    // Rollback forbidden without Aborted proof once Prepare dispatched!
    assert!(a.rollback_outbound_migration(52).is_err());
    a.record_outbound_aborted_proof_from_ack(52, &abort_52).unwrap();
    a.rollback_outbound_migration(52).unwrap();

    // P1-03: Lost Prepare ACK reconciles & aborts remote PendingIn cleanly (zero ghost)!
    let b_ents_pre = b.live_entity_count().unwrap();
    b.set_simulate_lost_prepare_ack(true);
    let lost_prep = migrate_player_over_shard_link(&mut a, &mut b, 53, wg, "KU_w", 777);
    assert!(lost_prep.is_err());
    assert!(!a.has_pending_outbound(53));
    assert_eq!(b.live_entity_count().unwrap(), b_ents_pre);
    assert!(a.is_entity_valid(wg).unwrap());

    // Strict commit proof + idempotent OnDropped retry!
    let (pkt_54, _, _) = a.prepare_outbound_migration(54, "2", 777, wg, "KU_w").unwrap();
    a.mark_outbound_prepare_dispatched(54).unwrap();
    let prep_54 = b.handle_inbound_prepare(&pkt_54);
    assert_eq!(prep_54.state, TransferState::PendingIn);
    a.mark_outbound_prepared_remote(54, &prep_54).unwrap();
    a.mark_outbound_commit_dispatched(54).unwrap();
    let commit_54 = b.handle_inbound_commit(
        "1",
        "2",
        54,
        "KU_w",
        &pkt_54.payload_hash,
        pkt_54.ownership_generation,
    );
    assert_eq!(commit_54.state, TransferState::Committed);
    // Commit forbidden without verified RemoteDecisionProof::Committed!
    assert!(a
        .commit_outbound_migration(54, "KU_w", &pkt_54.payload_hash, pkt_54.ownership_generation)
        .is_err());
    a.record_outbound_committed_proof_from_ack(54, &commit_54).unwrap();
    a.set_inject_commit_fail_after_first_drop(true);
    // First attempt fails after first OnDropped; journal MUST remain retained!
    assert!(a
        .commit_outbound_migration(54, "KU_w", &pkt_54.payload_hash, pkt_54.ownership_generation)
        .is_err());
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

    // P1-08: Disconnect during PendingOut preserves Welcome-issued resume_token!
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
            ServerWireMessage::Welcome {
                client_id,
                player_guid,
                generation,
                resume_token,
                ..
            } => (s, client_id, player_guid, generation, resume_token),
            other => panic!("{other:?}"),
        }
    });
    let (c2_id, g2) = a.accept_and_join_client().unwrap();
    let (c2_s, _, _, g2_gen, g2_rtok) = c2_j.join().unwrap();
    let _ = a.prepare_outbound_migration(60, "2", 777, g2, "KU_disc_po").unwrap();
    drop(c2_s);
    assert_eq!(a.process_client_rpcs(&[c2_id]).unwrap(), 0);
    assert!(a.is_entity_valid(g2).unwrap(), "PendingOut entity survives socket drop");
    a.rollback_outbound_migration(60).unwrap();
    assert_eq!(a.ownership_phase("KU_disc_po"), Some(OwnershipPhase::Active));
    assert_eq!(a.ownership_resume_token("KU_disc_po"), Some(g2_rtok));
    let c2_res = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::ResumeSession {
                userid: "KU_disc_po".to_string(),
                display_name: "WillowD".to_string(),
                expected_guid: g2,
                generation: g2_gen,
                resume_token: g2_rtok,
            },
        )
        .unwrap();
        match read_wire_frame::<ServerWireMessage>(&mut s).unwrap() {
            ServerWireMessage::Welcome { client_id, .. } => (s, client_id),
            other => panic!("{other:?}"),
        }
    });
    let (c2_res_id, _) = a.accept_and_join_client().unwrap();
    let (mut c2_res_s, c2_res_ack_id) = c2_res.join().unwrap();
    assert_eq!(c2_res_id, c2_res_ack_id);
    // Replaying the consumed resume_token MUST fail!
    let c2_replay = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::ResumeSession {
                userid: "KU_disc_po".to_string(),
                display_name: "WillowD".to_string(),
                expected_guid: g2,
                generation: g2_gen,
                resume_token: g2_rtok,
            },
        )
        .unwrap();
        read_wire_frame::<ServerWireMessage>(&mut s).unwrap()
    });
    assert!(a.accept_and_join_client().is_err());
    assert!(matches!(c2_replay.join().unwrap(), ServerWireMessage::Error { .. }));
    // Confirm resumed client can send real movement RPCs!
    write_wire_frame(
        &mut c2_res_s,
        &ClientWireMessage::Move {
            client_id: c2_res_id,
            seq: 1,
            dx: 2.0,
            dz: 0.0,
        },
    )
    .unwrap();
    assert_eq!(a.process_client_rpcs(&[c2_res_id]).unwrap(), 1);

    // Lost Commit ACK reconcile + atomic socket handoff into pending_redirects!
    b.set_simulate_lost_commit_ack(true);
    let leg = migrate_player_over_shard_link(&mut a, &mut b, 61, g2, "KU_disc_po", 777).unwrap();
    assert!(leg.reconciled_lost_ack);
    assert!(!a.has_pending_outbound(61));
    assert_eq!(a.pending_outbound_state(61), None);
    assert!(!a.connected_client_ids().contains(&c2_res_id), "socket must be atomically handed off");
    assert_eq!(a.pending_redirect_count(), 1);

    // Verify ReconcileOutcome & shared sound isolation.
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
}

#[test]
fn mp_r4_ownership_fsm_reconcile_drop_alias_and_quarantine() {
    let (_tmp, vfs) = build_synthetic_vfs();
    let cfg_a = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: "SYNTH_R4".to_string(),
        world_save_lua: "a.lua".to_string(),
        world_name: "Synth-A".to_string(),
        seed: 10,
    };
    let cfg_b = DedicatedServerConfig {
        shard_kind: ShardKind::Caves,
        shard_id: "2".to_string(),
        session_id: "SYNTH_R4".to_string(),
        world_save_lua: "b.lua".to_string(),
        world_name: "Synth-B".to_string(),
        seed: 20,
    };
    let mut a = HybridShardNode::boot_from_save_lua(Arc::clone(&vfs), "return {}", &cfg_a).unwrap();
    let mut b = HybridShardNode::boot_from_save_lua(vfs, "return {}", &cfg_b).unwrap();
    b.host
        .runtime()
        .lua()
        .load("local p = SpawnPrefab('portal_marker'); p.Transform:SetPosition(40, 0, -20)")
        .exec()
        .unwrap();

    // Restored regression: destination post-spawn failure leaves ZERO ghosts!
    let wg = a.host.spawn_player("wilson", "KU_r4", "Wilson").unwrap();
    let _ga = a.register_active_owner("KU_r4", wg).unwrap();
    let b_pre = b.live_entity_count().unwrap();
    b.set_inject_dst_post_spawn_error(true);
    assert!(migrate_player_over_shard_link(&mut a, &mut b, 100, wg, "KU_r4", 777).is_err());
    b.set_inject_dst_post_spawn_error(false);
    assert_eq!(b.live_entity_count().unwrap(), b_pre, "dst post-spawn failure must leak 0 entities");
    assert_eq!(a.ownership_phase("KU_r4"), Some(OwnershipPhase::Active));

    // Restored regression: nested backpack + twin flint multiplicity + item loss parity rejection!
    // P1-01: aliased transferable (non-irreplaceable) backpack MUST be rejected!
    let (eb_guid, flint_irrep_guid, twigs_guid): (u32, u32, u32) = a
        .host
        .runtime()
        .lua()
        .load(
            r#"
            local p = Ents[...]
            local f1 = SpawnPrefab("flint")
            local f2 = SpawnPrefab("flint")
            local f_ir = SpawnPrefab("flint")
            f_ir._tags["irreplaceable"] = true
            local bp = SpawnPrefab("backpack")
            local tw = SpawnPrefab("twigs")
            bp.components.container:GiveItem(tw, 1)
            local eb = SpawnPrefab("chester_eyebone")
            bp.components.container:GiveItem(eb, 2)
            p.components.inventory:GiveItem(f1, 1)
            p.components.inventory:GiveItem(f2, 2)
            p.components.inventory:GiveItem(f_ir, 3)
            -- Irreplaceable aliasing in activeitem is allowed (detached per slot, dropped once):
            p.components.inventory.activeitem = f_ir
            -- Ordinary transferable backpack aliased in TWO slots MUST be rejected (P1-01)!
            p.components.inventory.itemslots[4] = bp
            p.components.inventory.equipslots["body"] = bp
            return eb.GUID, f_ir.GUID, tw.GUID
            "#,
        )
        .call::<(i64, i64, i64)>(wg as i64)
        .map(|(x, y, z)| (x as u32, y as u32, z as u32))
        .unwrap();

    assert!(
        a.prepare_outbound_migration(99, "2", 777, wg, "KU_r4")
            .unwrap_err()
            .to_string()
            .contains("aliased transferable"),
        "aliased ordinary backpack must be rejected before dispatch"
    );
    // Remove duplicate backpack alias; keep clean single backpack ownership.
    a.host
        .runtime()
        .lua()
        .load("Ents[...].components.inventory.itemslots[4] = nil")
        .call::<()>(wg as i64)
        .unwrap();
    let _ = twigs_guid;

    b.host
        .runtime()
        .lua()
        .load("DROP_ITEM_ON_RESTORE = true")
        .exec()
        .unwrap();
    assert!(migrate_player_over_shard_link(&mut a, &mut b, 101, wg, "KU_r4", 777).is_err());
    b.host
        .runtime()
        .lua()
        .load("DROP_ITEM_ON_RESTORE = false")
        .exec()
        .unwrap();
    assert_eq!(b.live_entity_count().unwrap(), b_pre);
    assert_eq!(a.ownership_phase("KU_r4"), Some(OwnershipPhase::Active));

    // P2-01: tampered display_name replay against existing (from_shard_id, transfer_id) MUST fail!
    let (mut pkt_102, _, _) = a.prepare_outbound_migration(102, "2", 777, wg, "KU_r4").unwrap();
    a.mark_outbound_prepare_dispatched(102).unwrap();
    let prep_102 = b.handle_inbound_prepare(&pkt_102);
    assert_eq!(prep_102.state, TransferState::PendingIn);
    a.mark_outbound_prepared_remote(102, &prep_102).unwrap();
    // P0-01: tampered display_name replay against existing (from_shard_id, transfer_id) returns ProtocolError!
    pkt_102.display_name = "TamperedName".to_string();
    assert_eq!(b.handle_inbound_prepare(&pkt_102).state, TransferState::ProtocolError);
    pkt_102.display_name = "Wilson".to_string();

    // P2-01: attach a buffered sound event + Light to quarantined PendingIn and verify
    // broadcast_frame filters entities, lights, AND sound_events!
    {
        let mut st = b.host.bridge().entities.lock().unwrap();
        st.mark_component(prep_102.new_guid, NativeComponentKind::Light);
        if let Some(rec) = st.get_mut(prep_102.new_guid) {
            rec.light = Some(opendst_lua::entity_store::LightData {
                enabled: true,
                radius: 8.0,
                intensity: 0.9,
                falloff: 0.4,
                colour: [1.0, 0.7, 0.3],
                ..opendst_lua::entity_store::LightData::default()
            });
        }
        st.set_light_active(prep_102.new_guid, true);
        st.push_sound_event(SoundEventRecord {
            guid: prep_102.new_guid,
            path: "dontstarve/test/quarantined".to_string(),
            name: None,
            volume: 1.0,
            pos: [0.0, 0.0, 0.0],
            is_kill: false,
        });
    }

    // P1-05: Quarantined PendingIn absent from AllPlayers, roster, ms_playerspawn, and other client's frame!
    let ms_spawns_before: i64 = b
        .host
        .runtime()
        .lua()
        .load("return MS_PLAYERSPAWN_COUNT")
        .eval()
        .unwrap();
    let in_all_players_pending: bool = b
        .host
        .runtime()
        .lua()
        .load("local g=...; for _, p in ipairs(AllPlayers) do if p.GUID == g then return true end end; return false")
        .call(prep_102.new_guid as i64)
        .unwrap();
    assert!(!in_all_players_pending, "PendingIn must NOT be in AllPlayers");
    assert!(
        !b.host
            .bridge()
            .state
            .lock()
            .unwrap()
            .connected_clients
            .iter()
            .any(|c| c.userid == "KU_r4"),
        "PendingIn must NOT be in connected_clients roster"
    );
    let addr_b = b.client_addr().unwrap();
    let obs_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_b).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_obs".to_string(),
                display_name: "Obs".to_string(),
                prefab: "willow".to_string(),
            },
        )
        .unwrap();
        match read_wire_frame::<ServerWireMessage>(&mut s).unwrap() {
            ServerWireMessage::Welcome { .. } => s,
            other => panic!("{other:?}"),
        }
    });
    let (_obs_id, _obs_g) = b.accept_and_join_client().unwrap();
    let mut obs_s = obs_j.join().unwrap();
    let ms_spawns_after_obs: i64 = b
        .host
        .runtime()
        .lua()
        .load("return MS_PLAYERSPAWN_COUNT")
        .eval()
        .unwrap();
    b.broadcast_frame().unwrap();
    let obs_sees_pending = match read_wire_frame::<ServerWireMessage>(&mut obs_s).unwrap() {
        ServerWireMessage::FrameBroadcast { frame, players, .. } => {
            frame.entities.iter().any(|e| e.guid == prep_102.new_guid)
                || frame.lights.iter().any(|l| l.guid == prep_102.new_guid)
                || frame.sound_events.iter().any(|s| s.guid == prep_102.new_guid)
                || players.iter().any(|p| p.userid == "KU_r4")
        }
        other => panic!("{other:?}"),
    };
    assert!(!obs_sees_pending, "PendingIn must be quarantined from entities, lights, sounds, and roster");
    assert_eq!(ms_spawns_before, 0, "PendingIn Prepare must NOT emit ms_playerspawn");
    assert_eq!(ms_spawns_after_obs, 1, "only observer Join emits ms_playerspawn");

    // P0-03 + P0-04: illegal reverse PrepareUncertain rejected from PreparedRemote;
    // CommitUncertain forbids rollback & commit without proof; wrong responder_shard_id rejected & journal retained!
    assert!(a.mark_outbound_prepare_uncertain(102).is_err());
    a.mark_outbound_commit_dispatched(102).unwrap();
    a.mark_outbound_commit_uncertain(102).unwrap();
    assert_eq!(a.pending_outbound_state(102), Some(OutboundJournalState::CommitUncertain));
    assert!(a.rollback_outbound_migration(102).is_err());
    assert!(a
        .commit_outbound_migration(102, "KU_r4", &pkt_102.payload_hash, pkt_102.ownership_generation)
        .is_err());
    b.set_spoof_responder_shard_id(Some("999".to_string()));
    assert!(a.reconcile_outbound_migration(&mut b, 102).is_err());
    b.set_spoof_responder_shard_id(None);
    assert!(a.has_pending_outbound(102), "wrong responder shard must retain source journal");
    assert_eq!(a.pending_outbound_state(102), Some(OutboundJournalState::CommitUncertain));

    // Failed inbound abort cleanup keeps CleanupPending and retains BOTH source journal and dst owned_guids!
    b.set_inject_inbound_abort_cleanup_error(true);
    let rec_pending = a.reconcile_outbound_migration(&mut b, 102).unwrap();
    assert!(matches!(rec_pending, ReconcileOutcome::StillUncertain(_)));
    assert!(a.has_pending_outbound(102));
    assert_eq!(b.inbound_state("1", 102), Some(TransferState::CleanupPending));
    assert!(!b.inbound_owned_guids("1", 102).unwrap().is_empty());
    // Retry reconciliation completes cleanly!
    assert_eq!(a.reconcile_outbound_migration(&mut b, 102).unwrap(), ReconcileOutcome::RolledBack);
    assert!(!a.has_pending_outbound(102));
    assert_eq!(b.inbound_state("1", 102), Some(TransferState::TerminalAborted));

    // P0-04: NotFound issues explicit identity-bound MigrateAbort installing destination TerminalAborted tombstone!
    let (pkt_103, _, _) = a.prepare_outbound_migration(103, "2", 777, wg, "KU_r4").unwrap();
    a.mark_outbound_prepare_dispatched(103).unwrap();
    a.mark_outbound_prepare_uncertain(103).unwrap();
    assert_eq!(b.inbound_state("1", 103), None);
    assert_eq!(a.reconcile_outbound_migration(&mut b, 103).unwrap(), ReconcileOutcome::RolledBack);
    assert_eq!(b.inbound_state("1", 103), Some(TransferState::TerminalAborted));
    // Late Prepare replay after NotFound->Abort tombstone MUST return TerminalAborted!
    assert_eq!(b.handle_inbound_prepare(&pkt_103).state, TransferState::TerminalAborted);

    // P1-01 + P1-02 + P1-03: Aliased irreplaceable single drop + throw inside OnDropped (InvokedUncertain) + removal_guids!
    let (pkt_104, _, _) = a.prepare_outbound_migration(104, "2", 777, wg, "KU_r4").unwrap();
    a.mark_outbound_prepare_dispatched(104).unwrap();
    let prep_104 = b.handle_inbound_prepare(&pkt_104);
    assert_eq!(prep_104.state, TransferState::PendingIn);
    a.mark_outbound_prepared_remote(104, &prep_104).unwrap();
    a.mark_outbound_commit_dispatched(104).unwrap();
    let com_104 = b.handle_inbound_commit(
        "1",
        "2",
        104,
        "KU_r4",
        &pkt_104.payload_hash,
        pkt_104.ownership_generation,
    );
    assert_eq!(com_104.state, TransferState::Committed);
    assert!(com_104.owner_live);
    assert!(com_104.reservation_token.is_some());
    let ms_spawns_after_commit: i64 = b
        .host
        .runtime()
        .lua()
        .load("return MS_PLAYERSPAWN_COUNT")
        .eval()
        .unwrap();
    assert_eq!(ms_spawns_after_commit, ms_spawns_after_obs + 1, "Commit must emit ms_playerspawn exactly once");
    // Verify committed player now visible in observer frame.entities!
    b.broadcast_frame().unwrap();
    let obs_sees_committed = match read_wire_frame::<ServerWireMessage>(&mut obs_s).unwrap() {
        ServerWireMessage::FrameBroadcast { frame, .. } => {
            frame.entities.iter().any(|e| e.guid == com_104.new_guid)
        }
        other => panic!("{other:?}"),
    };
    assert!(obs_sees_committed, "committed player must be visible to observer");

    // Inject throw inside OnDropped for aliased flint_irrep_guid!
    a.record_outbound_committed_proof_from_ack(104, &com_104).unwrap();
    a.host
        .runtime()
        .lua()
        .load("THROW_ON_DROPPED_GUID = ...")
        .call::<()>(flint_irrep_guid as i64)
        .unwrap();
    assert!(a
        .commit_outbound_migration(104, "KU_r4", &pkt_104.payload_hash, pkt_104.ownership_generation)
        .is_err());
    let drop_states = a.outbound_item_drop_states(104).unwrap();
    assert!(
        drop_states
            .iter()
            .any(|(g, s)| *g == flint_irrep_guid && *s == DropCallbackState::InvokedUncertain),
        "expected InvokedUncertain on {flint_irrep_guid}, got {drop_states:?}"
    );
    assert!(a.rollback_outbound_migration(104).is_err());

    // Inject throw inside normal flint removal so P1-03 removal_guids retry is exercised!
    let normal_flint_guid: u32 = a
        .host
        .runtime()
        .lua()
        .load("return Ents[...].components.inventory.itemslots[1].GUID")
        .call::<i64>(wg as i64)
        .unwrap() as u32;
    a.host
        .runtime()
        .lua()
        .load("THROW_ON_REMOVE_ONCE_GUID = ...")
        .call::<()>(normal_flint_guid as i64)
        .unwrap();
    assert!(a
        .commit_outbound_migration(104, "KU_r4", &pkt_104.payload_hash, pkt_104.ownership_generation)
        .is_err());
    let rem_map = a.outbound_removal_guids(104).unwrap();
    assert_eq!(rem_map.get(&normal_flint_guid), Some(&false));
    // Retry commit finishes retiring normal_flint_guid & never replays OnDropped!
    a.commit_outbound_migration(104, "KU_r4", &pkt_104.payload_hash, pkt_104.ownership_generation)
        .unwrap();
    assert!(!a.is_entity_valid(normal_flint_guid).unwrap());
    // P0-01: dropped irreplaceable items MUST remain alive in BOTH Lua AND native EntityStore!
    assert!(a.is_entity_valid(eb_guid).unwrap(), "dropped irreplaceable eyebone must stay alive after commit");
    assert!(a.is_entity_valid(flint_irrep_guid).unwrap(), "dropped irreplaceable flint must stay alive after commit");
    {
        let st = a.host.bridge().entities.lock().unwrap();
        assert!(st.is_valid(eb_guid), "dropped irreplaceable eyebone native entity must stay valid");
        assert!(st.is_valid(flint_irrep_guid), "dropped irreplaceable flint native entity must stay valid");
    }
    let cnt_fl_ir: i64 = a
        .host
        .runtime()
        .lua()
        .load("return DROPPED_COUNTS[...] or 0")
        .call(flint_irrep_guid as i64)
        .unwrap();
    let cnt_eb: i64 = a
        .host
        .runtime()
        .lua()
        .load("return DROPPED_COUNTS[...] or 0")
        .call(eb_guid as i64)
        .unwrap();
    assert_eq!(cnt_fl_ir, 1, "aliased irreplaceable flint must invoke OnDropped EXACTLY ONCE");
    assert_eq!(cnt_eb, 1, "irreplaceable eyebone in aliased backpack must invoke OnDropped EXACTLY ONCE");

    // P0-02: ordinary despawn_player_scoped (Active/Joining) CANNOT clear MigratedAway!
    assert!(a
        .despawn_player_scoped(
            wg,
            "KU_r4",
            pkt_104.ownership_generation,
            &[OwnershipPhase::Active, OwnershipPhase::Joining],
            false,
            false,
            None,
            None,
        )
        .is_err());
    assert!(matches!(
        a.ownership_phase("KU_r4"),
        Some(OwnershipPhase::MigratedAway { ref target_shard_id, transfer_id: 104, .. }) if target_shard_id == "2"
    ));

    // P0-01: B->A return Prepare from WRONG shard rejected; B->A Prepare + Abort restores MigratedAway!
    let (mut bad_ret, _, _) = b
        .prepare_outbound_migration(200, "1", 0, com_104.new_guid, "KU_r4")
        .unwrap();
    bad_ret.from_shard_id = "3".to_string();
    let bad_ret_hash = opendst_lua::mp_shard::compute_prepare_payload_hash(
        &bad_ret.from_shard_id,
        &bad_ret.to_shard_id,
        bad_ret.target_portal_id,
        bad_ret.transfer_id,
        bad_ret.ownership_generation,
        &bad_ret.userid,
        &bad_ret.display_name,
        &bad_ret.prefab,
        &bad_ret.expected_inventory,
        &bad_ret.save_record,
        bad_ret.expected_health,
        bad_ret.expected_hunger,
        bad_ret.expected_sanity,
    )
    .unwrap();
    bad_ret.payload_hash = bad_ret_hash;
    assert_eq!(a.handle_inbound_prepare(&bad_ret).state, TransferState::TerminalRejected);
    b.rollback_outbound_migration(200).unwrap();

    let (ret_pkt, _, _) = b
        .prepare_outbound_migration(201, "1", 0, com_104.new_guid, "KU_r4")
        .unwrap();
    let ret_prep = a.handle_inbound_prepare(&ret_pkt);
    assert_eq!(ret_prep.state, TransferState::PendingIn);
    let ret_abort = a.handle_inbound_abort(
        "2",
        "1",
        201,
        "KU_r4",
        &ret_pkt.payload_hash,
        ret_pkt.ownership_generation,
    );
    assert_eq!(ret_abort.state, TransferState::TerminalAborted);
    b.rollback_outbound_migration(201).unwrap();
    assert!(
        matches!(
            a.ownership_phase("KU_r4"),
            Some(OwnershipPhase::MigratedAway { ref target_shard_id, transfer_id: 104, .. }) if target_shard_id == "2"
        ),
        "aborted return migration MUST restore MigratedAway verbatim!"
    );
    let addr_a = a.client_addr().unwrap();
    let rej_join = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_r4".to_string(),
                display_name: "Dup".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        read_wire_frame::<ServerWireMessage>(&mut s).unwrap()
    });
    assert!(a.accept_and_join_client().is_err());
    assert!(matches!(rej_join.join().unwrap(), ServerWireMessage::Error { .. }));

    // P1-06: OwnerUnavailable (live Lua entity vanished) & RetiredOwner across ALL 4 inbound RPCs!
    // Token still unconsumed before attach:
    assert_eq!(
        b.handle_inbound_status(
            "1",
            "2",
            104,
            "KU_r4",
            &pkt_104.payload_hash,
            pkt_104.ownership_generation,
        )
        .reservation_token,
        com_104.reservation_token
    );
    // Attach consumes token -> Status now returns reservation_token == None!
    let rtok_104 = com_104.reservation_token.unwrap();
    let attach_104 = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_b).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::AttachMigrated {
                userid: "KU_r4".to_string(),
                display_name: "Wilson".to_string(),
                expected_guid: com_104.new_guid,
                generation: pkt_104.ownership_generation,
                reservation_token: rtok_104,
            },
        )
        .unwrap();
        read_wire_frame::<ServerWireMessage>(&mut s).unwrap()
    });
    let (_b_cid, _b_g) = b.accept_and_join_client().unwrap();
    assert!(matches!(attach_104.join().unwrap(), ServerWireMessage::Welcome { .. }));
    assert_eq!(
        b.handle_inbound_status(
            "1",
            "2",
            104,
            "KU_r4",
            &pkt_104.payload_hash,
            pkt_104.ownership_generation,
        )
        .reservation_token,
        None,
        "consumed reservation_token MUST NOT be re-exposed by Status"
    );
    // Restored regression: single-use AttachMigrated token replay rejected!
    let replay_attach = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_b).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::AttachMigrated {
                userid: "KU_r4".to_string(),
                display_name: "Wilson".to_string(),
                expected_guid: com_104.new_guid,
                generation: pkt_104.ownership_generation,
                reservation_token: rtok_104,
            },
        )
        .unwrap();
        read_wire_frame::<ServerWireMessage>(&mut s).unwrap()
    });
    assert!(b.accept_and_join_client().is_err());
    assert!(matches!(replay_attach.join().unwrap(), ServerWireMessage::Error { .. }));

    // Delete live Lua entity AND a known descendant check (P1-04):
    // First attach a fresh descendant item inside backpack and refresh known_tree_guids!
    let extra_desc_guid: u32 = b
        .host
        .runtime()
        .lua()
        .load(
            r#"
            local p = Ents[...]
            local bp = p.components.inventory.equipslots["body"]
            local twig = SpawnPrefab("twigs")
            bp.components.container:GiveItem(twig, 3)
            return twig.GUID
            "#,
        )
        .call::<i64>(com_104.new_guid as i64)
        .unwrap() as u32;
    b.refresh_owner_tree_guids("KU_r4", com_104.new_guid).unwrap();

    // P0-01 + P0-03: Malformed Prepare replays after destination Commit return ProtocolError
    // (mismatched display_name, mismatched to_shard_id, AND whitespace userid)!
    let mut bad_post_commit = pkt_104.clone();
    bad_post_commit.display_name = "TamperedPostCommit".to_string();
    assert_eq!(b.handle_inbound_prepare(&bad_post_commit).state, TransferState::ProtocolError);
    let mut bad_shard = pkt_104.clone();
    bad_shard.to_shard_id = "999".to_string();
    assert_eq!(b.handle_inbound_prepare(&bad_shard).state, TransferState::ProtocolError);
    let mut bad_uid = pkt_104.clone();
    bad_uid.userid = "   ".to_string();
    assert_eq!(b.handle_inbound_prepare(&bad_uid).state, TransferState::ProtocolError);

    // Delete live Lua player root without retiring ownership -> OwnerUnavailable on ALL 4 RPCs!
    b.host
        .runtime()
        .lua()
        .load("Ents[...] = nil")
        .call::<()>(com_104.new_guid as i64)
        .unwrap();
    assert_eq!(b.handle_inbound_prepare(&pkt_104).state, TransferState::OwnerUnavailable);
    assert_eq!(
        b.handle_inbound_commit("1", "2", 104, "KU_r4", &pkt_104.payload_hash, pkt_104.ownership_generation).state,
        TransferState::OwnerUnavailable
    );
    assert_eq!(
        b.handle_inbound_abort("1", "2", 104, "KU_r4", &pkt_104.payload_hash, pkt_104.ownership_generation).state,
        TransferState::OwnerUnavailable
    );
    assert_eq!(
        b.handle_inbound_status("1", "2", 104, "KU_r4", &pkt_104.payload_hash, pkt_104.ownership_generation).state,
        TransferState::OwnerUnavailable
    );
    // Retire ownership -> RetiredOwner on ALL 4 RPCs AND missing-root still retires descendants (P1-04)!
    assert!(b
        .despawn_player_scoped(
            com_104.new_guid,
            "KU_r4",
            pkt_104.ownership_generation,
            &[OwnershipPhase::Active],
            false,
            false,
            None,
            None,
        )
        .is_err(), "unexpectedly absent entity must refuse allow_absent_idempotent=false");
    b.despawn_player_scoped(
        com_104.new_guid,
        "KU_r4",
        pkt_104.ownership_generation,
        &[OwnershipPhase::Active],
        true,
        false,
        None,
        None,
    )
    .unwrap();
    assert!(!b.is_entity_valid(extra_desc_guid).unwrap(), "missing-root retirement must ALSO retire known descendant entities");
    assert_eq!(b.handle_inbound_prepare(&pkt_104).state, TransferState::RetiredOwner);
    assert_eq!(
        b.handle_inbound_commit("1", "2", 104, "KU_r4", &pkt_104.payload_hash, pkt_104.ownership_generation).state,
        TransferState::RetiredOwner
    );
    assert_eq!(
        b.handle_inbound_abort("1", "2", 104, "KU_r4", &pkt_104.payload_hash, pkt_104.ownership_generation).state,
        TransferState::RetiredOwner
    );
    assert_eq!(
        b.handle_inbound_status("1", "2", 104, "KU_r4", &pkt_104.payload_hash, pkt_104.ownership_generation).state,
        TransferState::RetiredOwner
    );

    // P1-04: failed inbound abort cleanup with evolving child GUID spawned in OnRemove!
    let wg2 = a.host.spawn_player("wilson", "KU_cp", "CP").unwrap();
    let _g2 = a.register_active_owner("KU_cp", wg2).unwrap();
    let (pkt_cp, _, _) = a.prepare_outbound_migration(300, "2", 777, wg2, "KU_cp").unwrap();
    b.host
        .runtime()
        .lua()
        .load("SPAWN_CHILD_ON_PLAYER_REMOVE = true")
        .exec()
        .unwrap();
    b.set_inject_dst_post_spawn_error(true);
    let cp_ack = b.handle_inbound_prepare(&pkt_cp);
    b.set_inject_dst_post_spawn_error(false);
    // Clean fixed-point convergence yields TerminalRejected and 0 leaked children!
    assert_eq!(cp_ack.state, TransferState::TerminalRejected);
    a.rollback_outbound_migration(300).unwrap();

    // P1-04 continued: verify failed Prepare->CleanupPending retains evolving owned_guids
    // (including a child spawned during OnRemove when Remove throws on an item)!
    let (pkt_cp2, _, _) = a.prepare_outbound_migration(301, "2", 777, wg2, "KU_cp").unwrap();
    let b_cp2_pre = b.live_entity_count().unwrap();
    b.host
        .runtime()
        .lua()
        .load("SPAWN_CHILD_ON_PLAYER_REMOVE = true")
        .exec()
        .unwrap();
    let cp2_prep = b.handle_inbound_prepare(&pkt_cp2);
    assert_eq!(cp2_prep.state, TransferState::PendingIn);
    let b_cp2_owned_before = b.inbound_owned_guids("1", 301).unwrap();
    assert!(b_cp2_owned_before.contains(&cp2_prep.new_guid));
    // First abort fails via cleanup fault -> CleanupPending, owned_guids retained!
    b.set_inject_inbound_abort_cleanup_error(true);
    let cp2_abort1 = b.handle_inbound_abort(
        "1",
        "2",
        301,
        "KU_cp",
        &pkt_cp2.payload_hash,
        pkt_cp2.ownership_generation,
    );
    assert_eq!(cp2_abort1.state, TransferState::CleanupPending);
    assert_eq!(b.inbound_owned_guids("1", 301).unwrap(), b_cp2_owned_before);
    // Second abort runs fixed-point cleanup retiring player AND OnRemove-spawned child!
    let cp2_abort2 = b.handle_inbound_abort(
        "1",
        "2",
        301,
        "KU_cp",
        &pkt_cp2.payload_hash,
        pkt_cp2.ownership_generation,
    );
    assert_eq!(cp2_abort2.state, TransferState::TerminalAborted);
    assert_eq!(b.live_entity_count().unwrap(), b_cp2_pre, "all owned GUIDs + OnRemove child must be retired");
    a.mark_outbound_prepare_dispatched(301).unwrap();
    a.record_outbound_aborted_proof_from_ack(301, &cp2_abort2).unwrap();
    a.rollback_outbound_migration(301).unwrap();

    // P0-02 + P1-02 + P1-03 + P2-1 (R8): post-failure snapshot enumeration error
    // persists bounded tx_alloc_upper_bound + PendingIn fence; capture actual
    // staged GUIDs from native entity-set diff (with real non-empty native
    // prefab_name!) AND verify a positive visibility control entity IS present
    // in the same broadcast while every staged GUID is quarantined!
    let ctrl_302_g: u32 = b
        .host
        .runtime()
        .lua()
        .load(
            r#"
            local c = SpawnPrefab("rock_dummy")
            c.AnimState = c.entity:AddAnimState()
            c.Transform:SetPosition(0, 0, 0)
            return c.GUID
            "#,
        )
        .eval::<i64>()
        .unwrap() as u32;
    let (pkt_302, _, _) = a.prepare_outbound_migration(302, "2", 777, wg2, "KU_cp").unwrap();
    let b_302_pre = b.live_entity_count().unwrap();
    let b_302_pre_native: HashSet<u32> = b
        .host
        .bridge()
        .entities
        .lock()
        .unwrap()
        .iter_live()
        .map(|r| r.guid)
        .collect();
    b.set_inject_dst_post_spawn_error(true);
    b.set_inject_prepare_post_fail_snapshot_error(true);
    let ack_302 = b.handle_inbound_prepare(&pkt_302);
    b.set_inject_dst_post_spawn_error(false);
    assert_eq!(ack_302.state, TransferState::CleanupPending);
    assert!(b.inbound_owned_guids("1", 302).unwrap().is_empty());
    assert_eq!(b.ownership_phase("KU_cp"), Some(OwnershipPhase::PendingIn));
    let staged_302: Vec<(u32, String)> = b
        .host
        .bridge()
        .entities
        .lock()
        .unwrap()
        .iter_live()
        .filter(|r| !b_302_pre_native.contains(&r.guid))
        .map(|r| (r.guid, r.prefab_name.clone()))
        .collect();
    assert!(!staged_302.is_empty(), "expected staged GUIDs in native entity-set diff");
    assert!(
        staged_302.iter().any(|(_, p)| p == "wilson"),
        "expected staged wilson with real non-empty native prefab_name, got {staged_302:?}"
    );
    let staged_302_guids: HashSet<u32> = staged_302.iter().map(|(g, _)| *g).collect();
    // P1-03 + P2-1: verify broadcast_frame quarantines staged GUIDs while the
    // positive control entity IS visible in the very same broadcast!
    b.broadcast_frame().unwrap();
    let (ctrl_visible, leaked_staged): (bool, Vec<u32>) =
        match read_wire_frame::<ServerWireMessage>(&mut obs_s).unwrap() {
            ServerWireMessage::FrameBroadcast { frame, .. } => (
                frame
                    .entities
                    .iter()
                    .any(|e| e.guid == ctrl_302_g && e.prefab == "rock_dummy"),
                frame
                    .entities
                    .iter()
                    .filter(|e| staged_302_guids.contains(&e.guid))
                    .map(|e| e.guid)
                    .collect(),
            ),
            other => panic!("{other:?}"),
        };
    assert!(ctrl_visible, "positive visibility control entity ctrl_302_g must be present in broadcast");
    assert!(
        leaked_staged.is_empty(),
        "incomplete enumeration staged GUIDs leaked into broadcast: {leaked_staged:?}"
    );
    let intervening_player_g = b.host.spawn_player("willow", "KU_intervene", "WillowI").unwrap();
    let _gi = b.register_active_owner("KU_intervene", intervening_player_g).unwrap();
    let intervening_rock_g: u32 = b
        .host
        .runtime()
        .lua()
        .load("local r = SpawnPrefab('rock_dummy'); return r.GUID")
        .eval::<i64>()
        .unwrap() as u32;
    let ab_302 = b.handle_inbound_abort(
        "1",
        "2",
        302,
        "KU_cp",
        &pkt_302.payload_hash,
        pkt_302.ownership_generation,
    );
    assert_eq!(ab_302.state, TransferState::TerminalAborted);
    assert!(b.is_entity_valid(intervening_player_g).unwrap(), "delayed Abort must NEVER sweep intervening Player B");
    assert!(b.is_entity_valid(intervening_rock_g).unwrap(), "delayed Abort must NEVER sweep intervening world entity");
    assert_eq!(b.live_entity_count().unwrap(), b_302_pre + 2);
    // P1-04: PrepareUncertain forbidden from PreparedLocal (must dispatch Prepare first)!
    assert!(a.mark_outbound_prepare_uncertain(302).is_err());
    a.rollback_outbound_migration(302).unwrap();

    // P0-02 + P1-01 + P1-06: post-promotion revalidation after ms_playerspawn invalidates entity -> PromotionFailedCleanupPending,
    // AND AllPlayers + roster are completely clean after Abort!
    let (pkt_303, _, _) = a.prepare_outbound_migration(303, "2", 777, wg2, "KU_cp").unwrap();
    let prep_303 = b.handle_inbound_prepare(&pkt_303);
    assert_eq!(prep_303.state, TransferState::PendingIn);
    let spawns_303_pre: i64 = b.host.runtime().lua().load("return MS_PLAYERSPAWN_COUNT").eval().unwrap();
    b.host
        .runtime()
        .lua()
        .load("INVALIDATE_ON_MS_PLAYERSPAWN_GUID = ...")
        .call::<()>(prep_303.new_guid as i64)
        .unwrap();
    let com_303 = b.handle_inbound_commit(
        "1",
        "2",
        303,
        "KU_cp",
        &pkt_303.payload_hash,
        pkt_303.ownership_generation,
    );
    assert_eq!(com_303.state, TransferState::PromotionFailedCleanupPending);
    assert!(!com_303.owner_live);
    assert_eq!(com_303.reservation_token, None);
    let spawns_303_mid: i64 = b.host.runtime().lua().load("return MS_PLAYERSPAWN_COUNT").eval().unwrap();
    assert_eq!(spawns_303_mid, spawns_303_pre + 1);
    assert_eq!(
        b.handle_inbound_commit("1", "2", 303, "KU_cp", &pkt_303.payload_hash, pkt_303.ownership_generation).state,
        TransferState::PromotionFailedCleanupPending
    );
    let spawns_303_post: i64 = b.host.runtime().lua().load("return MS_PLAYERSPAWN_COUNT").eval().unwrap();
    assert_eq!(spawns_303_post, spawns_303_mid);
    let ab_303 = b.handle_inbound_abort(
        "1",
        "2",
        303,
        "KU_cp",
        &pkt_303.payload_hash,
        pkt_303.ownership_generation,
    );
    assert_eq!(ab_303.state, TransferState::TerminalAborted);
    let ap_has_303: bool = b
        .host
        .runtime()
        .lua()
        .load("local g=...; for _, p in ipairs(AllPlayers) do if p.GUID == g then return true end end; return false")
        .call(prep_303.new_guid as i64)
        .unwrap();
    assert!(!ap_has_303, "AllPlayers must be purged for already-dead roots (P1-01)");
    assert!(
        !b.host.bridge().state.lock().unwrap().connected_clients.iter().any(|c| c.userid == "KU_cp"),
        "roster must be clean after PromotionFailedCleanupPending abort"
    );
    a.rollback_outbound_migration(303).unwrap();

    // P0-01 + P1-02: entity spawned inside throwing ms_playerspawn callback MUST be
    // captured & cleaned up on Abort while an unrelated Player B who joined BETWEEN
    // Prepare and Commit stays completely untouched!
    let (pkt_305, _, _) = a.prepare_outbound_migration(305, "2", 777, wg2, "KU_cp").unwrap();
    let b_305_pre = b.live_entity_count().unwrap();
    let prep_305 = b.handle_inbound_prepare(&pkt_305);
    assert_eq!(prep_305.state, TransferState::PendingIn);
    let between_player_g = b.host.spawn_player("willow", "KU_between_305", "BetweenB").unwrap();
    let _gb305 = b.register_active_owner("KU_between_305", between_player_g).unwrap();
    b.host.runtime().lua().load("SPAWN_TWIG_ON_MS_PLAYERSPAWN_THROW = true").exec().unwrap();
    assert_eq!(
        b.handle_inbound_commit("1", "2", 305, "KU_cp", &pkt_305.payload_hash, pkt_305.ownership_generation).state,
        TransferState::PromotionFailedCleanupPending
    );
    assert_eq!(
        b.handle_inbound_abort("1", "2", 305, "KU_cp", &pkt_305.payload_hash, pkt_305.ownership_generation).state,
        TransferState::TerminalAborted
    );
    assert!(b.is_entity_valid(between_player_g).unwrap(), "Player B joined between Prepare and Commit must survive Abort");
    assert_eq!(b.live_entity_count().unwrap(), b_305_pre + 1, "twig spawned inside throwing ms_playerspawn must be cleaned up");
    a.rollback_outbound_migration(305).unwrap();

    // P2-02: Prepare TWO distinct flints in expected inventory; during ms_playerspawn
    // replace slot 2 with slot 1's GUID (exact canonical parity preserved!) and assert
    // rejection comes SPECIFICALLY from ensure_unique_transferable_guids!
    a.host
        .runtime()
        .lua()
        .load("local p=Ents[...]; p.components.inventory:GiveItem(SpawnPrefab('flint'), 1); p.components.inventory:GiveItem(SpawnPrefab('flint'), 2)")
        .call::<()>(wg2 as i64)
        .unwrap();
    let (pkt_306, _, _) = a.prepare_outbound_migration(306, "2", 777, wg2, "KU_cp").unwrap();
    let prep_306 = b.handle_inbound_prepare(&pkt_306);
    assert_eq!(prep_306.state, TransferState::PendingIn);
    b.host.runtime().lua().load("ALIAS_FLINT_ON_MS_PLAYERSPAWN = true").exec().unwrap();
    let com_306 = b.handle_inbound_commit("1", "2", 306, "KU_cp", &pkt_306.payload_hash, pkt_306.ownership_generation);
    assert_eq!(com_306.state, TransferState::PromotionFailedCleanupPending);
    assert!(
        com_306.error.as_deref().is_some_and(|e| e.contains("aliased transferable")),
        "expected ensure_unique_transferable_guids rejection, got: {:?}",
        com_306.error
    );
    assert_eq!(
        b.handle_inbound_abort("1", "2", 306, "KU_cp", &pkt_306.payload_hash, pkt_306.ownership_generation).state,
        TransferState::TerminalAborted
    );
    a.rollback_outbound_migration(306).unwrap();

    // P1-01 + P1-05: Player A connects over TCP, transfers item to Player B,
    // disconnects directly (exercising retire_disconnected_client!) -> item stays alive on Player B!
    let pa_join = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_b).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_pa_give".to_string(),
                display_name: "PA".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        match read_wire_frame::<ServerWireMessage>(&mut s).unwrap() {
            ServerWireMessage::Welcome { .. } => s,
            other => panic!("{other:?}"),
        }
    });
    let (pa_cid, pa_g) = b.accept_and_join_client().unwrap();
    let pa_stream = pa_join.join().unwrap();
    let pb_g = b.host.spawn_player("willow", "KU_pb_recv", "PB").unwrap();
    let _pb_gen = b.register_active_owner("KU_pb_recv", pb_g).unwrap();
    let shared_twig: u32 = b
        .host
        .runtime()
        .lua()
        .load(
            r#"
            local pa_g, pb_g = ...
            local pa, pb = Ents[pa_g], Ents[pb_g]
            local tw = SpawnPrefab("twigs")
            pa.components.inventory:GiveItem(tw, 1)
            return tw.GUID
            "#,
        )
        .call::<i64>((pa_g as i64, pb_g as i64))
        .unwrap() as u32;
    b.refresh_owner_tree_guids("KU_pa_give", pa_g).unwrap();
    // Transfer twig from A to B WITHOUT refreshing A's tree, then drop A's TCP socket!
    b.host
        .runtime()
        .lua()
        .load(
            r#"
            local pa_g, pb_g, tw_g = ...
            Ents[pa_g].components.inventory.itemslots[1] = nil
            Ents[pb_g].components.inventory:GiveItem(Ents[tw_g], 1)
            "#,
        )
        .call::<()>((pa_g as i64, pb_g as i64, shared_twig as i64))
        .unwrap();
    drop(pa_stream);
    let _ = b.process_client_rpcs(&[pa_cid]).unwrap();
    assert!(!b.is_entity_valid(pa_g).unwrap(), "disconnected Player A must retire");
    assert!(b.is_entity_valid(shared_twig).unwrap(), "item transferred to Player B must survive Player A retire_disconnected_client!");

    // P0-01: immutable Committed proof cannot be overwritten with AbortedRemote!
    let (pkt_304, _, _) = a.prepare_outbound_migration(304, "2", 777, wg2, "KU_cp").unwrap();
    a.mark_outbound_prepare_dispatched(304).unwrap();
    let prep_304 = b.handle_inbound_prepare(&pkt_304);
    a.mark_outbound_prepared_remote(304, &prep_304).unwrap();
    a.mark_outbound_commit_dispatched(304).unwrap();
    let com_304 = b.handle_inbound_commit(
        "1",
        "2",
        304,
        "KU_cp",
        &pkt_304.payload_hash,
        pkt_304.ownership_generation,
    );
    assert_eq!(com_304.state, TransferState::Committed);
    a.record_outbound_committed_proof_from_ack(304, &com_304).unwrap();
    let mut forged_abort = com_304.clone();
    forged_abort.state = TransferState::TerminalAborted;
    forged_abort.reservation_token = None;
    assert!(a.record_outbound_aborted_proof_from_ack(304, &forged_abort).is_err());
    a.commit_outbound_migration(304, "KU_cp", &pkt_304.payload_hash, pkt_304.ownership_generation).unwrap();

    // R8 P1-1: ordinary item inside a detached/dropped irreplaceable container
    // MUST NEVER enter transferable_removal_guids and MUST survive failed first
    // despawn + absent-root commit retry!
    let p11_g = a.host.spawn_player("wilson", "KU_r8_p11", "P11").unwrap();
    let _p11_gen = a.register_active_owner("KU_r8_p11", p11_g).unwrap();
    let (p11_bp, p11_inner_twig, p11_outer_flint): (u32, u32, u32) = a
        .host
        .runtime()
        .lua()
        .load(
            r#"
            local p = Ents[...]
            local bp = SpawnPrefab("backpack")
            bp._tags["irreplaceable"] = true
            local inner = SpawnPrefab("twigs")
            bp.components.container:GiveItem(inner, 1)
            local outer = SpawnPrefab("flint")
            p.components.inventory:GiveItem(bp, 1)
            p.components.inventory:GiveItem(outer, 2)
            return bp.GUID, inner.GUID, outer.GUID
            "#,
        )
        .call(p11_g as i64)
        .unwrap();
    let (pkt_p11, _, _) = a.prepare_outbound_migration(311, "2", 777, p11_g, "KU_r8_p11").unwrap();
    a.mark_outbound_prepare_dispatched(311).unwrap();
    let prep_p11 = b.handle_inbound_prepare(&pkt_p11);
    assert_eq!(prep_p11.state, TransferState::PendingIn);
    a.mark_outbound_prepared_remote(311, &prep_p11).unwrap();
    a.mark_outbound_commit_dispatched(311).unwrap();
    let com_p11 = b.handle_inbound_commit("1", "2", 311, "KU_r8_p11", &pkt_p11.payload_hash, pkt_p11.ownership_generation);
    assert_eq!(com_p11.state, TransferState::Committed);
    a.record_outbound_committed_proof_from_ack(311, &com_p11).unwrap();
    a.host.runtime().lua().load("THROW_ON_REMOVE_ONCE_GUID = ...").call::<()>(p11_outer_flint as i64).unwrap();
    assert!(a.commit_outbound_migration(311, "KU_r8_p11", &pkt_p11.payload_hash, pkt_p11.ownership_generation).is_err());
    // Ensure root is absent on retry to exercise transferable_removal_guids recovery path!
    a.host
        .runtime()
        .lua()
        .load("local p = Ents[...]; if p ~= nil and p:IsValid() then p:Remove() end")
        .call::<()>(p11_g as i64)
        .unwrap();
    a.commit_outbound_migration(311, "KU_r8_p11", &pkt_p11.payload_hash, pkt_p11.ownership_generation).unwrap();
    assert!(!a.is_entity_valid(p11_g).unwrap(), "p11 player root must be retired");
    assert!(!a.is_entity_valid(p11_outer_flint).unwrap(), "p11 outer transferable flint must be retired");
    assert!(a.is_entity_valid(p11_bp).unwrap(), "p11 dropped irreplaceable backpack must stay alive");
    assert!(a.is_entity_valid(p11_inner_twig).unwrap(), "p11 ordinary item inside dropped irreplaceable container must stay alive");
    {
        let st = a.host.bridge().entities.lock().unwrap();
        assert!(st.is_valid(p11_bp), "p11 irreplaceable backpack native handle must stay valid");
        assert!(st.is_valid(p11_inner_twig), "p11 inner ordinary item native handle must stay valid");
    }

    // R8 P1-2: migration commit retry MUST apply collect_other_live_players_item_guids
    // filter even when source root is STILL ALIVE (`mark_migrated_away == true`)!
    let p12a_g = a.host.spawn_player("wilson", "KU_r8_p12a", "P12A").unwrap();
    let _p12a_gen = a.register_active_owner("KU_r8_p12a", p12a_g).unwrap();
    let p12b_g = a.host.spawn_player("willow", "KU_r8_p12b", "P12B").unwrap();
    let _p12b_gen = a.register_active_owner("KU_r8_p12b", p12b_g).unwrap();
    let p12_twig: u32 = a
        .host
        .runtime()
        .lua()
        .load(
            r#"
            local p = Ents[...]
            local tw = SpawnPrefab("twigs")
            p.components.inventory:GiveItem(tw, 1)
            local orig_rm = p.Remove
            local hold_once = true
            p.Remove = function(self)
                if hold_once then
                    hold_once = false
                    error("hold p12a root alive once", 0)
                end
                return orig_rm(self)
            end
            return tw.GUID
            "#,
        )
        .call::<i64>(p12a_g as i64)
        .unwrap() as u32;
    let (pkt_p12, _, _) = a.prepare_outbound_migration(312, "2", 777, p12a_g, "KU_r8_p12a").unwrap();
    a.mark_outbound_prepare_dispatched(312).unwrap();
    let prep_p12 = b.handle_inbound_prepare(&pkt_p12);
    assert_eq!(prep_p12.state, TransferState::PendingIn);
    a.mark_outbound_prepared_remote(312, &prep_p12).unwrap();
    a.mark_outbound_commit_dispatched(312).unwrap();
    let com_p12 = b.handle_inbound_commit("1", "2", 312, "KU_r8_p12a", &pkt_p12.payload_hash, pkt_p12.ownership_generation);
    assert_eq!(com_p12.state, TransferState::Committed);
    a.record_outbound_committed_proof_from_ack(312, &com_p12).unwrap();
    a.host.runtime().lua().load("THROW_ON_REMOVE_ONCE_GUID = ...").call::<()>(p12_twig as i64).unwrap();
    assert!(a.commit_outbound_migration(312, "KU_r8_p12a", &pkt_p12.payload_hash, pkt_p12.ownership_generation).is_err());
    assert!(a.is_entity_valid(p12a_g).unwrap(), "p12a root must still be alive before retry");
    assert!(a.is_entity_valid(p12_twig).unwrap(), "p12 twig must still be alive before handoff");
    // Move surviving twig to live Player B before retrying migration commit!
    a.host
        .runtime()
        .lua()
        .load("local pb, tw = Ents[...], Ents[select(2, ...)]; pb.components.inventory:GiveItem(tw, 1)")
        .call::<()>((p12b_g as i64, p12_twig as i64))
        .unwrap();
    a.commit_outbound_migration(312, "KU_r8_p12a", &pkt_p12.payload_hash, pkt_p12.ownership_generation).unwrap();
    assert!(!a.is_entity_valid(p12a_g).unwrap(), "p12a root must retire on retry");
    assert!(a.is_entity_valid(p12_twig).unwrap(), "twig owned by Player B must survive p12a commit retry");
    assert!(a.host.bridge().entities.lock().unwrap().is_valid(p12_twig));

    // R8 P1-3: source root ALREADY absent on the INITIAL verified remote commit
    // MUST succeed in ONE invocation using transferable_removal_guids recovery!
    let p13_g = a.host.spawn_player("wilson", "KU_r8_p13", "P13").unwrap();
    let _p13_gen = a.register_active_owner("KU_r8_p13", p13_g).unwrap();
    let p13_twig: u32 = a
        .host
        .runtime()
        .lua()
        .load("local p = Ents[...]; local tw = SpawnPrefab('twigs'); p.components.inventory:GiveItem(tw, 1); return tw.GUID")
        .call::<i64>(p13_g as i64)
        .unwrap() as u32;
    let (pkt_p13, _, _) = a.prepare_outbound_migration(313, "2", 777, p13_g, "KU_r8_p13").unwrap();
    a.mark_outbound_prepare_dispatched(313).unwrap();
    let prep_p13 = b.handle_inbound_prepare(&pkt_p13);
    assert_eq!(prep_p13.state, TransferState::PendingIn);
    a.mark_outbound_prepared_remote(313, &prep_p13).unwrap();
    a.mark_outbound_commit_dispatched(313).unwrap();
    let com_p13 = b.handle_inbound_commit("1", "2", 313, "KU_r8_p13", &pkt_p13.payload_hash, pkt_p13.ownership_generation);
    assert_eq!(com_p13.state, TransferState::Committed);
    a.record_outbound_committed_proof_from_ack(313, &com_p13).unwrap();
    // Remove root BEFORE the very first commit_outbound_migration call!
    a.host.runtime().lua().load("Ents[...]:Remove()").call::<()>(p13_g as i64).unwrap();
    assert!(!a.is_entity_valid(p13_g).unwrap());
    assert!(a.is_entity_valid(p13_twig).unwrap());
    a.commit_outbound_migration(313, "KU_r8_p13", &pkt_p13.payload_hash, pkt_p13.ownership_generation)
        .expect("absent source root on initial verified remote commit must complete in ONE invocation");
    assert!(!a.is_entity_valid(p13_twig).unwrap(), "single-call absent-root recovery must retire transferable twig");
    assert!(!a.host.bridge().entities.lock().unwrap().is_valid(p13_twig));
}

#[test]
fn mp_r4_redirect_resume_retiring_fairness_deadline_and_mutual_aoi() {
    let (_tmp, vfs) = build_synthetic_vfs();
    let cfg_a = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: "SYNTH_R4B".to_string(),
        world_save_lua: "a2.lua".to_string(),
        world_name: "Synth-A2".to_string(),
        seed: 30,
    };
    let mut a = HybridShardNode::boot_from_save_lua(vfs, "return {}", &cfg_a).unwrap();
    let addr_a = a.client_addr().unwrap();

    // P1-09: Reject empty/whitespace userid on Join!
    let empty_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "   ".to_string(),
                display_name: "Blank".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        read_wire_frame::<ServerWireMessage>(&mut s).unwrap()
    });
    assert!(a.accept_and_join_client().is_err());
    assert!(matches!(empty_j.join().unwrap(), ServerWireMessage::Error { .. }));

    // P1-09: Disconnect cleanup failure retains OwnershipPhase::Retiring until retry succeeds!
    let r_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_ret".to_string(),
                display_name: "Ret".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        match read_wire_frame::<ServerWireMessage>(&mut s).unwrap() {
            ServerWireMessage::Welcome { .. } => s,
            other => panic!("{other:?}"),
        }
    });
    let (r_cid, r_guid) = a.accept_and_join_client().unwrap();
    let r_s = r_j.join().unwrap();
    a.set_inject_disconnect_remove_error(true);
    drop(r_s);
    a.process_client_rpcs(&[r_cid]).unwrap();
    assert_eq!(a.ownership_phase("KU_ret"), Some(OwnershipPhase::Retiring));
    assert!(a.is_entity_valid(r_guid).unwrap());
    let dup_ret = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_ret".to_string(),
                display_name: "RetDup".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        read_wire_frame::<ServerWireMessage>(&mut s).unwrap()
    });
    assert!(a.accept_and_join_client().is_err());
    assert!(matches!(dup_ret.join().unwrap(), ServerWireMessage::Error { .. }));
    a.set_inject_disconnect_remove_error(false);
    a.retry_pending_retire("KU_ret").unwrap();
    assert_eq!(a.ownership_phase("KU_ret"), Some(OwnershipPhase::Retired));
    assert!(!a.is_entity_valid(r_guid).unwrap());

    // Join 2 clients: test frozen movement during PendingOut, P1-07 saturated redirect control slot, & P2-04 mutual AOI!
    fn join_user(
        node: &mut HybridShardNode,
        addr: std::net::SocketAddr,
        uid: &str,
        name: &str,
    ) -> (TcpStream, u32, u32, u64) {
        let u = uid.to_string();
        let n = name.to_string();
        let j = thread::spawn(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            write_wire_frame(
                &mut s,
                &ClientWireMessage::Join {
                    userid: u,
                    display_name: n,
                    prefab: "wilson".to_string(),
                },
            )
            .unwrap();
            match read_wire_frame::<ServerWireMessage>(&mut s).unwrap() {
                ServerWireMessage::Welcome {
                    client_id,
                    player_guid,
                    generation,
                    ..
                } => (s, client_id, player_guid, generation),
                other => panic!("{other:?}"),
            }
        });
        let (cid, guid) = node.accept_and_join_client().unwrap();
        let (s, ack_cid, ack_g, gen) = j.join().unwrap();
        assert_eq!(cid, ack_cid);
        assert_eq!(guid, ack_g);
        (s, cid, guid, gen)
    }
    let (mut s1, c1, g1, gen1) = join_user(&mut a, addr_a, "KU_aoi_1", "A1");
    let (mut s2, c2, g2, _gen2) = join_user(&mut a, addr_a, "KU_aoi_2", "A2");

    // P2-04: Deterministic >64u mutual AOI exclusion + mutual in-range inclusion!
    a.host
        .runtime()
        .lua()
        .load("local g1, g2, d = ...; Ents[g1].Transform:SetPosition(0, 0, 0); Ents[g2].Transform:SetPosition(d, 0, 0)")
        .call::<()>((g1 as i64, g2 as i64, (DEFAULT_MP_CULL_RADIUS + 16.0) as f64))
        .unwrap();
    a.broadcast_frame().unwrap();
    match read_wire_frame::<ServerWireMessage>(&mut s1).unwrap() {
        ServerWireMessage::FrameBroadcast { frame, .. } => {
            assert!(!frame.entities.iter().any(|e| e.guid == g2), "s1 must NOT see far s2");
        }
        other => panic!("{other:?}"),
    }
    match read_wire_frame::<ServerWireMessage>(&mut s2).unwrap() {
        ServerWireMessage::FrameBroadcast { frame, .. } => {
            assert!(!frame.entities.iter().any(|e| e.guid == g1), "s2 must NOT see far s1");
        }
        other => panic!("{other:?}"),
    }
    a.host
        .runtime()
        .lua()
        .load("local g2 = ...; Ents[g2].Transform:SetPosition(3, 0, 0)")
        .call::<()>(g2 as i64)
        .unwrap();
    a.broadcast_frame().unwrap();
    match read_wire_frame::<ServerWireMessage>(&mut s1).unwrap() {
        ServerWireMessage::FrameBroadcast { frame, .. } => {
            assert!(frame.entities.iter().any(|e| e.guid == g2), "s1 must see close s2");
        }
        other => panic!("{other:?}"),
    }
    match read_wire_frame::<ServerWireMessage>(&mut s2).unwrap() {
        ServerWireMessage::FrameBroadcast { frame, .. } => {
            assert!(frame.entities.iter().any(|e| e.guid == g1), "s2 must see close s1");
        }
        other => panic!("{other:?}"),
    }

    // Restored regression: movement frozen while PendingOut!
    let pos_before = a.read_player_vitals(g1).unwrap().pos;
    let _ = a.prepare_outbound_migration(400, "2", 777, g1, "KU_aoi_1").unwrap();
    write_wire_frame(
        &mut s1,
        &ClientWireMessage::Move {
            client_id: c1,
            seq: 1,
            dx: 3.0,
            dz: 0.0,
        },
    )
    .unwrap();
    assert_eq!(a.process_client_rpcs(&[c1]).unwrap(), 0);
    assert_eq!(a.read_player_vitals(g1).unwrap().pos, pos_before);
    assert!(matches!(
        read_wire_frame::<ServerWireMessage>(&mut s1).unwrap(),
        ServerWireMessage::Error { .. }
    ));
    a.rollback_outbound_migration(400).unwrap();

    // P1-07: redirect_and_detach_client MUST refuse an ordinary active client with no committed handoff!
    assert!(a.redirect_and_detach_client(c1, "2", addr_a, 401, g1, gen1, 7777).is_err());

    // Execute a REAL committed migration to a 2nd shard while c1's out_queue is saturated with 16 frames!
    let (_tmp_r, vfs_r) = build_synthetic_vfs();
    let cfg_b2 = DedicatedServerConfig {
        shard_kind: ShardKind::Caves,
        shard_id: "2".to_string(),
        session_id: "SYNTH_R4B".to_string(),
        world_save_lua: "b2.lua".to_string(),
        world_name: "Synth-B2".to_string(),
        seed: 31,
    };
    let mut b2 = HybridShardNode::boot_from_save_lua(vfs_r, "return {}", &cfg_b2).unwrap();
    let addr_b2 = b2.client_addr().unwrap();
    let filled = a.saturate_client_outbound_queue(c1, 16).unwrap();
    assert_eq!(filled, 16);
    let leg_c1 = migrate_player_over_shard_link(&mut a, &mut b2, 401, g1, "KU_aoi_1", 0).unwrap();
    let flushed = a
        .redirect_and_detach_client(
            c1,
            "2",
            addr_b2,
            401,
            leg_c1.dst_guid_after,
            leg_c1.ownership_generation,
            leg_c1.reservation_token,
        )
        .unwrap();
    assert!(flushed);
    assert_eq!(a.pending_redirect_flushed(c1), Some(true));
    // confirm_redirect_completed MUST reject when dst_attached == false!
    assert!(a.confirm_redirect_completed(c1, false).is_err());
    // Client MUST receive RedirectToShard ahead of the 16 queued broadcast/error frames via dedicated slot (P2-02)!
    assert!(matches!(
        read_wire_frame::<ServerWireMessage>(&mut s1).unwrap(),
        ServerWireMessage::RedirectToShard {
            transfer_id: 401,
            new_guid,
            reservation_token,
            ..
        } if new_guid == leg_c1.dst_guid_after && reservation_token == leg_c1.reservation_token
    ));
    let b2_attach = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_b2).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::AttachMigrated {
                userid: "KU_aoi_1".to_string(),
                display_name: "A1".to_string(),
                expected_guid: leg_c1.dst_guid_after,
                generation: leg_c1.ownership_generation,
                reservation_token: leg_c1.reservation_token,
            },
        )
        .unwrap();
        read_wire_frame::<ServerWireMessage>(&mut s).unwrap()
    });
    let (_b2_cid, _) = b2.accept_and_join_client().unwrap();
    assert!(matches!(b2_attach.join().unwrap(), ServerWireMessage::Welcome { .. }));
    a.confirm_redirect_completed(
        c1,
        b2.is_client_attached_for_owner("KU_aoi_1", leg_c1.dst_guid_after, leg_c1.ownership_generation),
    )
    .unwrap();
    assert_eq!(a.pending_redirect_count(), 0);

    // P1-08: Recoverable RedirectClaim over TCP after PendingOut disconnect commit!
    let disc_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_claim".to_string(),
                display_name: "Claim".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        match read_wire_frame::<ServerWireMessage>(&mut s).unwrap() {
            ServerWireMessage::Welcome {
                client_id,
                player_guid,
                generation,
                resume_token,
                ..
            } => (s, client_id, player_guid, generation, resume_token),
            other => panic!("{other:?}"),
        }
    });
    let (cl_cid, cl_guid) = a.accept_and_join_client().unwrap();
    let (cl_s, _, _, cl_gen, cl_rtok) = disc_j.join().unwrap();
    let (cl_pkt, _, _) = a.prepare_outbound_migration(402, "2", 0, cl_guid, "KU_claim").unwrap();
    drop(cl_s);
    a.process_client_rpcs(&[cl_cid]).unwrap();
    a.mark_outbound_prepare_dispatched(402).unwrap();
    let cl_prep = b2.handle_inbound_prepare(&cl_pkt);
    a.mark_outbound_prepared_remote(402, &cl_prep).unwrap();
    a.mark_outbound_commit_dispatched(402).unwrap();
    let cl_com = b2.handle_inbound_commit("1", "2", 402, "KU_claim", &cl_pkt.payload_hash, cl_gen);
    a.record_outbound_committed_proof_from_ack(402, &cl_com).unwrap();
    a.commit_outbound_migration(402, "KU_claim", &cl_pkt.payload_hash, cl_gen).unwrap();
    a.set_redirect_claim_addr("KU_claim", addr_b2).unwrap();
    let claim_rec = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::ResumeSession {
                userid: "KU_claim".to_string(),
                display_name: "Claim".to_string(),
                expected_guid: cl_guid,
                generation: cl_gen,
                resume_token: cl_rtok,
            },
        )
        .unwrap();
        read_wire_frame::<ServerWireMessage>(&mut s).unwrap()
    });
    assert!(a.accept_and_join_client().is_ok());
    assert!(matches!(
        claim_rec.join().unwrap(),
        ServerWireMessage::RedirectToShard {
            transfer_id: 402,
            new_guid,
            ..
        } if new_guid == cl_com.new_guid
    ));

    // P2-03: Strict expired-deadline compliance + separate rotation scheduling fairness!
    let (mut s3, c3, _, _) = join_user(&mut a, addr_a, "KU_rr_3", "R3");
    let exp_t0 = Instant::now();
    let _ = a.broadcast_frame_with_budget(Duration::from_nanos(1)).unwrap();
    assert!(exp_t0.elapsed() < Duration::from_millis(15), "expired 1ns budget must NOT grant 20ms grace");

    // 2-client pool fairness check (s2 & s3) via schedule_broadcast_round(1) + flush_client_queues:
    let mut seen_2 = HashSet::new();
    for _ in 0..4 {
        assert_eq!(a.schedule_broadcast_round(1).unwrap(), 1);
        let _ = a.flush_client_queues(Duration::from_millis(50));
    }
    for (s, cid) in [(&mut s2, c2), (&mut s3, c3)] {
        if matches!(
            read_wire_frame_deadline::<ServerWireMessage>(s, Instant::now() + Duration::from_millis(200)),
            Ok(ServerWireMessage::FrameBroadcast { .. })
        ) {
            seen_2.insert(cid);
        }
    }
    assert_eq!(seen_2.len(), 2, "both clients in 2-client pool must receive frames: {seen_2:?}");
    for s in [&mut s2, &mut s3] {
        while read_wire_frame_deadline::<ServerWireMessage>(s, Instant::now() + Duration::from_millis(30)).is_ok() {}
    }

    // 4-client pool fairness check (s2, s3, s4, s5):
    let (mut s4, c4, _, _) = join_user(&mut a, addr_a, "KU_rr_4", "R4");
    let (mut s5, c5, _, _) = join_user(&mut a, addr_a, "KU_rr_5", "R5");
    let mut seen_cids = HashSet::new();
    for _ in 0..8 {
        assert_eq!(a.schedule_broadcast_round(1).unwrap(), 1);
        let _ = a.flush_client_queues(Duration::from_millis(50));
    }
    for (s, cid) in [(&mut s2, c2), (&mut s3, c3), (&mut s4, c4), (&mut s5, c5)] {
        if matches!(
            read_wire_frame_deadline::<ServerWireMessage>(s, Instant::now() + Duration::from_millis(200)),
            Ok(ServerWireMessage::FrameBroadcast { .. })
        ) {
            seen_cids.insert(cid);
        }
    }
    assert_eq!(seen_cids.len(), 4, "no client may starve under 1-per-tick scheduling: {seen_cids:?}");

    for (s, cid) in [(&mut s2, c2), (&mut s3, c3), (&mut s4, c4), (&mut s5, c5)] {
        write_wire_frame(
            s,
            &ClientWireMessage::Move {
                client_id: cid,
                seq: 1,
                dx: 0.5,
                dz: 0.0,
            },
        )
        .unwrap();
    }
    let mut total_applied = 0usize;
    for _ in 0..8 {
        total_applied += a
            .process_client_rpcs_with_budget(&[c2, c3, c4, c5], Duration::from_millis(20))
            .unwrap();
        if total_applied >= 4 {
            break;
        }
    }
    assert_eq!(total_applied, 4, "all 4 clients must be serviced fairly under tight RPC budget");

    // P2-03: Absolute-deadline regressions (writer kept alive >500ms past 120ms deadline!):
    // (a) partial header (2 bytes then trickle) -> timeout, NOT EOF!
    let hdr_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let hdr_addr = hdr_listener.local_addr().unwrap();
    let hdr_writer = thread::spawn(move || {
        let mut s = TcpStream::connect(hdr_addr).unwrap();
        let _ = s.write_all(&[1u8, 0u8]);
        thread::sleep(Duration::from_millis(550));
    });
    let (mut hdr_srv, _) = accept_with_timeout(&hdr_listener, Duration::from_secs(2)).unwrap();
    let hdr_t0 = Instant::now();
    let hdr_err = read_wire_frame_deadline::<ClientWireMessage>(
        &mut hdr_srv,
        Instant::now() + Duration::from_millis(120),
    )
    .unwrap_err()
    .to_string();
    let hdr_elapsed = hdr_t0.elapsed();
    assert!(hdr_elapsed < Duration::from_millis(450), "partial header ignored deadline: {hdr_elapsed:?}");
    assert!(
        hdr_err.contains("TimedOut") || hdr_err.contains("WouldBlock"),
        "expected TimedOut/WouldBlock on partial header, got: {hdr_err}"
    );
    hdr_writer.join().unwrap();

    // (b) partial body (valid len + trickle bytes kept alive past deadline) -> TimedOut/WouldBlock!
    let trickle_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let trickle_addr = trickle_listener.local_addr().unwrap();
    let writer = thread::spawn(move || {
        let mut s = TcpStream::connect(trickle_addr).unwrap();
        let len = 100u32.to_le_bytes();
        let _ = s.write_all(&len);
        for _ in 0..20 {
            if s.write_all(&[b'x']).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
    });
    let (mut srv_s, _) = accept_with_timeout(&trickle_listener, Duration::from_secs(2)).unwrap();
    let t0 = Instant::now();
    let err = read_wire_frame_deadline::<ClientWireMessage>(
        &mut srv_s,
        Instant::now() + Duration::from_millis(120),
    )
    .unwrap_err()
    .to_string();
    let elapsed = t0.elapsed();
    writer.join().unwrap();
    assert!(elapsed < Duration::from_millis(450), "partial-progress body read ignored absolute deadline: {elapsed:?}");
    assert!(
        err.contains("TimedOut") || err.contains("WouldBlock"),
        "expected TimedOut/WouldBlock on partial body, got: {err}"
    );

    // (c) P2-01: prove positive incomplete partial write (0 < bytes_written < total_bytes)
    // followed by deterministic TimedOut/WouldBlock deadline error!
    let wr_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let wr_addr = wr_listener.local_addr().unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    let (drained_tx, drained_rx) = std::sync::mpsc::channel::<()>();
    let wr_reader = thread::spawn(move || {
        let (mut s, _) = accept_with_timeout(&wr_listener, Duration::from_secs(2)).unwrap();
        let _ = ready_rx.recv();
        // Drain strictly 128 KiB BEFORE the blocking deadline write starts, then
        // stay completely silent past the deadline so chunked writes make positive
        // partial progress and deterministically hit TimedOut before completing!
        let mut drain = vec![0u8; 64 * 1024];
        let mut drained = 0usize;
        while drained < 128 * 1024 {
            match s.read(&mut drain) {
                Ok(0) => break,
                Ok(n) => drained += n,
                Err(_) => break,
            }
        }
        let _ = drained_tx.send(());
        thread::sleep(Duration::from_millis(550));
    });
    let mut wr_cli = TcpStream::connect(wr_addr).unwrap();
    wr_cli.set_nonblocking(true).unwrap();
    let filler = vec![0x41u8; 64 * 1024];
    let mut filled_bytes = 0usize;
    let mut hit_would_block = false;
    while filled_bytes < 64 * 1024 * 1024 {
        match wr_cli.write(&filler) {
            Ok(0) => break,
            Ok(n) => filled_bytes += n,
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                hit_would_block = true;
                break;
            }
            Err(e) => panic!("unexpected filler write error: {e}"),
        }
    }
    assert!(filled_bytes > 0 && hit_would_block, "expected WouldBlock backpressure: filled={filled_bytes}");
    wr_cli.set_nonblocking(false).unwrap();
    ready_tx.send(()).unwrap();
    drained_rx.recv().unwrap();
    thread::sleep(Duration::from_millis(20));
    let big_msg = ServerWireMessage::Error {
        message: "Z".repeat(3 * 1024 * 1024 + 512 * 1024),
    };
    let wr_t0 = Instant::now();
    let (bytes_written, total_bytes, wr_res) = write_wire_frame_deadline_progress(
        &mut wr_cli,
        &big_msg,
        Instant::now() + Duration::from_millis(180),
    )
    .unwrap();
    let wr_elapsed = wr_t0.elapsed();
    let wr_err = match wr_res {
        Err(e) => e.to_string(),
        Ok(()) => panic!(
            "saturated partial write against silent peer MUST hit deadline (filled={filled_bytes} written={bytes_written}/{total_bytes} elapsed={wr_elapsed:?})"
        ),
    };
    assert!(
        bytes_written > 0 && bytes_written < total_bytes,
        "expected positive incomplete partial write (0 < {bytes_written} < {total_bytes})"
    );
    assert!(wr_elapsed < Duration::from_millis(500), "write ignored deadline: {wr_elapsed:?} ({wr_err})");
    assert!(
        wr_err.contains("TimedOut") || wr_err.contains("WouldBlock"),
        "expected TimedOut/WouldBlock on write deadline, got: {wr_err}"
    );
    wr_reader.join().unwrap();
    let _ = ShardLinkMessage::Ack;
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
    assert!(mp_report.wilson_far_aoi_excluded);
    assert!(mp_report.willow_far_aoi_excluded);
    assert!(!mp_report.forest_to_caves.src_ghost_present);
    assert!(!mp_report.caves_to_forest.src_ghost_present);

    let bench = run_spatial_benchmark(vfs, 20261226, 600).unwrap();
    println!("M45_SPATIAL_BENCH={}", serde_json::to_string(&bench).unwrap());
    assert_eq!(bench.exact_guid_mismatches, 0);
    assert!(bench.speedup_x > 1.0);
}
