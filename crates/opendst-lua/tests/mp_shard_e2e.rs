// License: LicenseRef-Freeware-Non-Commercial
//! Stage M4.5 Phase A end-to-end and audit regression tests:
//! 1. Wire framing, non-UTF-8 `TypedLuaValue` lossless round-trip, unsupported
//!    type rejection, bounded `accept_with_timeout`, and synthetic spatial parity.
//! 2. `SetTileNodeId` / `GetTileNodeId` negative fractional coordinate rejection.
//! 3. Full synthetic `HybridShardNode` tests over real loopback TCP:
//!    - Failed migration rollback (source + `irreplaceable` preserved, zero ghost on dst)
//!    - Committed migration drops `irreplaceable` on source & transfers normal items
//!    - Target `worldmigrator` portal placement (`target_portal_id`)
//!    - `transfer_id` idempotency (no duplicate spawn + mismatched userid rejected)
//!    - Per-client TCP disconnect isolation (healthy peer continues moving & receiving)
//!    - Per-recipient AOI focus (>128u apart) + shared sound event delivery
//! 4. Real Steam `scripts.zip` E2E test: 2-client loopback TCP sync (Wilson &
//!    Willow), seamless Forest <-> Caves (with live client TCP redirect & Caves
//!    movement) <-> Forest migration, canonical inventory parity, and O(1) vs
//!    O(N) spatial benchmark.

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
    write_wire_frame, ClientWireMessage, HybridShardNode, MigratePlayerPacket, ServerWireMessage,
    TypedLuaValue,
};
use opendst_lua::{
    install_anim_sound_net, install_entity_bridge, install_server_env_with_bridge,
    DedicatedServerConfig, EntityStore, LuaError, LuaRuntime, PersistentStore, ScriptProvider,
    ServerRuntimeState, SimWorldBridge,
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
    // Local file header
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
    // Central directory header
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
    // End of central directory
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
    let dir = std::env::temp_dir().join(format!("opendst_m45_synth_{}_{nonce}", std::process::id()));
    let bundles = dir.join("data/databundles");
    fs::create_dir_all(&bundles).expect("create synthetic bundle dir");
    let main_lua = r#"
        Ents = Ents or {}
        AllPlayers = AllPlayers or {}
        EQUIPSLOTS = { HANDS = "hands" }
        function OnRemoveEntity(guid)
            Ents[guid] = nil
        end
        local function CreateEntity()
            local e = TheSim:CreateEntity()
            return { entity = e, GUID = e:GetGUID() }
        end
        local function make_item(prefab, tags)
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
            function ent:IsValid() return self.entity:IsValid() end
            function ent:HasTag(t) return self._tags[string.lower(t)] == true end
            function ent:Remove()
                Ents[self.GUID] = nil
                self.entity:Retire()
            end
            function ent:ReturnToScene() self._returned = true end
            function ent:GetSaveRecord()
                return { prefab = self.prefab, tags = self._tags }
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
                        GiveItem = function(self, it)
                            table.insert(self.itemslots, it)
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
                    for k, it in pairs(self.components.inventory.itemslots) do
                        if it ~= nil then inv[k] = it:GetSaveRecord() end
                    end
                    return {
                        prefab = self.prefab,
                        x = 0, y = 0, z = 0,
                        data = {
                            health = self.components.health.currenthealth,
                            hunger = self.components.hunger.current,
                            sanity = self.components.sanity.current,
                            inv = inv,
                        },
                    }
                end
                Ents[p.GUID] = p
                return p
            end
            if prefab == "portal_marker" then
                local e = make_item("portal_marker", {})
                e.components = { worldmigrator = { id = 777 } }
                return e
            end
            local tags = {}
            if prefab == "chester_eyebone" then tags["irreplaceable"] = true end
            return make_item(prefab, tags)
        end
        function SpawnSaveRecord(saved, _newents)
            if rawget(_G, "FORCE_FAIL_SPAWN") == true or saved.fail_spawn then
                error("simulated SpawnSaveRecord failure")
            end
            local p = SpawnPrefab(saved.prefab)
            if saved.data then
                p.components.health.currenthealth = saved.data.health or 150
                p.components.hunger.current = saved.data.hunger or 150
                p.components.sanity.current = saved.data.sanity or 200
                if saved.data.inv then
                    for k, rec in pairs(saved.data.inv) do
                        p.components.inventory.itemslots[k] = make_item(rec.prefab, rec.tags)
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
                local dummy = make_item("rock_dummy", {})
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
    assert!(err.to_string().contains("timed out"), "unexpected: {err}");

    let rt = LuaRuntime::new(Arc::new(EmptyProvider)).expect("rt");
    let lua = rt.lua();
    let raw_tbl: mlua::Value = lua
        .load(r#"return { [1] = "axe", ["1"] = true, raw = "\xff\xfe\x80abc" }"#)
        .eval()
        .expect("eval raw table");
    let mut nodes = 0;
    let mut active = HashSet::new();
    let encoded = encode_lua_value(raw_tbl, 0, &mut nodes, &mut active).expect("encode lossless");
    let json = serde_json::to_string(&encoded).expect("serialize");
    let back: TypedLuaValue = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, encoded);
    let mut dec_nodes = 0;
    let decoded = decode_lua_value(lua, &back, 0, &mut dec_nodes).expect("decode lossless");
    let round_ok: bool = lua
        .load(
            r#"
            local t = ...
            return t[1] == "axe" and t["1"] == true and #t.raw == 6
                and string.byte(t.raw, 1) == 0xff
                and string.byte(t.raw, 2) == 0xfe
                and string.byte(t.raw, 3) == 0x80
            "#,
        )
        .call(decoded)
        .expect("verify lossless round-trip");
    assert!(round_ok);

    let bad_val: mlua::Value = lua.load("return { fn = function() end }").eval().unwrap();
    let mut n2 = 0;
    let mut a2 = HashSet::new();
    let enc_err = encode_lua_value(bad_val, 0, &mut n2, &mut a2).expect_err("reject function");
    assert!(enc_err.to_string().contains("unsupported"));

    let mut store = EntityStore::new();
    for i in 0..400u32 {
        let g = store.create_entity().expect("create_entity");
        store.mark_component(g, NativeComponentKind::Transform);
        let x = ((i % 20) as f32) * 5.0 - 50.0;
        let z = ((i / 20) as f32) * 5.0 - 50.0;
        store.set_position(g, x, (i % 3) as f32 * 0.5, z);
        if i % 3 == 0 {
            store.add_tag(g, "tree");
        }
        if i % 5 == 0 {
            store.add_tag(g, "pickable");
        }
        if i % 7 == 0 {
            store.add_tag(g, "INLIMBO");
        }
        if i % 11 == 0 {
            store.add_tag(g, "_inventoryitem");
        }
    }
    let report = run_spatial_benchmark_on_store(&mut store, 42, 200)
        .expect("synthetic spatial bench parity");
    assert_eq!(report.exact_guid_mismatches, 0);
    assert_eq!(report.exact_parity_pct, 100.0);
    assert_eq!(report.query_count, 200);
}

