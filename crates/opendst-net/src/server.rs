//! OpenDST v0.2 纯 Rust 权威 UDP 多人服务器（AOI 空间裁剪 + 零分片增量快照）。

use crate::client::PredictedNetClient;
use crate::protocol::{
    decode_packet, encode_packet, AoiDeltaSnapshot, ClientHello, ClientInput, NetError, PacketKind,
    QuantizedEntityNetState, ServerWelcome, FLAG_ATTACK, FLAG_SMART_ACTION, MAX_AOI_ENTITIES_PER_SNAPSHOT,
    MAX_UDP_PACKET,
};
use opendst_sim::ecs::{EcsWorld, TAG_INLIMBO};
use opendst_sim::gameplay::{cmd_force_attack, cmd_move_intent, cmd_smart_action, PlayerController};
use opendst_sim::tuning::OfficialTuning;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

struct ClientSession {
    client_id: u32,
    player: PlayerController,
    last_input_tick: u32,
    pending_input: Option<ClientInput>,
    seq: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetBenchReport {
    pub players_target: usize,
    pub players_connected: usize,
    pub world_entities: usize,
    pub ticks_executed: usize,
    pub avg_tick_ms: f64,
    pub p99_tick_ms: f64,
    pub equivalent_tps: f64,
    pub total_packets_sent: u64,
    pub total_bytes_sent: u64,
    pub per_client_kbps: f64,
    pub max_datagram_bytes: usize,
    pub crc_errors: u64,
    pub snapshots_received_total: u64,
    pub players_synced: usize,
}

pub struct AuthoritativeNetServer {
    socket: UdpSocket,
    pub world: EcsWorld,
    clients: FxHashMap<SocketAddr, ClientSession>,
    next_client_id: u32,
    pub max_players: usize,
    pub aoi_radius: f32,
    pub crc_errors: u64,
    aoi_query_buf: Vec<u32>,
    payload_buf: Vec<u8>,
}

impl AuthoritativeNetServer {
    pub fn bind(addr: &str, world: EcsWorld) -> Result<Self, NetError> {
        let socket = UdpSocket::bind(addr)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            world,
            clients: FxHashMap::default(),
            next_client_id: 1,
            max_players: 256,
            aoi_radius: 64.0,
            crc_errors: 0,
            aoi_query_buf: Vec::with_capacity(256),
            payload_buf: Vec::with_capacity(MAX_UDP_PACKET),
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, NetError> {
        Ok(self.socket.local_addr()?)
    }

    pub fn connected_count(&self) -> usize {
        self.clients.len()
    }

    pub fn drain_packets(&mut self) {
        let mut buf = [0u8; MAX_UDP_PACKET];
        loop {
            match self.socket.recv_from(&mut buf) {
                Ok((n, addr)) => match decode_packet(&buf[..n]) {
                    Ok((hdr, payload)) => match hdr.kind {
                        PacketKind::ClientHello => {
                            if self.clients.len() >= self.max_players && !self.clients.contains_key(&addr) {
                                continue;
                            }
                            let name = ClientHello::decode(payload)
                                .map(|h| h.name)
                                .unwrap_or_else(|_| "Wilson".into());
                            let session = self.clients.entry(addr).or_insert_with(|| {
                                let cid = self.next_client_id;
                                self.next_client_id += 1;
                                let angle = (cid as f32) * 0.6180339 * std::f32::consts::TAU;
                                let radius = 8.0 + (cid % 12) as f32 * 2.5;
                                let x = angle.cos() * radius;
                                let z = angle.sin() * radius;
                                let eid = self.world.spawn_prefab("wilson", x, z);
                                ClientSession {
                                    client_id: cid,
                                    player: PlayerController::new(eid, name),
                                    last_input_tick: 0,
                                    pending_input: None,
                                    seq: 1,
                                }
                            });
                            let player_slot = self.world.slot_of(session.player.entity_id).unwrap_or(0) as u32;
                            let welcome = ServerWelcome {
                                client_id: session.client_id,
                                player_slot,
                                world_seed: self.world.seed,
                                world_w: 425,
                                world_h: 425,
                            }
                            .encode();
                            let seq = session.seq;
                            session.seq = session.seq.wrapping_add(1);
                            if let Ok(pkt) = encode_packet(
                                PacketKind::ServerWelcome,
                                seq,
                                self.world.tick as u32,
                                &welcome,
                            ) {
                                let _ = self.socket.send_to(&pkt, addr);
                            }
                        }
                        PacketKind::ClientInput => {
                            if let (Some(sess), Ok(input)) = (self.clients.get_mut(&addr), ClientInput::decode(payload)) {
                                if input.client_tick >= sess.last_input_tick {
                                    sess.last_input_tick = input.client_tick;
                                    sess.pending_input = Some(input);
                                }
                            }
                        }
                        PacketKind::Disconnect => {
                            if let Some(sess) = self.clients.remove(&addr) {
                                self.world.despawn_id(sess.player.entity_id);
                            }
                        }
                        _ => {}
                    },
                    Err(NetError::CrcMismatch { .. }) => {
                        self.crc_errors += 1;
                    }
                    Err(_) => {}
                },
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
    }

    pub fn step_and_broadcast(&mut self, dt: f32) -> (f64, u64, u64, usize) {
        let t0 = Instant::now();
        self.drain_packets();

        // 1) 应用各客户端输入到对应权威玩家实体
        for sess in self.clients.values_mut() {
            if let Some(input) = sess.pending_input.take() {
                let dx = input.move_x_i8 as f32 / 127.0;
                let dz = input.move_z_i8 as f32 / 127.0;
                cmd_move_intent(&mut self.world, &sess.player, dx, dz, false);
                if input.action_flags & FLAG_SMART_ACTION != 0 {
                    let _ = cmd_smart_action(&mut self.world, &mut sess.player);
                }
                if input.action_flags & FLAG_ATTACK != 0 {
                    let _ = cmd_force_attack(&mut self.world, &mut sess.player);
                }
            }
        }

        // 2) 多核并行推进完整 ECS 世界
        let _ = self.world.step_parallel(dt);

        // 3) Per-client AOI 裁剪并发送 MTU 安全量化增量快照
        let mut packets_sent = 0u64;
        let mut bytes_sent = 0u64;
        let mut max_dgram = 0usize;
        let server_tick = self.world.tick as u32;
        let aoi_r = self.aoi_radius;

        let mut entities_tmp: Vec<QuantizedEntityNetState> = Vec::with_capacity(MAX_AOI_ENTITIES_PER_SNAPSHOT);
        for (&addr, sess) in self.clients.iter_mut() {
            let Some(pslot) = self.world.slot_of(sess.player.entity_id) else {
                continue;
            };
            let px = self.world.pos_x[pslot];
            let pz = self.world.pos_z[pslot];
            let (self_xq, self_zq) = QuantizedEntityNetState::from_world_pos(px, pz);
            let hp_pct = ((self.world.hp[pslot] / self.world.max_hp[pslot].max(1.0)) * 100.0).clamp(0.0, 100.0) as u8;
            let hunger_pct = ((self.world.hunger[pslot] / self.world.max_hunger[pslot].max(1.0)) * 100.0).clamp(0.0, 100.0) as u8;
            let sanity_pct = ((self.world.sanity[pslot] / self.world.max_sanity[pslot].max(1.0)) * 100.0).clamp(0.0, 100.0) as u8;
            let temp_c_i8 = self.world.temp[pslot].round().clamp(-120.0, 120.0) as i8;

            self.world.grid.query_radius(px, pz, aoi_r, 0, TAG_INLIMBO, &mut self.aoi_query_buf);
            entities_tmp.clear();
            for &slot_u32 in &self.aoi_query_buf {
                let s = slot_u32 as usize;
                if s == pslot || s >= self.world.ids.len() || self.world.alive[s] == 0 {
                    continue;
                }
                let (xq, zq) = QuantizedEntityNetState::from_world_pos(self.world.pos_x[s], self.world.pos_z[s]);
                let ehp = if self.world.max_hp[s] > 0.0 {
                    ((self.world.hp[s] / self.world.max_hp[s]) * 100.0).clamp(0.0, 100.0) as u8
                } else {
                    100
                };
                entities_tmp.push(QuantizedEntityNetState {
                    entity_id: self.world.ids[s],
                    x_q16: xq,
                    z_q16: zq,
                    prefab_id: self.world.prefab_id[s],
                    sg_and_facing: QuantizedEntityNetState::pack_sg_facing(
                        self.world.sg_state[s] as u8,
                        self.world.facing_rad[s],
                    ),
                    hp_pct: ehp,
                });
                if entities_tmp.len() >= MAX_AOI_ENTITIES_PER_SNAPSHOT {
                    break;
                }
            }

            let snap = AoiDeltaSnapshot {
                server_tick,
                last_acked_input_tick: sess.last_input_tick,
                self_x_q16: self_xq,
                self_z_q16: self_zq,
                hp_pct,
                hunger_pct,
                sanity_pct,
                temp_c_i8,
                entities: std::mem::take(&mut entities_tmp),
            };
            snap.encode_into(&mut self.payload_buf);
            entities_tmp = snap.entities;
            let seq = sess.seq;
            sess.seq = sess.seq.wrapping_add(1);
            if let Ok(pkt) = encode_packet(PacketKind::AoiDeltaSnapshot, seq, server_tick, &self.payload_buf) {
                max_dgram = max_dgram.max(pkt.len());
                if self.socket.send_to(&pkt, addr).is_ok() {
                    packets_sent += 1;
                    bytes_sent += pkt.len() as u64;
                }
            }
        }

        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        (elapsed_ms, packets_sent, bytes_sent, max_dgram)
    }
}

pub fn run_100_players_50k_entities_udp_bench(ticks: usize) -> Result<NetBenchReport, NetError> {
    let target_players = 100usize;
    let total_entities = 50_000usize;
    let mut world = EcsWorld::with_capacity(OfficialTuning::default_cleanroom(), total_entities + 128);
    world.world_half_bound = 850.0;
    let mut seed = 0x243f_6a88_85a3_08d3u64;
    let mut rng = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 32) as u32 as f32 / u32::MAX as f32
    };
    let prefabs = ["evergreen", "grass", "sapling", "berries", "rock1", "spider", "pigman", "beefalo"];
    for i in 0..total_entities {
        let x = (rng() - 0.5) * 1650.0;
        let z = (rng() - 0.5) * 1650.0;
        let p = if i % 10 == 0 { "spider" } else { prefabs[i % prefabs.len()] };
        world.spawn_prefab(p, x, z);
    }

    let mut server = AuthoritativeNetServer::bind("127.0.0.1:0", world)?;
    let addr = server.local_addr()?;
    let mut clients: Vec<PredictedNetClient> = Vec::with_capacity(target_players);
    for i in 0..target_players {
        clients.push(PredictedNetClient::connect(addr, format!("P{i}"))?);
    }

    // 握手直到 100/100 连接
    let hs_start = Instant::now();
    while server.connected_count() < target_players && hs_start.elapsed() < Duration::from_secs(5) {
        server.drain_packets();
        for c in &mut clients {
            let _ = c.poll_welcome();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    for c in &mut clients {
        let _ = c.poll_welcome();
    }

    // 预热 3 帧
    for _ in 0..3 {
        let _ = server.step_and_broadcast(1.0 / 30.0);
        for c in &mut clients {
            let _ = c.poll_snapshots();
        }
    }

    let mut durations = Vec::with_capacity(ticks);
    let mut total_packets = 0u64;
    let mut total_bytes = 0u64;
    let mut max_dgram = 0usize;

    for t in 0..ticks {
        for (i, c) in clients.iter_mut().enumerate() {
            let angle = (t as f32) * 0.08 + (i as f32) * 0.31;
            let mx = (angle.cos() * 100.0) as i8;
            let mz = (angle.sin() * 100.0) as i8;
            let flags = if (t + i) % 15 == 0 { FLAG_ATTACK } else { 0 };
            let _ = c.send_input(mx, mz, flags, 0);
        }
        let (ms, pkts, bytes, md) = server.step_and_broadcast(1.0 / 30.0);
        durations.push(ms);
        total_packets += pkts;
        total_bytes += bytes;
        max_dgram = max_dgram.max(md);
        for c in &mut clients {
            let _ = c.poll_snapshots();
        }
    }

    // 最后再吸一轮残留快照
    std::thread::sleep(Duration::from_millis(10));
    for c in &mut clients {
        let _ = c.poll_snapshots();
    }

    durations.sort_by(f64::total_cmp);
    let avg_ms = if ticks == 0 {
        0.0
    } else {
        durations.iter().sum::<f64>() / ticks as f64
    };
    let p99_ms = if ticks == 0 {
        0.0
    } else {
        durations[((ticks as f64 * 0.99).ceil() as usize).saturating_sub(1).min(ticks - 1)]
    };
    let sim_seconds = (ticks as f64) / 30.0;
    let per_client_kbps = if sim_seconds > 0.0 && target_players > 0 {
        (total_bytes as f64 / 1024.0) / (target_players as f64) / sim_seconds
    } else {
        0.0
    };
    let crc_errors = server.crc_errors + clients.iter().map(PredictedNetClient::crc_errors).sum::<u64>();
    let snapshots_received_total = clients.iter().map(PredictedNetClient::snapshots_received).sum();
    let players_synced = clients.iter().filter(|c| c.snapshots_received() > 0).count();

    Ok(NetBenchReport {
        players_target: target_players,
        players_connected: server.connected_count(),
        world_entities: total_entities,
        ticks_executed: ticks,
        avg_tick_ms: avg_ms,
        p99_tick_ms: p99_ms,
        equivalent_tps: if avg_ms > 0.0 { 1000.0 / avg_ms } else { 0.0 },
        total_packets_sent: total_packets,
        total_bytes_sent: total_bytes,
        per_client_kbps,
        max_datagram_bytes: max_dgram,
        crc_errors,
        snapshots_received_total,
        players_synced,
    })
}
