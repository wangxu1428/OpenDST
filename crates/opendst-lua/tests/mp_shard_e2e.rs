// License: LicenseRef-Freeware-Non-Commercial
//! Stage M4.5 Phase A end-to-end tests:
//! 1. Synthetic unit test for lossless `TypedLuaValue` framing, `MAX_FRAME_BYTES`,
//!    and `run_spatial_benchmark_on_store` 100% GUID parity (runs without Steam).
//! 2. Real Steam `scripts.zip` E2E test: 2-client loopback TCP sync (Wilson &
//!    Willow), seamless Forest (Master 1) <-> Caves (Secondary 2) <-> Forest live
//!    player migration via `GetSaveRecord()`/`SpawnSaveRecord()`, and real O(1)
//!    `FlatSpatialGrid` vs O(N) brute-force spatial benchmark.

use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;

use opendst_lua::mp_shard::{
    read_wire_frame, run_hybrid_mp_e2e, run_spatial_benchmark, run_spatial_benchmark_on_store,
    write_wire_frame, ClientWireMessage, TypedLuaValue,
};
use opendst_lua::EntityStore;
use opendst_vfs::{DstInstallation, VirtualFs};
use opendst_world::components::NativeComponentKind;

#[test]
fn mp_wire_frame_round_trip_and_spatial_bench_synthetic_parity() {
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
    let (mut server_stream, _) = listener.accept().expect("accept");
    let got: ClientWireMessage = read_wire_frame(&mut server_stream).expect("read frame");
    client.join().expect("client thread");
    assert_eq!(got, msg);

    // Ensure TypedLuaValue distinguishes Int vs Str keys cleanly in JSON.
    let val = TypedLuaValue::Table(vec![
        (TypedLuaValue::Int(1), TypedLuaValue::Str("axe".to_string())),
        (TypedLuaValue::Str("1".to_string()), TypedLuaValue::Bool(true)),
    ]);
    let json = serde_json::to_string(&val).expect("serialize");
    let back: TypedLuaValue = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, val);

    // Synthetic EntityStore spatial parity benchmark (no Steam required).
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
    assert!(mp_report.wilson_returned_visible_to_willow);
    assert!(!mp_report.forest_to_caves.src_ghost_present);
    assert!(mp_report.forest_to_caves.has_axe_after);
    assert!(mp_report.caves_ticks_executed >= 10);
    assert!(!mp_report.caves_to_forest.src_ghost_present);
    assert!(mp_report.caves_to_forest.has_axe_after);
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
