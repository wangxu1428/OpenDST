//! OpenDST v0.2 预测与对账客户端（PredictedNetClient）。

use crate::protocol::{
    decode_packet, encode_packet, AoiDeltaSnapshot, ClientHello, ClientInput, NetError,
    PacketKind, QuantizedEntityNetState, ServerWelcome, MAX_UDP_PACKET,
};
use rustc_hash::FxHashMap;
use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};

pub const PLAYER_MOVE_SPEED_WU: f32 = 6.0;
pub const FIXED_DT: f32 = 1.0 / 30.0;

pub struct PredictedNetClient {
    socket: UdpSocket,
    server_addr: SocketAddr,
    name: String,
    client_id: Option<u32>,
    player_slot: Option<u32>,
    seq: u16,
    local_tick: u32,
    predicted_x: f32,
    predicted_z: f32,
    input_history: VecDeque<(u32, i8, i8)>,
    remote_entities: FxHashMap<u32, QuantizedEntityNetState>,
    crc_errors: u64,
    snapshots_received: u64,
    last_server_tick: u32,
    vitals: (u8, u8, u8, i8),
}

impl PredictedNetClient {
    pub fn connect(server_addr: SocketAddr, name: impl Into<String>) -> Result<Self, NetError> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        socket.set_nonblocking(true)?;
        let name = name.into();
        let hello = ClientHello { name: name.clone() }.encode();
        let pkt = encode_packet(PacketKind::ClientHello, 1, 0, &hello)?;
        socket.send_to(&pkt, server_addr)?;
        Ok(Self {
            socket,
            server_addr,
            name,
            client_id: None,
            player_slot: None,
            seq: 2,
            local_tick: 0,
            predicted_x: 0.0,
            predicted_z: 0.0,
            input_history: VecDeque::with_capacity(64),
            remote_entities: FxHashMap::default(),
            crc_errors: 0,
            snapshots_received: 0,
            last_server_tick: 0,
            vitals: (100, 100, 100, 20),
        })
    }

    pub fn resend_hello(&mut self) -> Result<(), NetError> {
        let hello = ClientHello { name: self.name.clone() }.encode();
        let seq = self.next_seq();
        let pkt = encode_packet(PacketKind::ClientHello, seq, 0, &hello)?;
        self.socket.send_to(&pkt, self.server_addr)?;
        Ok(())
    }

    fn next_seq(&mut self) -> u16 {
        let s = self.seq;
        self.seq = self.seq.wrapping_add(1);
        s
    }

    pub fn is_connected(&self) -> bool {
        self.client_id.is_some()
    }

    pub fn poll_welcome(&mut self) -> Option<ServerWelcome> {
        let mut buf = [0u8; MAX_UDP_PACKET];
        loop {
            match self.socket.recv_from(&mut buf) {
                Ok((n, _)) => match decode_packet(&buf[..n]) {
                    Ok((hdr, payload)) if hdr.kind == PacketKind::ServerWelcome => {
                        if let Ok(w) = ServerWelcome::decode(payload) {
                            self.client_id = Some(w.client_id);
                            self.player_slot = Some(w.player_slot);
                            return Some(w);
                        }
                    }
                    Ok((hdr, payload)) if hdr.kind == PacketKind::AoiDeltaSnapshot => {
                        if let Ok(snap) = AoiDeltaSnapshot::decode(payload) {
                            self.apply_snapshot(snap);
                        }
                    }
                    Err(NetError::CrcMismatch { .. }) => {
                        self.crc_errors += 1;
                    }
                    _ => {}
                },
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return None,
                Err(_) => return None,
            }
        }
    }

    pub fn send_input(
        &mut self,
        move_x_i8: i8,
        move_z_i8: i8,
        action_flags: u8,
        hotbar_slot: u8,
    ) -> Result<(), NetError> {
        self.local_tick = self.local_tick.wrapping_add(1);
        let tick = self.local_tick;
        let dx = (move_x_i8 as f32 / 127.0).clamp(-1.0, 1.0);
        let dz = (move_z_i8 as f32 / 127.0).clamp(-1.0, 1.0);
        let len = (dx * dx + dz * dz).sqrt();
        if len > 0.01 {
            let scale = if len > 1.0 { 1.0 / len } else { 1.0 };
            self.predicted_x += dx * scale * PLAYER_MOVE_SPEED_WU * FIXED_DT;
            self.predicted_z += dz * scale * PLAYER_MOVE_SPEED_WU * FIXED_DT;
        }
        self.input_history.push_back((tick, move_x_i8, move_z_i8));
        while self.input_history.len() > 64 {
            self.input_history.pop_front();
        }
        let payload = ClientInput {
            client_tick: tick,
            move_x_i8,
            move_z_i8,
            action_flags,
            hotbar_slot,
        }
        .encode();
        let seq = self.next_seq();
        let pkt = encode_packet(PacketKind::ClientInput, seq, tick, &payload)?;
        self.socket.send_to(&pkt, self.server_addr)?;
        Ok(())
    }

    pub fn poll_snapshots(&mut self) -> usize {
        let mut buf = [0u8; MAX_UDP_PACKET];
        let mut count = 0usize;
        loop {
            match self.socket.recv_from(&mut buf) {
                Ok((n, _)) => match decode_packet(&buf[..n]) {
                    Ok((hdr, payload)) if hdr.kind == PacketKind::AoiDeltaSnapshot => {
                        if let Ok(snap) = AoiDeltaSnapshot::decode(payload) {
                            self.apply_snapshot(snap);
                            count += 1;
                        }
                    }
                    Ok((hdr, payload)) if hdr.kind == PacketKind::ServerWelcome => {
                        if let Ok(w) = ServerWelcome::decode(payload) {
                            self.client_id = Some(w.client_id);
                            self.player_slot = Some(w.player_slot);
                        }
                    }
                    Err(NetError::CrcMismatch { .. }) => {
                        self.crc_errors += 1;
                    }
                    _ => {}
                },
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
        count
    }

    fn apply_snapshot(&mut self, snap: AoiDeltaSnapshot) {
        self.snapshots_received += 1;
        self.last_server_tick = snap.server_tick;
        self.vitals = (snap.hp_pct, snap.hunger_pct, snap.sanity_pct, snap.temp_c_i8);
        let (sx, sz) = QuantizedEntityNetState::to_world_pos(snap.self_x_q16, snap.self_z_q16);
        while let Some(&(t, _, _)) = self.input_history.front() {
            if t <= snap.last_acked_input_tick {
                self.input_history.pop_front();
            } else {
                break;
            }
        }
        let mut rx = sx;
        let mut rz = sz;
        for &(_, mx, mz) in &self.input_history {
            let dx = (mx as f32 / 127.0).clamp(-1.0, 1.0);
            let dz = (mz as f32 / 127.0).clamp(-1.0, 1.0);
            let len = (dx * dx + dz * dz).sqrt();
            if len > 0.01 {
                let scale = if len > 1.0 { 1.0 / len } else { 1.0 };
                rx += dx * scale * PLAYER_MOVE_SPEED_WU * FIXED_DT;
                rz += dz * scale * PLAYER_MOVE_SPEED_WU * FIXED_DT;
            }
        }
        self.predicted_x = rx;
        self.predicted_z = rz;
        self.remote_entities.clear();
        for ent in snap.entities {
            self.remote_entities.insert(ent.entity_id, ent);
        }
    }

    pub fn predicted_pos(&self) -> (f32, f32) {
        (self.predicted_x, self.predicted_z)
    }

    pub fn remote_entities(&self) -> &FxHashMap<u32, QuantizedEntityNetState> {
        &self.remote_entities
    }

    pub fn crc_errors(&self) -> u64 {
        self.crc_errors
    }

    pub fn snapshots_received(&self) -> u64 {
        self.snapshots_received
    }

    pub fn vitals(&self) -> (u8, u8, u8, i8) {
        self.vitals
    }
}
