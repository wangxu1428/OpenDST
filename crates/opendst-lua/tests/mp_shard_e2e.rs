// License: LicenseRef-Freeware-Non-Commercial
//! Stage M4.5 Phase A end-to-end and Codex R2 fault-injection regression tests:
//! 1. Wire framing, non-UTF-8 `TypedLuaValue`, bounded accept, spatial parity.
//! 2. `SetTileNodeId` / `GetTileNodeId` negative fractional rejection.
//! 3. Full 2PC fault-injection suite on synthetic `HybridShardNode`s:
//!    - Provisional join rollback (post-spawn throw leaves Ents/AllPlayers/roster clean)
//!    - Duplicate active `userid` rejected; single-use attach reservation token
//!    - Outbound journal rollback on post-detach throw (backpack `irreplaceable` restored)
//!    - Destination post-spawn staging rollback (zero ghost Ents leak!)
//!    - Pre-commit inventory parity rejection (dropped item aborts before commit, source intact!)
//!    - Two identical prefabs (only one `irreplaceable`) + recursive backpack `irreplaceable` drop
//!    - Lost `Commit` ACK reconciled via `Status` (ZERO duplicate player!)
//!    - Payload-hash conflict rejection & idempotent retry
//!    - `to_shard_id` mismatch rejection
//!    - `PendingOut` freezes movement RPCs
//!    - Per-recipient AOI (>128u apart) + shared sound + disconnect isolation
//! 4. Real Steam `scripts.zip` E2E test + O(1) vs O(N) spatial benchmark.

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
    write_wire_frame, ClientWireMessage, HybridShardNode, MigratePreparePacket, OwnershipPhase,
    ServerWireMessage, TransferState, TypedLuaValue,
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
        std::env::temp_dir().join(format!("opendst_m45_r2_{}_{nonce}", std::process::id()));
    let bundles = dir.join("data/databundles");
    fs::create_dir_all(&bundles).expect("create synthetic bundle dir");
    let main_lua = r#"
        Ents = Ents or {}
        AllPlayers = AllPlayers or {}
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
            if is_container then
                ent.components = {
                    container = {
                        slots = {},
                        GiveItem = function(self, it, slot)
                            self.slots[slot or 1] = it
                        end,
                    }
                }
            end
            function ent:IsValid() return self.entity:IsValid() end
            function ent:HasTag(t) return self._tags[string.lower(t)] == true end
            function ent:Remove()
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
                            if slot ~= nil then
                                self.itemslots[slot] = it
                            else
                                table.insert(self.itemslots, it)
                            end
                        end,
                        GetEquippedItem = function(self, slot)
                            return self.equipslots[slot]
                        end,
                    },
                }
                function p:IsValid() return self.entity:IsValid() end
                function p:AddComponent(name) self.components[name] = self.components[name] or {} end
                function p:Remove()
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
                        prefab = self.prefab,
                        x = 0, y = 0, z = 0,
                        data = {
                            health = self.components.health.currenthealth,
                            hunger = self.components.hunger.current,
                            sanity = self.components.sanity.current,
                            inv = inv,
                            eq = eq,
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
            if prefab == "backpack" then
                return make_item("backpack", {}, true)
            end
            if prefab == "chester_eyebone" then
                return make_item("chester_eyebone", { irreplaceable = true }, false)
            end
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
            for tx = 0, 63 do
                for ty = 0, 63 do
                    w.Map:SetTile(tx, ty, 2)
                end
            end
            w.components = {
                clock = {},
                playerspawner = {
                    SpawnAtNextLocation = function(_self, _w, p)
                        p.Transform:SetPosition(0, 0, 0)
                    end,
                },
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
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local_addr");
    let msg = ClientWireMessage::Join {
        userid: "KU_test_1".to_string(),
        display_name: "Wilson".to_string(),
        prefab: "wilson".to_string(),
    };
    let sent = msg.clone();
    let client = thread::spawn(move || {
        let mut s = TcpStream::connect(addr).expect("connect");
        write_wire_frame(&mut s, &sent).expect("write frame");
    });
    let (mut server_stream, _) =
        accept_with_timeout(&listener, Duration::from_secs(2)).expect("accept");
    let got: ClientWireMessage = read_wire_frame(&mut server_stream).expect("read frame");
    client.join().expect("client thread");
    assert_eq!(got, msg);

    let idle = TcpListener::bind("127.0.0.1:0").expect("bind idle");
    let err = accept_with_timeout(&idle, Duration::from_millis(40)).expect_err("must timeout");
    assert!(err.to_string().contains("timed out"));

    let rt = LuaRuntime::new(Arc::new(EmptyProvider)).expect("rt");
    let lua = rt.lua();
    let raw_tbl: mlua::Value = lua
        .load(r#"return { [1] = "axe", ["1"] = true, raw = "\xff\xfe\x80abc" }"#)
        .eval()
        .unwrap();
    let mut nodes = 0;
    let mut active = HashSet::new();
    let encoded = encode_lua_value(raw_tbl, 0, &mut nodes, &mut active).unwrap();
    let json = serde_json::to_string(&encoded).unwrap();
    let back: TypedLuaValue = serde_json::from_str(&json).unwrap();
    assert_eq!(back, encoded);
    let mut dec_nodes = 0;
    let decoded = decode_lua_value(lua, &back, 0, &mut dec_nodes).unwrap();
    let round_ok: bool = lua
        .load(
            r#"
            local t = ...
            return t[1] == "axe" and t["1"] == true and #t.raw == 6
                and string.byte(t.raw, 1) == 0xff and string.byte(t.raw, 2) == 0xfe and string.byte(t.raw, 3) == 0x80
            "#,
        )
        .call(decoded)
        .unwrap();
    assert!(round_ok);

    let bad_val: mlua::Value = lua.load("return { fn = function() end }").eval().unwrap();
    let mut n2 = 0;
    let mut a2 = HashSet::new();
    assert!(encode_lua_value(bad_val, 0, &mut n2, &mut a2)
        .unwrap_err()
        .to_string()
        .contains("unsupported"));

    let mut store = EntityStore::new();
    for i in 0..400u32 {
        let g = store.create_entity().unwrap();
        store.mark_component(g, NativeComponentKind::Transform);
        store.set_position(g, ((i % 20) as f32) * 5.0 - 50.0, (i % 3) as f32 * 0.5, ((i / 20) as f32) * 5.0 - 50.0);
        if i % 3 == 0 {
            store.add_tag(g, "tree");
        }
        if i % 7 == 0 {
            store.add_tag(g, "INLIMBO");
        }
    }
    let report = run_spatial_benchmark_on_store(&mut store, 42, 200).unwrap();
    assert_eq!(report.exact_guid_mismatches, 0);
    assert_eq!(report.exact_parity_pct, 100.0);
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
        Map:SetTileNodeId(0, -0.1, 42)
        Map:SetTileNodeId(0/0, 3, 42)
        assert(Map:GetTileNodeId(0, 3) == 9)
        assert(Map:GetTileNodeId(-0.5, 3) == 0)
        OPENDST_MAP:SetTileNodeId(-0.5, 3, 99)
        assert(OPENDST_MAP:GetTileNodeId(0, 3) == 9)
        assert(OPENDST_MAP:GetTileNodeId(-0.5, 3) == 0)
        "#,
    )
    .exec()
    .unwrap();
}

#[test]
fn mp_r2_2pc_fault_injection_recursive_irreplaceable_lost_ack_and_isolation() {
    let (_tmp, vfs) = build_synthetic_vfs();
    let cfg_a = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: "SYNTH_R2".to_string(),
        world_save_lua: "a.lua".to_string(),
        world_name: "Synth-A".to_string(),
        seed: 1,
    };
    let cfg_b = DedicatedServerConfig {
        shard_kind: ShardKind::Caves,
        shard_id: "2".to_string(),
        session_id: "SYNTH_R2".to_string(),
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

    // P1-08: Provisional join failure rolls back ALL spawned entities, AllPlayers, and roster.
    let pre_join_ents = a.live_entity_count().unwrap();
    let addr_a = a.client_addr().unwrap();
    a.set_inject_join_after_spawn_error(true);
    let fail_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_fail_join".to_string(),
                display_name: "Fail".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        let _ = read_wire_frame::<ServerWireMessage>(&mut s);
    });
    assert!(a.accept_and_join_client().is_err());
    fail_j.join().unwrap();
    a.set_inject_join_after_spawn_error(false);
    assert_eq!(a.live_entity_count().unwrap(), pre_join_ents);
    assert!(!a.has_player_userid("KU_fail_join").unwrap());
    assert!(a.ownership_phase("KU_fail_join").is_none());

    // Spawn Wilson on A carrying:
    // - slot 1: normal "flint"
    // - slot 2: "flint" ALSO tagged irreplaceable (tests multiplicity P2-04!)
    // - equip body: backpack containing twigs + irreplaceable chester_eyebone (tests recursive P1-10!)
    let wilson_guid = a.host.spawn_player("wilson", "KU_w", "Wilson").unwrap();
    let _gen_a = a.register_active_owner("KU_w", wilson_guid).unwrap();
    let (eb_guid, irrep_flint_guid, norm_flint_guid): (u32, u32, u32) = a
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
            local tw = SpawnPrefab("twigs")
            local eb = SpawnPrefab("chester_eyebone")
            bp.components.container:GiveItem(tw, 1)
            bp.components.container:GiveItem(eb, 2)
            p.components.inventory:GiveItem(f_norm, 1)
            p.components.inventory:GiveItem(f_irrep, 2)
            p.components.inventory.equipslots["body"] = bp
            return eb.GUID, f_irrep.GUID, f_norm.GUID
            "#,
        )
        .call::<(i64, i64, i64)>(wilson_guid as i64)
        .map(|(x, y, z)| (x as u32, y as u32, z as u32))
        .unwrap();

    // P1-04 & P1-05: Outbound failure after detach immediately restores backpack eyebone & irrep flint.
    a.set_inject_outbound_after_detach_error(true);
    let out_err = a.prepare_outbound_migration(99, "2", 777, wilson_guid, "KU_w");
    assert!(out_err.is_err());
    a.set_inject_outbound_after_detach_error(false);
    assert!(!a.has_pending_outbound(99));
    assert_eq!(a.ownership_phase("KU_w"), Some(OwnershipPhase::Active));
    let restored = a.read_player_vitals(wilson_guid).unwrap();
    assert!(restored.items.iter().any(|i| i.guid == eb_guid));
    assert!(restored.items.iter().any(|i| i.guid == irrep_flint_guid));
    assert!(restored.items.iter().any(|i| i.guid == norm_flint_guid));

    // P1-07: Destination post-spawn staging failure leaves 0 ghost entities & source intact.
    let b_ents_pre = b.live_entity_count().unwrap();
    b.set_inject_dst_post_spawn_error(true);
    assert!(migrate_player_over_shard_link(&mut a, &mut b, 100, wilson_guid, "KU_w", 777).is_err());
    b.set_inject_dst_post_spawn_error(false);
    assert_eq!(b.live_entity_count().unwrap(), b_ents_pre);
    assert!(a.is_entity_valid(wilson_guid).unwrap());

    // P1-11 & P2-04: Pre-commit parity rejects transfer when destination drops twigs inside backpack.
    b.host
        .runtime()
        .lua()
        .load("DROP_ITEM_ON_RESTORE = true")
        .exec()
        .unwrap();
    let parity_err = migrate_player_over_shard_link(&mut a, &mut b, 101, wilson_guid, "KU_w", 777)
        .expect_err("must abort on item loss");
    assert!(parity_err.to_string().contains("parity mismatch"));
    assert_eq!(b.live_entity_count().unwrap(), b_ents_pre);
    assert!(a.is_entity_valid(wilson_guid).unwrap());
    b.host
        .runtime()
        .lua()
        .load("DROP_ITEM_ON_RESTORE = false")
        .exec()
        .unwrap();

    // P1-02 + P1-10 + P2-04: Successful migration with SIMULATED LOST COMMIT ACK!
    // Source MUST reconcile via Status and NOT duplicate Wilson!
    b.set_simulate_lost_commit_ack(true);
    let leg = migrate_player_over_shard_link(&mut a, &mut b, 102, wilson_guid, "KU_w", 777)
        .expect("reconciled migration must succeed");
    assert!(leg.reconciled_lost_ack);
    assert!(!leg.src_ghost_present);
    assert_eq!(leg.placed_at_portal_id, Some(777));
    assert_eq!(
        leg.dropped_irreplaceables,
        vec!["chester_eyebone".to_string(), "flint".to_string()]
    );
    // Exact multiplicity preserved: normal flint + backpack + twigs transferred; irrep flint + eyebone stayed on A!
    let transferred_prefabs: Vec<&str> = leg.inventory_after.iter().map(|e| e.prefab.as_str()).collect();
    assert_eq!(transferred_prefabs, vec!["backpack", "twigs", "flint"]);
    assert!(a.is_entity_valid(eb_guid).unwrap());
    assert!(a.is_entity_valid(irrep_flint_guid).unwrap());

    // P1-03 & P1-09: Conflicting payload_hash reuse AND wrong to_shard_id rejected!
    let bad_shard = MigratePreparePacket {
        transfer_id: 102,
        ownership_generation: leg.ownership_generation,
        from_shard_id: "1".to_string(),
        to_shard_id: "999".to_string(),
        target_portal_id: 777,
        userid: "KU_w".to_string(),
        display_name: "Wilson".to_string(),
        prefab: "wilson".to_string(),
        payload_hash: "deadbeef".to_string(),
        expected_health: 150.0,
        expected_hunger: 150.0,
        expected_sanity: 200.0,
        expected_inventory: vec![],
        save_record: TypedLuaValue::Table(vec![]),
    };
    assert_eq!(b.handle_inbound_prepare(&bad_shard).state, TransferState::Rejected);
    let mut bad_hash = bad_shard;
    bad_hash.to_shard_id = "2".to_string();
    assert_eq!(b.handle_inbound_prepare(&bad_hash).state, TransferState::Rejected);

    // P1-09: AttachMigrated succeeds once with reservation_token, replay REJECTED!
    let addr_b = b.client_addr().unwrap();
    let tok = leg.reservation_token;
    let gen = leg.ownership_generation;
    let dst_g = leg.dst_guid_after;
    let attach1 = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_b).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::AttachMigrated {
                userid: "KU_w".to_string(),
                display_name: "Wilson".to_string(),
                expected_guid: dst_g,
                generation: gen,
                reservation_token: tok,
            },
        )
        .unwrap();
        read_wire_frame::<ServerWireMessage>(&mut s).unwrap()
    });
    assert!(b.accept_and_join_client().is_ok());
    assert!(matches!(attach1.join().unwrap(), ServerWireMessage::Welcome { .. }));

    let attach_replay = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_b).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::AttachMigrated {
                userid: "KU_w".to_string(),
                display_name: "Wilson".to_string(),
                expected_guid: dst_g,
                generation: gen,
                reservation_token: tok,
            },
        )
        .unwrap();
        let _ = read_wire_frame::<ServerWireMessage>(&mut s);
    });
    assert!(b.accept_and_join_client().is_err(), "replayed token must be rejected");
    attach_replay.join().unwrap();

    // P1-09: Duplicate active userid Join rejected + per-recipient AOI + disconnect isolation!
    let c1_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_aoi_1".to_string(),
                display_name: "Wilson".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        match read_wire_frame::<ServerWireMessage>(&mut s).unwrap() {
            ServerWireMessage::Welcome { client_id, player_guid, .. } => (s, client_id, player_guid),
            other => panic!("{other:?}"),
        }
    });
    let (c1_id, g1) = a.accept_and_join_client().unwrap();
    let (mut c1_s, _, _) = c1_j.join().unwrap();

    let dup_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_aoi_1".to_string(),
                display_name: "Dup".to_string(),
                prefab: "wilson".to_string(),
            },
        )
        .unwrap();
        let _ = read_wire_frame::<ServerWireMessage>(&mut s);
    });
    assert!(a.accept_and_join_client().is_err(), "duplicate userid must be rejected");
    dup_j.join().unwrap();

    let c2_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr_a).unwrap();
        write_wire_frame(
            &mut s,
            &ClientWireMessage::Join {
                userid: "KU_aoi_2".to_string(),
                display_name: "Willow".to_string(),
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
    let (mut c2_s, _, _) = c2_j.join().unwrap();
    a.host
        .runtime()
        .lua()
        .load("local g = ...; Ents[g].Transform:SetPosition(200, 0, 0)")
        .call::<()>(g2 as i64)
        .unwrap();
    {
        let mut st = a.host.bridge().entities.lock().unwrap();
        st.push_sound_event(SoundEventRecord {
            guid: g1,
            path: "dontstarve/test/ping".to_string(),
            name: None,
            volume: 1.0,
            pos: [0.0, 0.0, 0.0],
            is_kill: false,
        });
    }
    a.broadcast_frame().unwrap();
    let f1 = match read_wire_frame::<ServerWireMessage>(&mut c1_s).unwrap() {
        ServerWireMessage::FrameBroadcast { frame, .. } => frame,
        other => panic!("{other:?}"),
    };
    let f2 = match read_wire_frame::<ServerWireMessage>(&mut c2_s).unwrap() {
        ServerWireMessage::FrameBroadcast { frame, .. } => frame,
        other => panic!("{other:?}"),
    };
    let f1_ids: HashSet<u32> = f1.entities.iter().map(|e| e.guid).collect();
    let f2_ids: HashSet<u32> = f2.entities.iter().map(|e| e.guid).collect();
    assert!(f1_ids.contains(&g1) && !f1_ids.contains(&g2));
    assert!(f2_ids.contains(&g2) && !f2_ids.contains(&g1));
    assert_eq!(f1.sound_events.len(), 1);
    assert_eq!(f2.sound_events.len(), 1);

    drop(c1_s);
    write_wire_frame(
        &mut c2_s,
        &ClientWireMessage::Move {
            client_id: c2_id,
            seq: 1,
            dx: 2.0,
            dz: 0.0,
        },
    )
    .unwrap();
    assert_eq!(a.process_client_rpcs(&[c1_id, c2_id]).unwrap(), 1);
    assert!(!a.is_entity_valid(g1).unwrap());
    assert!(a.is_entity_valid(g2).unwrap());

    // P1-06: Movement rejected while PendingOut!
    let _ = a.prepare_outbound_migration(200, "2", 777, g2, "KU_aoi_2").unwrap();
    assert_eq!(a.ownership_phase("KU_aoi_2"), Some(OwnershipPhase::PendingOut));
    let p2_before = a.read_player_vitals(g2).unwrap().pos;
    write_wire_frame(
        &mut c2_s,
        &ClientWireMessage::Move {
            client_id: c2_id,
            seq: 2,
            dx: 3.0,
            dz: 0.0,
        },
    )
    .unwrap();
    assert_eq!(a.process_client_rpcs(&[c2_id]).unwrap(), 0);
    assert_eq!(a.read_player_vitals(g2).unwrap().pos, p2_before);
    a.rollback_outbound_migration(200).unwrap();
}

#[test]
fn m45_mp_sync_forest_caves_migration_and_spatial_bench_steam() {
    let Ok(install) = DstInstallation::discover() else {
        eprintln!("SKIP: Steam Don't Starve Together installation not found");
        return;
    };
    let vfs = Arc::new(VirtualFs::open(install).expect("open read-only Steam VFS"));
    let mp_report = run_hybrid_mp_e2e(Arc::clone(&vfs), 20261226)
        .expect("2-client sync + 2PC Forest<->Caves<->Forest migration E2E");
    println!("M45_MP_E2E={}", serde_json::to_string(&mp_report).unwrap());
    assert_eq!(mp_report.client_count, 2);
    assert!(mp_report.client1_saw_client2);
    assert!(mp_report.client2_saw_client1);
    assert!(mp_report.client1_saw_client2_in_frame_ents);
    assert!(mp_report.client2_saw_client1_in_frame_ents);
    assert!(mp_report.willow_stayed_in_forest);
    assert!(mp_report.caves_wilson_received_frames);
    assert!(mp_report.caves_wilson_moved_distance >= 1.0);
    assert!(mp_report.wilson_returned_visible_to_willow);
    assert!(mp_report.wilson_returned_in_willow_frame_ents);
    assert!(!mp_report.forest_to_caves.src_ghost_present);
    assert_eq!(
        mp_report.forest_to_caves.inventory_before,
        mp_report.forest_to_caves.inventory_after
    );
    assert!(!mp_report.caves_to_forest.src_ghost_present);
    assert_eq!(
        mp_report.caves_to_forest.inventory_before,
        mp_report.caves_to_forest.inventory_after
    );

    let bench = run_spatial_benchmark(vfs, 20261226, 600).unwrap();
    println!("M45_SPATIAL_BENCH={}", serde_json::to_string(&bench).unwrap());
    assert_eq!(bench.exact_guid_mismatches, 0);
    assert_eq!(bench.exact_parity_pct, 100.0);
    assert!(bench.speedup_x > 1.0);
}