#[test]
fn map_set_and_get_tile_node_id_reject_negative_fractional_coords() {
    let rt = LuaRuntime::new(Arc::new(EmptyProvider)).expect("rt");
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
        assert(Map:GetTileNodeId(0, 3) == 9, "negative fractional SetTileNodeId must not touch (0,3)")
        assert(Map:GetTileNodeId(-0.5, 3) == 0, "negative fractional GetTileNodeId must return 0")
        OPENDST_MAP:SetTileNodeId(-0.5, 3, 99)
        assert(OPENDST_MAP:GetTileNodeId(0, 3) == 9)
        assert(OPENDST_MAP:GetTileNodeId(-0.5, 3) == 0)
        "#,
    )
    .exec()
    .expect("tile node negative fractional guard");
}

#[test]
fn mp_two_phase_rollback_irreplaceable_portal_idempotency_isolation_and_aoi() {
    let (_tmp, vfs) = build_synthetic_vfs();
    let cfg_a = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: "SYNTH_MP".to_string(),
        world_save_lua: "a.lua".to_string(),
        world_name: "Synth-Forest".to_string(),
        seed: 1,
    };
    let cfg_b = DedicatedServerConfig {
        shard_kind: ShardKind::Caves,
        shard_id: "2".to_string(),
        session_id: "SYNTH_MP".to_string(),
        world_save_lua: "b.lua".to_string(),
        world_name: "Synth-Caves".to_string(),
        seed: 2,
    };
    let mut shard_a = HybridShardNode::boot_from_save_lua(Arc::clone(&vfs), "return {}", &cfg_a)
        .expect("boot synthetic shard A");
    let mut shard_b = HybridShardNode::boot_from_save_lua(vfs, "return {}", &cfg_b)
        .expect("boot synthetic shard B");

    // Place target portal 777 at (50, 0, -40) on shard B.
    shard_b
        .host
        .runtime()
        .lua()
        .load(
            r#"
            local p = SpawnPrefab("portal_marker")
            p.Transform:SetPosition(50, 0, -40)
            "#,
        )
        .exec()
        .expect("spawn portal 777");

    // Spawn Wilson on shard A carrying both axe AND irreplaceable chester_eyebone.
    let wilson_guid = shard_a
        .host
        .spawn_player("wilson", "KU_synth_1", "Wilson")
        .expect("spawn wilson");
    let eyebone_guid: u32 = shard_a
        .host
        .runtime()
        .lua()
        .load(
            r#"
            local p = Ents[...]
            local axe = SpawnPrefab("axe")
            local eb = SpawnPrefab("chester_eyebone")
            p.components.inventory:GiveItem(axe)
            p.components.inventory:GiveItem(eb)
            return eb.GUID
            "#,
        )
        .call::<i64>(wilson_guid as i64)
        .expect("give axe + eyebone") as u32;

    // 1. Failed migration rollback: source Wilson, axe, and eyebone stay intact; dst roster unchanged.
    shard_b
        .host
        .runtime()
        .lua()
        .load("FORCE_FAIL_SPAWN = true")
        .exec()
        .unwrap();
    let dst_ents_pre_fail = shard_b.live_entity_count().unwrap();
    let fail_res = migrate_player_over_shard_link(&mut shard_a, &mut shard_b, 10, wilson_guid, 777);
    assert!(fail_res.is_err(), "expected forced migration failure");
    assert!(shard_a.is_entity_valid(wilson_guid).unwrap(), "source player must survive failed migration");
    let after_fail = shard_a.read_player_vitals(wilson_guid).unwrap();
    assert!(after_fail.has_axe, "axe must survive rollback");
    assert!(
        after_fail
            .inventory
            .iter()
            .any(|i| i.prefab == "chester_eyebone"),
        "irreplaceable eyebone must be re-attached on rollback"
    );
    assert_eq!(shard_b.live_entity_count().unwrap(), dst_ents_pre_fail);
    assert!(shard_b
        .host
        .bridge()
        .state
        .lock()
        .unwrap()
        .connected_clients
        .is_empty());

    // 2. Successful migration: drops eyebone on shard A, transfers axe to shard B, honors portal 777.
    shard_b
        .host
        .runtime()
        .lua()
        .load("FORCE_FAIL_SPAWN = false")
        .exec()
        .unwrap();
    let leg = migrate_player_over_shard_link(&mut shard_a, &mut shard_b, 11, wilson_guid, 777)
        .expect("migration must succeed");
    assert!(!leg.src_ghost_present);
    assert_eq!(leg.dropped_irreplaceables, vec!["chester_eyebone".to_string()]);
    assert!(leg.has_axe_after);
    assert_eq!(leg.inventory_after.len(), 1);
    assert_eq!(leg.inventory_after[0].prefab, "axe");
    assert_eq!(leg.placed_at_portal_id, Some(777));
    assert!(
        shard_a.is_entity_valid(eyebone_guid).unwrap(),
        "dropped irreplaceable eyebone must remain alive in source shard"
    );
    let arrived_pos = shard_b.read_player_vitals(leg.dst_guid_after).unwrap().pos;
    assert!((arrived_pos[0] - 50.0).abs() < 1e-3 && (arrived_pos[2] + 40.0).abs() < 1e-3);

    // 3. Idempotent transfer_id retry: no duplicate spawn; mismatched userid rejected.
    let dst_ents_after = shard_b.live_entity_count().unwrap();
    let dup_pkt = MigratePlayerPacket {
        transfer_id: 11,
        from_shard_id: "1".to_string(),
        to_shard_id: "2".to_string(),
        target_portal_id: 777,
        userid: "KU_synth_1".to_string(),
        display_name: "Wilson".to_string(),
        prefab: "wilson".to_string(),
        save_record: TypedLuaValue::Table(vec![]),
    };
    let replay_ack = shard_b.process_inbound_migration(&dup_pkt);
    assert!(replay_ack.accepted);
    assert_eq!(replay_ack.new_guid, leg.dst_guid_after);
    assert_eq!(shard_b.live_entity_count().unwrap(), dst_ents_after);
    let mut bad_uid_pkt = dup_pkt;
    bad_uid_pkt.userid = "KU_impostor".to_string();
    assert!(!shard_b.process_inbound_migration(&bad_uid_pkt).accepted);

    // 4. Per-recipient AOI focus (>128u apart) + shared sound event + disconnect isolation.
    let addr = shard_a.client_addr().unwrap();
    let c1_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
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
            ServerWireMessage::Welcome {
                client_id,
                player_guid,
                ..
            } => (s, client_id, player_guid),
            other => panic!("unexpected {other:?}"),
        }
    });
    let (c1_id, g1) = shard_a.accept_and_join_client().unwrap();
    let (mut c1_s, _, _) = c1_j.join().unwrap();

    let c2_j = thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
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
            ServerWireMessage::Welcome {
                client_id,
                player_guid,
                ..
            } => (s, client_id, player_guid),
            other => panic!("unexpected {other:?}"),
        }
    });
    let (c2_id, g2) = shard_a.accept_and_join_client().unwrap();
    let (mut c2_s, _, _) = c2_j.join().unwrap();

    // Place Willow at (200, 0, 0), >128u from Wilson at (0, 0, 0).
    shard_a
        .host
        .runtime()
        .lua()
        .load("local g = ...; Ents[g].Transform:SetPosition(200, 0, 0)")
        .call::<()>(g2 as i64)
        .unwrap();
    {
        let mut st = shard_a.host.bridge().entities.lock().unwrap();
        st.push_sound_event(opendst_lua::SoundEventRecord {
            guid: g1,
            path: "dontstarve/test/ping".to_string(),
            name: None,
            volume: 1.0,
            pos: [0.0, 0.0, 0.0],
            is_kill: false,
        });
    }
    shard_a.broadcast_frame().unwrap();
    let f1 = match read_wire_frame::<ServerWireMessage>(&mut c1_s).unwrap() {
        ServerWireMessage::FrameBroadcast { frame, .. } => frame,
        other => panic!("unexpected {other:?}"),
    };
    let f2 = match read_wire_frame::<ServerWireMessage>(&mut c2_s).unwrap() {
        ServerWireMessage::FrameBroadcast { frame, .. } => frame,
        other => panic!("unexpected {other:?}"),
    };
    let f1_ids: HashSet<u32> = f1.entities.iter().map(|e| e.guid).collect();
    let f2_ids: HashSet<u32> = f2.entities.iter().map(|e| e.guid).collect();
    assert_eq!(f1.player_guid, g1);
    assert_eq!(f2.player_guid, g2);
    assert!(f1_ids.contains(&g1) && !f1_ids.contains(&g2), "c1 AOI must center on g1 only");
    assert!(f2_ids.contains(&g2) && !f2_ids.contains(&g1), "c2 AOI must center on g2 only");
    assert_eq!(f1.sound_events.len(), 1);
    assert_eq!(f2.sound_events.len(), 1);

    // Drop client 1 abruptly; client 2 must continue unaffected.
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
    let applied = shard_a.process_client_rpcs(&[c1_id, c2_id]).unwrap();
    assert_eq!(applied, 1, "healthy client 2 Move RPC must succeed despite client 1 drop");
    assert!(!shard_a.is_entity_valid(g1).unwrap(), "dropped client 1 entity must be retired");
    assert!(shard_a.is_entity_valid(g2).unwrap());
    let p2_after = shard_a.read_player_vitals(g2).unwrap().pos;
    assert!((p2_after[0] - 202.0).abs() < 1e-3);
}

