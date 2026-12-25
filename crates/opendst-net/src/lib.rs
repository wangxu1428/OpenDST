//! OpenDST v0.2 纯 Rust 权威 UDP 多人同步与 AOI 增量快照网络层。

pub mod client;
pub mod protocol;
pub mod server;

pub use client::PredictedNetClient;
pub use protocol::{
    decode_packet, encode_packet, AoiDeltaSnapshot, ClientHello, ClientInput, NetError,
    PacketHeader, PacketKind, QuantizedEntityNetState, ServerWelcome, FLAG_ATTACK,
    FLAG_SMART_ACTION, FLAG_USE_SLOT, HEADER_SIZE, MAX_AOI_ENTITIES_PER_SNAPSHOT, MAX_UDP_PACKET,
    PROTO_MAGIC, PROTO_VERSION,
};
pub use server::{run_100_players_50k_entities_udp_bench, AuthoritativeNetServer, NetBenchReport};

pub fn net_protocol_version() -> u16 {
    PROTO_VERSION as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_sim::ecs::EcsWorld;
    use opendst_sim::tuning::OfficialTuning;
    use std::path::Path;
    use std::time::{Duration, Instant};

    #[test]
    fn protocol_roundtrip_and_crc_tamper_rejected() {
        let snap = AoiDeltaSnapshot {
            server_tick: 42,
            last_acked_input_tick: 40,
            self_x_q16: 160,
            self_z_q16: -80,
            hp_pct: 95,
            hunger_pct: 82,
            sanity_pct: 77,
            temp_c_i8: 22,
            entities: vec![QuantizedEntityNetState {
                entity_id: 99,
                x_q16: 176,
                z_q16: -64,
                prefab_id: 7,
                sg_and_facing: QuantizedEntityNetState::pack_sg_facing(2, 1.5),
                hp_pct: 100,
            }],
        };
        let payload = snap.encode();
        let mut pkt = encode_packet(PacketKind::AoiDeltaSnapshot, 12, 42, &payload).unwrap();
        let (hdr, body) = decode_packet(&pkt).unwrap();
        assert_eq!(hdr.kind, PacketKind::AoiDeltaSnapshot);
        assert_eq!(hdr.seq, 12);
        assert_eq!(AoiDeltaSnapshot::decode(body).unwrap(), snap);

        // 篡改 1 bit 必须触发 CRC 拒绝
        let last = pkt.len() - 1;
        pkt[last] ^= 0x01;
        assert!(matches!(decode_packet(&pkt), Err(NetError::CrcMismatch { .. })));
    }

    #[test]
    fn client_prediction_and_reconciliation_over_udp() {
        let mut world = EcsWorld::new(OfficialTuning::default_cleanroom());
        world.spawn_prefab("evergreen", 12.0, 0.0);
        let mut server = AuthoritativeNetServer::bind("127.0.0.1:0", world).unwrap();
        let addr = server.local_addr().unwrap();
        let mut client = PredictedNetClient::connect(addr, "Wilson").unwrap();

        let t0 = Instant::now();
        while !client.is_connected() && t0.elapsed() < Duration::from_secs(2) {
            server.drain_packets();
            let _ = client.poll_welcome();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(client.is_connected());

        // 先收 1 帧拿到服务端权威出生坐标，再验证向右移动后的预测与对账位移为正
        let _ = server.step_and_broadcast(1.0 / 30.0);
        let _ = client.poll_snapshots();
        let (start_x, _) = client.predicted_pos();

        for _ in 0..10 {
            client.send_input(127, 0, 0, 0).unwrap();
            let _ = server.step_and_broadcast(1.0 / 30.0);
            let _ = client.poll_snapshots();
        }
        assert!(client.snapshots_received() >= 5);
        assert_eq!(client.crc_errors(), 0);
        let (px, _) = client.predicted_pos();
        assert!(
            px > start_x + 0.5,
            "expected positive delta x after moving right (start={start_x}, now={px})"
        );
    }

    #[test]
    fn bench_100_players_50k_entities_udp() {
        let report = run_100_players_50k_entities_udp_bench(60).unwrap();
        let json = serde_json::to_string_pretty(&report).unwrap();
        println!("NET_BENCH_JSON: {}", serde_json::to_string(&report).unwrap());
        // 同步写入仓库 docs/net_100p_50k_report.json 供 8 门禁校验
        let report_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/net_100p_50k_report.json");
        let _ = std::fs::write(&report_path, json);
        assert_eq!(report.players_connected, 100);
        assert_eq!(report.players_synced, 100);
        assert_eq!(report.crc_errors, 0);
        assert!(report.max_datagram_bytes <= MAX_UDP_PACKET);
        assert!(
            report.equivalent_tps >= 60.0,
            "expected >= 60 TPS for 100p + 50k ents, got {:.2} TPS ({:.3} ms/tick)",
            report.equivalent_tps,
            report.avg_tick_ms
        );
    }
}
