//! OpenDST protocol and platform-neutral transport abstractions.

pub mod protocol;
pub mod transport;
pub mod session;
pub mod aoi;
pub mod queue;
pub mod impairment;

pub use protocol::{
    decode_packet, encode_packet, AoiDeltaSnapshot, ClientHello, ClientInput, NetError,
    PacketHeader, PacketKind, QuantizedEntityNetState, ServerWelcome, ENTITY_NET_SIZE,
    FLAG_ATTACK, FLAG_SMART_ACTION, FLAG_USE_SLOT, HEADER_SIZE, MAX_AOI_ENTITIES_PER_SNAPSHOT,
    MAX_UDP_PACKET, PROTO_MAGIC, PROTO_VERSION,
};
pub use transport::{
    ClientTransport, DeliveryMode, PeerId, ServerTransport, TransportError, TransportEvent,
    UdpClientTransport, UdpServerTransport,
};
pub use session::{
    ClientCommandPacket, ClientReconnect, ClientSessionState, CommandRejectReason,
    InputValidationStats, InputValidator, NetCommandKind, ServerReconnectAck, SessionToken,
    ValidatedClientCommand, ValidatedCommandQueue,
};
pub use aoi::{AoiConfig, AoiDeltaFrame, AoiMetrics, AoiSelfState, ClientAoiTracker, EntityNetSnapshot};
pub use queue::{BoundedOutboundQueue, OutboundKind, OutboundMessage, QueuePushError};
pub use impairment::{LinkImpairmentConfig, SimulatedClientTransport, SimulatedNetworkHub};

pub fn net_protocol_version() -> u16 {
    PROTO_VERSION as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn malformed_packet_fuzz_never_panics() {
        for size in 0..=MAX_UDP_PACKET + 16 {
            let bytes: Vec<u8> = (0..size)
                .map(|index| (index as u8).wrapping_mul(37).wrapping_add(size as u8))
                .collect();
            let _ = decode_packet(&bytes);
            let _ = ClientReconnect::decode(&bytes);
            let _ = ServerReconnectAck::decode(&bytes);
            let _ = ClientCommandPacket::decode(&bytes);
            let _ = AoiDeltaFrame::decode(&bytes);
        }
    }

    #[test]
    fn protocol_roundtrip_and_crc_tamper_rejected() {
        let snapshot = AoiDeltaSnapshot {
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
        let payload = snapshot.encode();
        let mut packet = encode_packet(PacketKind::AoiDeltaSnapshot, 12, 42, &payload).unwrap();
        let (header, body) = decode_packet(&packet).unwrap();
        assert_eq!(header.kind, PacketKind::AoiDeltaSnapshot);
        assert_eq!(header.seq, 12);
        assert_eq!(AoiDeltaSnapshot::decode(body).unwrap(), snapshot);

        let last = packet.len() - 1;
        packet[last] ^= 1;
        assert!(matches!(
            decode_packet(&packet),
            Err(NetError::CrcMismatch { .. })
        ));
    }

    #[test]
    fn reserved_packet_kind_3_is_rejected() {
        assert!(matches!(
            PacketKind::from_u8(3),
            Err(NetError::UnknownPacketKind(3))
        ));
    }

    #[test]
    fn ping_pong_packet_roundtrip() {
        let timestamp = 0x1234_5678_9abc_def0u64;
        let payload = timestamp.to_le_bytes();
        for kind in [PacketKind::Ping, PacketKind::Pong] {
            let packet = encode_packet(kind, 4, 11, &payload).unwrap();
            let (header, body) = decode_packet(&packet).unwrap();
            assert_eq!(header.kind, kind);
            assert_eq!(body, timestamp.to_le_bytes());
        }
    }

    #[test]
    fn udp_transport_loopback_send_recv() {
        let mut server = UdpServerTransport::bind("127.0.0.1:0").unwrap();
        let mut client = UdpClientTransport::connect(server.local_addr().unwrap()).unwrap();
        let connected = client.poll_events().unwrap();
        assert!(connected.contains(&TransportEvent::Connected(PeerId(0))));
        assert!(client.is_connected());

        let client_packet = encode_packet(PacketKind::ClientHello, 1, 0, b"Ada").unwrap();
        client
            .send(DeliveryMode::ReliableOrdered, &client_packet)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let (peer, received) = loop {
            let events = server.poll_events().unwrap();
            let message = events.iter().find_map(|event| match event {
                TransportEvent::Message { peer, payload } => Some((*peer, payload.clone())),
                _ => None,
            });
            if let Some((peer, payload)) = message {
                assert!(events.contains(&TransportEvent::Connected(peer)));
                break (peer, payload);
            }
            assert!(Instant::now() < deadline, "server did not receive UDP packet");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(server.peer_count(), 1);
        assert_eq!(decode_packet(&received).unwrap().0.kind, PacketKind::ClientHello);

        let server_packet = encode_packet(PacketKind::ServerWelcome, 2, 1, b"welcome").unwrap();
        server
            .send(peer, DeliveryMode::Unreliable, &server_packet)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let events = client.poll_events().unwrap();
            if let Some(payload) = events.iter().find_map(|event| match event {
                TransportEvent::Message {
                    peer: PeerId(0),
                    payload,
                } => Some(payload),
                _ => None,
            }) {
                assert_eq!(decode_packet(payload).unwrap().0.kind, PacketKind::ServerWelcome);
                break;
            }
            assert!(Instant::now() < deadline, "client did not receive UDP packet");
            std::thread::sleep(Duration::from_millis(1));
        }

        server.disconnect(peer).unwrap();
        assert_eq!(server.peer_count(), 0);
        assert_eq!(
            server.poll_events().unwrap(),
            vec![TransportEvent::Disconnected(peer)]
        );
        client.disconnect().unwrap();
        assert!(!client.is_connected());
        assert_eq!(
            client.poll_events().unwrap(),
            vec![TransportEvent::Disconnected(PeerId(0))]
        );
    }
}
