//! OpenDST protocol and platform-neutral transport abstractions.

pub mod protocol;
pub mod transport;
pub mod session;
pub mod aoi;
pub mod queue;
pub mod impairment;
pub mod lan_discovery;

pub use protocol::{
    decode_packet, encode_packet, AoiDeltaSnapshot, CaveStatusSnapshot, ClientHello, ClientInput,
    ClientShardJoin, NetError, PacketHeader, PacketKind, Phase2WorldSnapshot, PlayerHudSnapshot,
    QuantizedEntityNetState, RaidStatusSnapshot, SaveAck, ServerWelcome, ShardRedirect,
    ShardTransferAck, V10ParitySnapshot, CAVE_STATUS_SNAPSHOT_SIZE, CLIENT_SHARD_JOIN_SIZE,
    ENTITY_NET_SIZE, FLAG_ATTACK, FLAG_SMART_ACTION, FLAG_USE_SLOT, HEADER_SIZE,
    MAX_AOI_ENTITIES_PER_SNAPSHOT, MAX_UDP_PACKET, PHASE2_WORLD_SNAPSHOT_SIZE, PROTO_MAGIC,
    PROTO_VERSION, SHARD_REDIRECT_SIZE, SHARD_TRANSFER_ACK_SIZE, V10_PARITY_SNAPSHOT_SIZE,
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
pub use lan_discovery::{
    truncate_utf8_bytes, DiscoveredLanServer, LanAnnouncePacket, LanBeaconInfo,
    LanBeaconResponder, LanBrowserStats, LanDiscoveryError, LanDiscoveryPacket, LanProbePacket,
    LanResponderStats, LanServerBrowser, LAN_DEFAULT_MAX_REPLIES_PER_IP,
    LAN_DEFAULT_MAX_REPLIES_PER_WINDOW, LAN_DEFAULT_RATE_WINDOW, LAN_DEFAULT_TTL,
    LAN_DISCOVERY_DEFAULT_PORT, LAN_DISCOVERY_HEADER_SIZE, LAN_DISCOVERY_MAGIC,
    LAN_DISCOVERY_MAX_PACKET, LAN_DISCOVERY_VERSION, LAN_MAX_SCENARIO_NAME_BYTES,
    LAN_MAX_SERVER_NAME_BYTES,
};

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
            let _ = RaidStatusSnapshot::decode(&bytes);
            let _ = ShardRedirect::decode(&bytes);
            let _ = ClientShardJoin::decode(&bytes);
            let _ = ShardTransferAck::decode(&bytes);
            let _ = CaveStatusSnapshot::decode(&bytes);
            let _ = V10ParitySnapshot::decode(&bytes);
            let _ = Phase2WorldSnapshot::decode(&bytes);
        }
    }

    #[test]
    fn phase2_world_snapshot_and_commands_roundtrip_and_reject_invalid() {
        assert!(matches!(
            PacketKind::from_u8(3),
            Err(NetError::UnknownPacketKind(3))
        ));
        let snap = Phase2WorldSnapshot {
            server_tick: 12_345,
            full_character_id: 17,
            active_boss_kind: 0,
            active_boss_hp: 25_000.0,
            active_boss_max_hp: 27_500.0,
            active_boss_phase: 2,
            bosses_defeated_mask: 0x0155,
            beefalo_mounted: true,
            beefalo_domestication_permille: 750,
            cooked_dishes_count: 14,
            giant_crops_harvested: 3,
            nightmare_phase: 2,
            ancient_altar_repaired: true,
            on_boat: true,
            boat_hull_hp: 185.5,
            boat_leaks: 1,
            moon_phase: 2,
            enlightenment_pct: 90,
            fuelweaver_hp: 16_000.0,
            champion_phase: 3,
            champion_hp: 11_000.0,
            deployed_structures_count: 7,
        };
        let encoded = snap.encode();
        assert_eq!(encoded.len(), PHASE2_WORLD_SNAPSHOT_SIZE);
        let pkt = encode_packet(PacketKind::Phase2WorldSnapshot, 42, 12_345, &encoded).unwrap();
        let (hdr, body) = decode_packet(&pkt).unwrap();
        assert_eq!(hdr.kind, PacketKind::Phase2WorldSnapshot);
        assert_eq!(Phase2WorldSnapshot::decode(body).unwrap(), snap);

        let mut bad_char = snap.clone();
        bad_char.full_character_id = 18;
        assert!(Phase2WorldSnapshot::decode(&bad_char.encode()).is_err());

        let mut bad_boss = snap.clone();
        bad_boss.active_boss_kind = 6;
        assert!(Phase2WorldSnapshot::decode(&bad_boss.encode()).is_err());

        let mut bad_nan = snap.clone();
        bad_nan.boat_hull_hp = f32::NAN;
        assert!(Phase2WorldSnapshot::decode(&bad_nan.encode()).is_err());

        let mut bad_dom = snap.clone();
        bad_dom.beefalo_domestication_permille = 1001;
        assert!(Phase2WorldSnapshot::decode(&bad_dom.encode()).is_err());

        let mut bad_mask = snap.clone();
        bad_mask.bosses_defeated_mask = 0x0200;
        assert!(Phase2WorldSnapshot::decode(&bad_mask.encode()).is_err());

        let valid_cmds = [
            NetCommandKind::DeployStructureAt { recipe_id: 2, x: 3.5, z: -2.0 },
            NetCommandKind::SelectFullCharacter { character_id: 17 },
            NetCommandKind::UseExtendedPerk { action: 1, param: 0 },
            NetCommandKind::CookFullPot { ing0: 0, ing1: 1, ing2: 2, ing3: 3, portable: true },
            NetCommandKind::EcosystemAction { action: 3, target_id: 1, param: 0 },
            NetCommandKind::FarmingRuinsAction { action: 1, x_q: -2, z_q: 4, param: 3 },
            NetCommandKind::OceanBoatAction { action: 2, dir_x_q: 100, dir_z_q: -50, param: 0 },
            NetCommandKind::LunarEndgameAction { action: 5, param: 0 },
        ];
        let mut validator = InputValidator::new(32);
        for (idx, kind) in valid_cmds.into_iter().enumerate() {
            let pkt = ClientCommandPacket {
                client_seq: (idx + 1) as u32,
                client_tick: 10,
                kind: kind.clone(),
            };
            let decoded = ClientCommandPacket::decode(&pkt.encode()).unwrap();
            assert_eq!(decoded.kind, kind);
            assert!(validator.validate(decoded, 10).is_ok());
        }

        let invalid_cmds = [
            NetCommandKind::DeployStructureAt { recipe_id: 2, x: f32::NAN, z: 0.0 },
            NetCommandKind::DeployStructureAt { recipe_id: 0, x: 0.0, z: 0.0 },
            NetCommandKind::DeployStructureAt { recipe_id: 2, x: 999.0, z: 0.0 },
            NetCommandKind::SelectFullCharacter { character_id: 18 },
            NetCommandKind::UseExtendedPerk { action: 9, param: 0 },
            NetCommandKind::CookFullPot { ing0: 128, ing1: 0, ing2: 0, ing3: 0, portable: false },
            NetCommandKind::EcosystemAction { action: 8, target_id: 1, param: 0 },
            NetCommandKind::FarmingRuinsAction { action: 9, x_q: 0, z_q: 0, param: 0 },
            NetCommandKind::FarmingRuinsAction { action: 0, x_q: i16::MIN, z_q: 0, param: 0 },
            NetCommandKind::FarmingRuinsAction { action: 0, x_q: 0, z_q: i16::MIN, param: 0 },
            NetCommandKind::OceanBoatAction { action: 8, dir_x_q: 0, dir_z_q: 0, param: 0 },
            NetCommandKind::LunarEndgameAction { action: 8, param: 0 },
        ];
        for (idx, kind) in invalid_cmds.into_iter().enumerate() {
            let pkt = ClientCommandPacket {
                client_seq: (100 + idx) as u32,
                client_tick: 11,
                kind,
            };
            assert!(matches!(
                validator.validate(pkt, 11),
                Err(CommandRejectReason::InvalidBounds)
            ));
        }

        let mut bad_portable = ClientCommandPacket {
            client_seq: 1,
            client_tick: 1,
            kind: NetCommandKind::CookFullPot {
                ing0: 0,
                ing1: 0,
                ing2: 0,
                ing3: 0,
                portable: true,
            },
        }
        .encode();
        bad_portable[13] = 2;
        assert!(ClientCommandPacket::decode(&bad_portable).is_err());
    }

    #[test]
    fn v10_parity_snapshot_and_commands_roundtrip_and_reject_bad_bounds() {
        assert!(PacketKind::from_u8(3).is_err(), "PacketKind 3 must stay strictly rejected");
        let snap = V10ParitySnapshot {
            server_tick: 640,
            character_id: 5,
            max_health: 125.0,
            max_hunger: 150.0,
            max_sanity: 250.0,
            wolfgang_form: 1,
            abigail_active: true,
            abigail_hp: 600.0,
            wx78_gears_eaten: 3,
            lighter_fuel_s: 590.5,
            beard_days: 8,
            prototyped_mask_u64: (1u64 << 25) | (1u64 << 32) | 0xFF,
            highest_tech_tier: 3,
            has_researchlab2: true,
            has_researchlab4: true,
            audio_events_emitted: 17,
            last_audio_event_kind: 5,
            characters_verified_mask: 0x3F,
            anim_state_transitions: 42,
            revealed_chunks_count: 19,
            wickerbottom_book_uses: 2,
            panflute_used: true,
            tent_blocked_wickerbottom: true,
            last_prototype_sanity_bonus_x10: 150,
        };
        let encoded = snap.encode();
        assert_eq!(encoded.len(), V10_PARITY_SNAPSHOT_SIZE);
        let pkt = encode_packet(PacketKind::V10ParitySnapshot, 9, 640, &encoded).unwrap();
        let (hdr, body) = decode_packet(&pkt).unwrap();
        assert_eq!(hdr.kind, PacketKind::V10ParitySnapshot);
        assert_eq!(V10ParitySnapshot::decode(body).unwrap(), snap);

        let mut bad_char = snap.clone();
        bad_char.character_id = 6;
        assert!(V10ParitySnapshot::decode(&bad_char.encode()).is_err());

        let mut bad_nan = snap.clone();
        bad_nan.abigail_hp = f32::NAN;
        assert!(V10ParitySnapshot::decode(&bad_nan.encode()).is_err());

        let mut bad_chunks = snap.clone();
        bad_chunks.revealed_chunks_count = 257;
        assert!(V10ParitySnapshot::decode(&bad_chunks.encode()).is_err());

        let mut bad_bonus = snap.clone();
        bad_bonus.last_prototype_sanity_bonus_x10 = 1001;
        assert!(V10ParitySnapshot::decode(&bad_bonus.encode()).is_err());

        let sel = ClientCommandPacket {
            client_seq: 1,
            client_tick: 10,
            kind: NetCommandKind::SelectCharacter { character_id: 4 },
        };
        assert_eq!(ClientCommandPacket::decode(&sel.encode()).unwrap(), sel);
        let perk = ClientCommandPacket {
            client_seq: 2,
            client_tick: 10,
            kind: NetCommandKind::UseCharacterPerk { action: 2, param: 1 },
        };
        assert_eq!(ClientCommandPacket::decode(&perk.encode()).unwrap(), perk);
        let craft_v10 = ClientCommandPacket {
            client_seq: 3,
            client_tick: 10,
            kind: NetCommandKind::CraftRecipe { recipe_id: 36 },
        };
        assert_eq!(ClientCommandPacket::decode(&craft_v10.encode()).unwrap(), craft_v10);

        let mut validator = InputValidator::new(16);
        assert!(validator.validate(sel, 10).is_ok());
        assert!(validator.validate(perk, 10).is_ok());
        assert!(validator.validate(craft_v10, 10).is_ok());
        assert_eq!(
            validator.validate(
                ClientCommandPacket {
                    client_seq: 4,
                    client_tick: 10,
                    kind: NetCommandKind::SelectCharacter { character_id: 6 },
                },
                10
            ),
            Err(CommandRejectReason::InvalidBounds)
        );
        assert_eq!(
            validator.validate(
                ClientCommandPacket {
                    client_seq: 5,
                    client_tick: 10,
                    kind: NetCommandKind::UseCharacterPerk { action: 4, param: 0 },
                },
                10
            ),
            Err(CommandRejectReason::InvalidBounds)
        );
        assert_eq!(
            validator.validate(
                ClientCommandPacket {
                    client_seq: 6,
                    client_tick: 10,
                    kind: NetCommandKind::CraftRecipe { recipe_id: 37 },
                },
                10
            ),
            Err(CommandRejectReason::InvalidBounds)
        );
    }

    #[test]
    fn v09_shard_and_cave_packets_roundtrip_and_reject_bad_bounds() {
        assert!(PacketKind::from_u8(3).is_err(), "PacketKind 3 must stay strictly rejected");
        let redirect = ShardRedirect {
            target_ip: [127, 0, 0, 1],
            target_port: 41234,
            target_shard_id: 1,
            target_shard_kind: 1,
            target_portal_id: 101,
            player_id: 7,
            transfer_id: 42,
            migration_epoch: 1,
            one_time_ticket: 0xDEAD_BEEF_CAFE_BABE,
            item_conservation_hash: [0x11; 16],
        };
        let rp = redirect.encode();
        assert_eq!(rp.len(), SHARD_REDIRECT_SIZE);
        let pkt = encode_packet(PacketKind::ShardRedirect, 1, 10, &rp).unwrap();
        let (hdr, body) = decode_packet(&pkt).unwrap();
        assert_eq!(hdr.kind, PacketKind::ShardRedirect);
        assert_eq!(ShardRedirect::decode(body).unwrap(), redirect);
        let mut bad_redir = redirect;
        bad_redir.target_port = 0;
        assert!(ShardRedirect::decode(&bad_redir.encode()).is_err());

        let join = ClientShardJoin {
            player_id: 7,
            transfer_id: 42,
            migration_epoch: 1,
            one_time_ticket: 0xDEAD_BEEF_CAFE_BABE,
        };
        let jp = join.encode();
        assert_eq!(jp.len(), CLIENT_SHARD_JOIN_SIZE);
        let pkt = encode_packet(PacketKind::ClientShardJoin, 2, 11, &jp).unwrap();
        let (hdr, body) = decode_packet(&pkt).unwrap();
        assert_eq!(hdr.kind, PacketKind::ClientShardJoin);
        assert_eq!(ClientShardJoin::decode(body).unwrap(), join);

        let ack = ShardTransferAck {
            accepted: true,
            shard_id: 1,
            shard_kind: 1,
            player_slot: 0,
            player_id: 7,
            transfer_id: 42,
            migration_epoch: 1,
            item_conservation_hash: [0x11; 16],
            world_digest: [0x22; 16],
        };
        let ap = ack.encode();
        assert_eq!(ap.len(), SHARD_TRANSFER_ACK_SIZE);
        let pkt = encode_packet(PacketKind::ShardTransferAck, 3, 12, &ap).unwrap();
        let (hdr, body) = decode_packet(&pkt).unwrap();
        assert_eq!(hdr.kind, PacketKind::ShardTransferAck);
        assert_eq!(ShardTransferAck::decode(body).unwrap(), ack);

        let cave = CaveStatusSnapshot {
            server_tick: 120,
            shard_id: 1,
            shard_kind: 1,
            migration_epoch: 1,
            migrations_completed: 1,
            active_portal_id: 101,
            sinkhole_beam_active: true,
            in_cave_light: true,
            lantern_equipped: true,
            lantern_lit: true,
            lantern_fuel_s: 420.5,
            miner_hat_equipped: false,
            miner_hat_lit: false,
            miner_hat_fuel_s: 0.0,
            wormlight_remaining_s: 0.0,
            quake_phase: 2,
            quake_count: 1,
            quake_drops_spawned: 4,
            lightbulbs_picked: 2,
            bats_alive: 1,
            bats_killed: 1,
            sanity_rate_x1000: -83,
            item_count_total: 14,
            duplicate_item_uids: 0,
            max_simultaneous_shards: 1,
            rollback_errors: 0,
            item_conservation_hash: [0x33; 16],
            peer_world_digest: [0x44; 16],
            peer_save_ack_ok: true,
            peer_connected: true,
        };
        let cp = cave.encode();
        assert_eq!(cp.len(), CAVE_STATUS_SNAPSHOT_SIZE);
        let pkt = encode_packet(PacketKind::CaveStatusSnapshot, 4, 120, &cp).unwrap();
        let (hdr, body) = decode_packet(&pkt).unwrap();
        assert_eq!(hdr.kind, PacketKind::CaveStatusSnapshot);
        assert_eq!(CaveStatusSnapshot::decode(body).unwrap(), cave);

        let mut bad_cave = cave.clone();
        bad_cave.lantern_fuel_s = f32::NAN;
        assert!(CaveStatusSnapshot::decode(&bad_cave.encode()).is_err());

        let use_portal = ClientCommandPacket {
            client_seq: 10,
            client_tick: 120,
            kind: NetCommandKind::UsePortal { portal_id: 101 },
        };
        assert_eq!(ClientCommandPacket::decode(&use_portal.encode()).unwrap(), use_portal);
        let light_cmd = ClientCommandPacket {
            client_seq: 11,
            client_tick: 120,
            kind: NetCommandKind::CaveLightAction { action: 1, slot: 255 },
        };
        assert_eq!(ClientCommandPacket::decode(&light_cmd.encode()).unwrap(), light_cmd);
        let mut validator = InputValidator::new(8);
        assert!(validator.validate(use_portal, 120).is_ok());
        assert!(validator.validate(light_cmd, 120).is_ok());
        assert_eq!(
            validator.validate(
                ClientCommandPacket {
                    client_seq: 12,
                    client_tick: 120,
                    kind: NetCommandKind::CaveLightAction { action: 3, slot: 0 },
                },
                120
            ),
            Err(CommandRejectReason::InvalidBounds)
        );
    }

    #[test]
    fn raid_status_snapshot_roundtrips_and_rejects_bad_bounds() {
        assert!(PacketKind::from_u8(3).is_err(), "PacketKind 3 must remain strictly rejected");
        let snapshot = RaidStatusSnapshot {
            server_tick: 420,
            player_slot: 1,
            connected_players: 2,
            life_state: 0,
            health_penalty_pct: 13,
            freeze_timer_ds: 15,
            sleep_timer_ds: 0,
            reviving_progress_u8: 128,
            revival_count: 1,
            last_revive_method: 1,
            hound_wave_state: 3,
            hound_wave_index: 1,
            hounds_alive: 2,
            hounds_killed: 3,
            waves_cleared: 1,
            boss_kind: 1,
            boss_entity_id: 20_001,
            boss_hp: 1950.5,
            boss_max_hp: 4000.0,
            boss_phase: 1,
            boss_state: 2,
            boss_killed: false,
            deerclops_eyeball_looted: false,
            bearger_verified: true,
            own_boss_damage_dealt: 1250.0,
            chest_container_id: 1,
            chest_version: 7,
            chest_slots: [
                (15, 1),
                (16, 1),
                (24, 4),
                (51, 1),
                (18, 4),
                (0, 0),
                (0, 0),
                (0, 0),
                (0, 0),
            ],
            chest_conflicts_arbitrated: 2,
            chest_items_duplicated: 0,
            chest_conservation_ok: true,
            last_cas_op_id: 77,
            last_cas_accepted: false,
            last_cas_conflict_reason: 0,
        };
        let payload = snapshot.encode();
        assert_eq!(payload.len(), 96);
        let packet = encode_packet(
            PacketKind::RaidStatusSnapshot,
            9,
            snapshot.server_tick,
            &payload,
        )
        .unwrap();
        let (header, body) = decode_packet(&packet).unwrap();
        assert_eq!(header.kind, PacketKind::RaidStatusSnapshot);
        assert_eq!(RaidStatusSnapshot::decode(body).unwrap(), snapshot);

        let mut bad_nan = snapshot.clone();
        bad_nan.boss_hp = f32::NAN;
        assert!(RaidStatusSnapshot::decode(&bad_nan.encode()).is_err());

        let mut bad_slot = snapshot.clone();
        bad_slot.player_slot = 4;
        assert!(RaidStatusSnapshot::decode(&bad_slot.encode()).is_err());

        let mut bad_penalty = snapshot.clone();
        bad_penalty.health_penalty_pct = 76;
        assert!(RaidStatusSnapshot::decode(&bad_penalty.encode()).is_err());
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
    fn player_hud_snapshot_roundtrips_in_crc_checked_packet() {
        let snapshot = PlayerHudSnapshot {
            server_tick: 0x1234_5678,
            player_entity_id: 0x8765_4321,
            player_x_q16: -321,
            player_z_q16: 654,
            health: 91.5,
            max_health: 150.0,
            hunger: 44.25,
            max_hunger: 150.0,
            sanity: 82.75,
            max_sanity: 200.0,
            day_count: 17,
            phase: 2,
            phase_progress_u16: 0xABCD,
            charlie_warning: true,
            in_light: false,
            alive: true,
            hands_item: 23,
            hands_uses: 0x1234,
            body_item: 16,
            body_uses: 0x2345,
            tech_tier: 1,
            charlie_hits: 0x3456,
            craftable_mask: 0xA5A5,
            prototyped_mask: 0x5AA5,
            prompt_kind: 7,
            prompt_target_id: 0x1020_3040,
            slots: std::array::from_fn(|index| (index as u8 + 1, index as u16 * 101)),
            cookpot_slots: [18, 19, 20, 21],
            cookpot_progress_u8: 83,
            cookpot_result: 26,
            kills: 12,
            world_digest: [0xA5; 16],
            season: 1,
            season_day: 7,
            ambient_temp_c_x10: -85,
            player_temp_c_x10: 215,
            wetness_u8: 42,
            rain_rate_u8: 180,
            current_tile_id: 2,
            head_item: 33,
            head_uses: 4200,
            backpack_item_count: 3,
            chest_item_count: 5,
            farm_stage: 2,
            farm_growth_u8: 67,
            biomes_visited_mask: 0x001F,
        };
        let payload = snapshot.encode();
        assert_eq!(payload.len(), 153);
        let packet =
            encode_packet(PacketKind::PlayerHudSnapshot, 31, snapshot.server_tick, &payload)
                .unwrap();
        let (header, body) = decode_packet(&packet).unwrap();
        assert_eq!(header.kind, PacketKind::PlayerHudSnapshot);
        assert_eq!(header.seq, 31);
        assert_eq!(header.tick, snapshot.server_tick);
        assert_eq!(PlayerHudSnapshot::decode(body).unwrap(), snapshot);
    }

    #[test]
    fn player_hud_snapshot_rejects_bad_length_and_non_finite_stats() {
        let snapshot = PlayerHudSnapshot {
            server_tick: 1,
            player_entity_id: 2,
            player_x_q16: 3,
            player_z_q16: 4,
            health: 5.0,
            max_health: 6.0,
            hunger: 7.0,
            max_hunger: 8.0,
            sanity: 9.0,
            max_sanity: 10.0,
            day_count: 1,
            phase: 0,
            phase_progress_u16: 0,
            charlie_warning: false,
            in_light: true,
            alive: true,
            hands_item: 0,
            hands_uses: 0,
            body_item: 0,
            body_uses: 0,
            tech_tier: 0,
            charlie_hits: 0,
            craftable_mask: 0,
            prototyped_mask: 0,
            prompt_kind: 0,
            prompt_target_id: 0,
            slots: [(0, 0); 15],
            cookpot_slots: [0; 4],
            cookpot_progress_u8: 0,
            cookpot_result: 0,
            kills: 0,
            world_digest: [0; 16],
            season: 0,
            season_day: 1,
            ambient_temp_c_x10: 200,
            player_temp_c_x10: 350,
            wetness_u8: 0,
            rain_rate_u8: 0,
            current_tile_id: 6,
            head_item: 0,
            head_uses: 0,
            backpack_item_count: 0,
            chest_item_count: 0,
            farm_stage: 0,
            farm_growth_u8: 0,
            biomes_visited_mask: 1,
        };
        let mut payload = snapshot.encode();
        assert!(PlayerHudSnapshot::decode(&payload[..payload.len() - 1]).is_err());
        payload.push(0);
        assert!(PlayerHudSnapshot::decode(&payload).is_err());
        payload.truncate(153);
        let mut bad_season = payload.clone();
        bad_season[133] = 4;
        assert!(PlayerHudSnapshot::decode(&bad_season).is_err());
        let mut bad_season_day = payload.clone();
        bad_season_day[134] = 0;
        bad_season_day[135] = 0;
        assert!(PlayerHudSnapshot::decode(&bad_season_day).is_err());
        let mut bad_wetness = payload.clone();
        bad_wetness[140] = 101;
        assert!(PlayerHudSnapshot::decode(&bad_wetness).is_err());
        let mut bad_farm = payload.clone();
        bad_farm[149] = 5;
        assert!(PlayerHudSnapshot::decode(&bad_farm).is_err());
        payload[12..16].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(PlayerHudSnapshot::decode(&payload).is_err());
    }

    #[test]
    fn save_ack_roundtrips_in_crc_checked_packet() {
        let ack = SaveAck {
            server_tick: 0x1020_3040,
            saved_ok: true,
            world_digest: [0x5A; 16],
        };
        let payload = ack.encode();
        assert_eq!(payload.len(), 21);
        let packet = encode_packet(PacketKind::SaveAck, 9, ack.server_tick, &payload).unwrap();
        let (header, body) = decode_packet(&packet).unwrap();
        assert_eq!(header.kind, PacketKind::SaveAck);
        assert_eq!(header.seq, 9);
        assert_eq!(header.tick, ack.server_tick);
        assert_eq!(SaveAck::decode(body).unwrap(), ack);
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