#[test]
fn m45_mp_sync_forest_caves_migration_and_spatial_bench_steam() {
    let Ok(install) = DstInstallation::discover() else {
        eprintln!("SKIP: Steam Don't Starve Together installation not found");
        return;
    };
    let vfs = Arc::new(VirtualFs::open(install).expect("open read-only Steam VFS"));

    let mp_report = run_hybrid_mp_e2e(Arc::clone(&vfs), 20261226)
        .expect("2-client sync + Forest<->Caves<->Forest migration E2E");
    println!(
        "M45_MP_E2E={}",
        serde_json::to_string(&mp_report).expect("json mp report")
    );
    assert_eq!(mp_report.client_count, 2);
    assert!(mp_report.client1_saw_client2);
    assert!(mp_report.client2_saw_client1);
    assert!(mp_report.client1_saw_client2_in_frame_ents);
    assert!(mp_report.client2_saw_client1_in_frame_ents);
    assert!(mp_report.willow_stayed_in_forest);
    assert!(mp_report.caves_wilson_received_frames);
    assert!(mp_report.caves_wilson_moved_distance >= 1.0);
    assert!(mp_report.wilson_returned_visible_to_willow);
    assert!(!mp_report.forest_to_caves.src_ghost_present);
    assert!(mp_report.forest_to_caves.has_axe_after);
    assert_eq!(
        mp_report.forest_to_caves.inventory_before,
        mp_report.forest_to_caves.inventory_after
    );
    assert!(mp_report.caves_ticks_executed >= 10);
    assert!(!mp_report.caves_to_forest.src_ghost_present);
    assert!(mp_report.caves_to_forest.has_axe_after);
    assert_eq!(
        mp_report.caves_to_forest.inventory_before,
        mp_report.caves_to_forest.inventory_after
    );
    assert!(mp_report.caves_boot_ents > 500);

    let bench = run_spatial_benchmark(vfs, 20261226, 600)
        .expect("real Forest O(1) vs O(N) spatial benchmark");
    println!(
        "M45_SPATIAL_BENCH={}",
        serde_json::to_string(&bench).expect("json spatial report")
    );
    assert!(bench.live_entities > 5_000, "expected >5000 live entities");
    assert_eq!(bench.exact_guid_mismatches, 0);
    assert_eq!(bench.exact_parity_pct, 100.0);
    assert!(bench.speedup_x > 1.0, "expected O(1) grid faster than O(N) brute");
}
