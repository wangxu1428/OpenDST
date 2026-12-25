use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use opendst_net::{
    decode_packet, encode_packet, AoiDeltaFrame, AoiDeltaSnapshot, ClientCommandPacket, ClientHello,
    ClientTransport, DeliveryMode, NetCommandKind, PacketKind, PlayerHudSnapshot,
    QuantizedEntityNetState, SaveAck, ServerTransport, ServerWelcome, TransportEvent,
    UdpClientTransport, UdpServerTransport,
};
use opendst_persistence::write_day1_save_atomic;
use opendst_sim::survival::{
    tuning, CraftRecipe, Day1World, ItemKind, SurvivalCommand,
};

use crate::camera::DstCamera;
use crate::renderer::WgpuRenderer;
use crate::scene::WorldScene;
use crate::types::{CameraMode, GameplayHudState, HudStats, TimeOfDay};

pub struct NetworkClient {
    transport: UdpClientTransport,
    pub welcome: Option<ServerWelcome>,
    pub client_replica: BTreeMap<u32, QuantizedEntityNetState>,
    pub last_hud: Option<PlayerHudSnapshot>,
    pub last_save_ack: Option<SaveAck>,
    tick_hud_history: BTreeMap<u32, PlayerHudSnapshot>,
    tick_replica_history: BTreeMap<u32, BTreeMap<u32, QuantizedEntityNetState>>,
    replica_tick: Option<u32>,
    replica_ready: bool,
    pending_aoi_tick: Option<u32>,
    pending_aoi_chunk_count: u32,
    pending_aoi_frames: BTreeMap<u32, AoiDeltaFrame>,
    command_seq: u32,
    packet_seq: u16,
}

impl NetworkClient {
    pub fn connect(addr: &str, name: &str, timeout: Duration) -> Result<Self, String> {
        let transport = UdpClientTransport::connect(addr).map_err(|error| error.to_string())?;
        let mut client = Self {
            transport,
            welcome: None,
            client_replica: BTreeMap::new(),
            last_hud: None,
            last_save_ack: None,
            tick_hud_history: BTreeMap::new(),
            tick_replica_history: BTreeMap::new(),
            replica_tick: None,
            replica_ready: false,
            pending_aoi_tick: None,
            pending_aoi_chunk_count: 0,
            pending_aoi_frames: BTreeMap::new(),
            command_seq: 1,
            packet_seq: 1,
        };
        client.send_packet(PacketKind::ClientHello, 0, &ClientHello { name: name.to_string() }.encode())?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            client.pump()?;
            if client.welcome.is_some()
                && client.replica_ready
                && client.last_hud.as_ref().is_some_and(|hud| client.replica_tick == Some(hud.server_tick))
            {
                return Ok(client);
            }
            thread::sleep(Duration::from_millis(4));
        }
        Err(format!("timed out waiting for live server welcome and initial world snapshot at {addr}"))
    }

    fn send_packet(&mut self, kind: PacketKind, tick: u32, payload: &[u8]) -> Result<(), String> {
        let bytes = encode_packet(kind, self.packet_seq, tick, payload).map_err(|error| error.to_string())?;
        self.packet_seq = self.packet_seq.wrapping_add(1);
        self.transport.send(DeliveryMode::ReliableOrdered, &bytes).map_err(|error| error.to_string())
    }

    pub fn send_command(&mut self, kind: NetCommandKind) -> Result<(), String> {
        let tick = self.last_hud.as_ref().map_or(0, |hud| hud.server_tick);
        let command = ClientCommandPacket { client_seq: self.command_seq, client_tick: tick, kind };
        self.command_seq = self.command_seq.wrapping_add(1);
        self.send_packet(PacketKind::ClientCommand, tick, &command.encode())
    }

    pub fn pump(&mut self) -> Result<(), String> {
        for event in self.transport.poll_events().map_err(|error| error.to_string())? {
            if let TransportEvent::Message { payload, .. } = event {
                let Ok((header, body)) = decode_packet(&payload) else { continue };
                match header.kind {
                    PacketKind::ServerWelcome => {
                        self.welcome = Some(ServerWelcome::decode(body).map_err(|error| error.to_string())?);
                    }
                    PacketKind::AoiEntityDelta => {
                        let frame = AoiDeltaFrame::decode(body).map_err(|error| error.to_string())?;
                        if self.replica_tick.is_some_and(|tick| frame.server_tick <= tick) {
                            continue;
                        }
                        if self.pending_aoi_tick.is_some_and(|tick| frame.server_tick < tick) {
                            continue;
                        }
                        if self.pending_aoi_tick != Some(frame.server_tick) {
                            self.pending_aoi_tick = Some(frame.server_tick);
                            self.pending_aoi_chunk_count = frame.chunk_count;
                            self.pending_aoi_frames.clear();
                        }
                        if frame.chunk_count != self.pending_aoi_chunk_count {
                            continue;
                        }
                        let server_tick = frame.server_tick;
                        self.pending_aoi_frames.insert(frame.chunk_index, frame);
                        if self.pending_aoi_frames.len() == self.pending_aoi_chunk_count as usize {
                            let frames = std::mem::take(&mut self.pending_aoi_frames);
                            let is_full_resync = frames.values().any(|frame| frame.is_full_resync);
                            if is_full_resync {
                                self.client_replica.clear();
                            }
                            for frame in frames.into_values() {
                                for entity in frame.upserts {
                                    self.client_replica.insert(entity.entity_id, entity);
                                }
                                for id in frame.removes {
                                    self.client_replica.remove(&id);
                                }
                            }
                            self.replica_tick = Some(server_tick);
                            if is_full_resync {
                                self.replica_ready = true;
                            }
                            self.tick_replica_history.insert(server_tick, self.client_replica.clone());
                            while self.tick_replica_history.len() > 24 {
                                if let Some(&oldest) = self.tick_replica_history.keys().next() {
                                    self.tick_replica_history.remove(&oldest);
                                }
                            }
                            let ack_payload = AoiDeltaSnapshot {
                                server_tick,
                                last_acked_input_tick: 0,
                                self_x_q16: 0,
                                self_z_q16: 0,
                                hp_pct: 0,
                                hunger_pct: 0,
                                sanity_pct: 0,
                                temp_c_i8: 0,
                                entities: Vec::new(),
                            }
                            .encode();
                            if let Err(error) = self.send_packet(PacketKind::AoiDeltaSnapshot, server_tick, &ack_payload) {
                                log::warn!("failed to send AOI tick {server_tick} ACK: {error}");
                            }
                        }
                    }
                    PacketKind::PlayerHudSnapshot => {
                        let snapshot = PlayerHudSnapshot::decode(body).map_err(|error| error.to_string())?;
                        self.tick_hud_history.insert(snapshot.server_tick, snapshot.clone());
                        while self.tick_hud_history.len() > 24 {
                            if let Some(&oldest) = self.tick_hud_history.keys().next() {
                                self.tick_hud_history.remove(&oldest);
                            }
                        }
                        if self.last_hud.as_ref().is_none_or(|current| snapshot.server_tick >= current.server_tick) {
                            self.last_hud = Some(snapshot);
                        }
                    }
                    PacketKind::SaveAck => {
                        self.last_save_ack = Some(SaveAck::decode(body).map_err(|error| error.to_string())?);
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub fn pump_for(&mut self, duration: Duration) -> Result<(), String> {
        let deadline = Instant::now() + duration;
        while Instant::now() < deadline {
            self.pump()?;
            thread::sleep(Duration::from_millis(4));
        }
        Ok(())
    }

    pub fn disconnect(&mut self) -> Result<(), String> {
        self.send_packet(PacketKind::Disconnect, self.last_hud.as_ref().map_or(0, |hud| hud.server_tick), &[])?;
        self.transport.disconnect().map_err(|error| error.to_string())
    }
}

pub fn phase_time(phase: u8) -> TimeOfDay {
    match phase {
        1 => TimeOfDay::Dusk,
        2 => TimeOfDay::Night,
        _ => TimeOfDay::Day,
    }
}

pub fn gameplay_hud(snapshot: &PlayerHudSnapshot) -> GameplayHudState {
    GameplayHudState {
        hp: snapshot.health,
        max_hp: snapshot.max_health,
        hunger: snapshot.hunger,
        max_hunger: snapshot.max_hunger,
        sanity: snapshot.sanity,
        max_sanity: snapshot.max_sanity,
        day_count: snapshot.day_count,
        phase: snapshot.phase,
        phase_progress: snapshot.phase_progress_u16 as f32 / u16::MAX as f32,
        in_light: snapshot.in_light,
        charlie_warning: snapshot.charlie_warning,
        hands_item: snapshot.hands_item,
        hands_uses: snapshot.hands_uses,
        craftable_mask: snapshot.craftable_mask,
        prompt_kind: snapshot.prompt_kind,
        slots: snapshot.slots,
    }
}

pub fn spawn_host_server(seed: u64) -> Result<(SocketAddr, JoinHandle<()>), String> {
    let (addr_tx, addr_rx) = mpsc::sync_channel::<Result<SocketAddr, String>>(1);
    let join = thread::Builder::new()
        .name("opendst-day1-loopback".into())
        .spawn(move || host_server_loop(seed, addr_tx))
        .map_err(|error| format!("failed to start loopback server thread: {error}"))?;
    let addr = addr_rx
        .recv_timeout(Duration::from_secs(3))
        .map_err(|error| format!("loopback server did not report bind status: {error}"))??;
    Ok((addr, join))
}

fn host_server_loop(seed: u64, addr_tx: mpsc::SyncSender<Result<SocketAddr, String>>) {
    let mut transport = match UdpServerTransport::bind("127.0.0.1:0") {
        Ok(transport) => transport,
        Err(error) => {
            let msg = format!("loopback UDP bind failed: {error}");
            log::error!("{msg}");
            let _ = addr_tx.send(Err(msg));
            return;
        }
    };
    let addr = match transport.local_addr() {
        Ok(addr) => addr,
        Err(error) => {
            let msg = format!("loopback local_addr failed: {error}");
            log::error!("{msg}");
            let _ = addr_tx.send(Err(msg));
            return;
        }
    };
    let _ = addr_tx.send(Ok(addr));
    let mut world = Day1World::new_day1_clearing(seed);
    let mut peers = BTreeMap::new();
    let mut next_slot = 0u32;
    let mut pending_commands = Vec::new();
    let mut pending_save_peers = Vec::new();
    let tick_duration = Duration::from_nanos(1_000_000_000 / 30);
    let mut next_tick = Instant::now();
    let mut outbound_seq = 1u16;
    loop {
        let events = match transport.poll_events() {
            Ok(events) => events,
            Err(error) => {
                log::error!("loopback server poll_events failed; stopping host loop: {error}");
                break;
            }
        };
        for event in events {
            match event {
                TransportEvent::Message { peer, payload } => {
                    let Ok((header, body)) = decode_packet(&payload) else { continue };
                    match header.kind {
                        PacketKind::ClientHello => {
                            if ClientHello::decode(body).is_err() { continue }
                            let slot = *peers.entry(peer).or_insert_with(|| {
                                let slot = next_slot;
                                next_slot = next_slot.saturating_add(1);
                                slot
                            });
                            world.ensure_player(slot);
                            let welcome = ServerWelcome { client_id: slot.saturating_add(1), player_slot: slot, world_seed: seed, world_w: 240, world_h: 240 };
                            match encode_packet(PacketKind::ServerWelcome, outbound_seq, world.tick as u32, &welcome.encode()) {
                                Ok(packet) => {
                                    outbound_seq = outbound_seq.wrapping_add(1);
                                    if let Err(error) = transport.send(peer, DeliveryMode::ReliableOrdered, &packet) {
                                        log::warn!("loopback ServerWelcome send failed: {error}");
                                    }
                                }
                                Err(error) => log::warn!("loopback ServerWelcome encode failed: {error}"),
                            }
                        }
                        PacketKind::ClientCommand => {
                            let Some(&slot) = peers.get(&peer) else { continue };
                            let Ok(command) = ClientCommandPacket::decode(body) else { continue };
                            match command.kind {
                                NetCommandKind::MoveIntent { x, z } => pending_commands.push(SurvivalCommand::MoveIntent { player_slot: slot, x, z }),
                                NetCommandKind::SmartAction => pending_commands.push(SurvivalCommand::SmartAction { player_slot: slot }),
                                NetCommandKind::CraftRecipe { recipe_id: 1 } => pending_commands.push(SurvivalCommand::CraftRecipe { player_slot: slot, recipe: CraftRecipe::Axe }),
                                NetCommandKind::CraftRecipe { recipe_id: 2 } => pending_commands.push(SurvivalCommand::CraftRecipe { player_slot: slot, recipe: CraftRecipe::Campfire }),
                                NetCommandKind::UseItem { slot: index } => pending_commands.push(SurvivalCommand::UseSlot { player_slot: slot, slot: index }),
                                NetCommandKind::RequestSave => {
                                    if !pending_save_peers.contains(&peer) {
                                        pending_save_peers.push(peer);
                                    }
                                }
                                _ => {}
                            }
                        }
                        PacketKind::Disconnect => {
                            peers.remove(&peer);
                            let _ = ServerTransport::disconnect(&mut transport, peer);
                        }
                        _ => {}
                    }
                }
                TransportEvent::Disconnected(peer) => { peers.remove(&peer); }
                TransportEvent::Connected(_) => {}
            }
        }

        let now = Instant::now();
        if now >= next_tick {
            next_tick = now + tick_duration;
            let commands = std::mem::take(&mut pending_commands);
            world.step_tick(1.0 / 30.0, 1.0, &commands);
            let net_entities = world.iter_net_entities();
            let entities: Vec<_> = net_entities.into_iter().map(|entity| {
                let (x_q16, z_q16) = QuantizedEntityNetState::from_world_pos(entity.x, entity.z);
                QuantizedEntityNetState { entity_id: entity.entity_id, x_q16, z_q16, prefab_id: entity.prefab_id, sg_and_facing: entity.sg_and_facing, hp_pct: entity.hp_pct }
            }).collect();
            for (&peer, &slot) in &peers {
                let player = world.ensure_player(slot).clone();
                let (player_x_q16, player_z_q16) = QuantizedEntityNetState::from_world_pos(player.x, player.z);
                let radius_sq = 48.0 * 48.0;
                let upserts: Vec<_> = entities.iter().copied().filter(|entity| {
                    let (x, z) = QuantizedEntityNetState::to_world_pos(entity.x_q16, entity.z_q16);
                    (x - player.x).powi(2) + (z - player.z).powi(2) <= radius_sq
                }).collect();
                let frame = AoiDeltaFrame {
                    server_tick: world.tick as u32,
                    baseline_tick: world.tick as u32,
                    last_acked_seq: 0,
                    self_x_q16: player_x_q16,
                    self_z_q16: player_z_q16,
                    hp_pct: (player.health / tuning::WILSON_HEALTH * 100.0).clamp(0.0, 100.0) as u8,
                    hunger_pct: (player.hunger / tuning::WILSON_HUNGER * 100.0).clamp(0.0, 100.0) as u8,
                    sanity_pct: (player.sanity / tuning::WILSON_SANITY * 100.0).clamp(0.0, 100.0) as u8,
                    temp_c_i8: 20,
                    is_full_resync: true,
                    chunk_index: 0,
                    chunk_count: 1,
                    upserts,
                    removes: Vec::new(),
                };
                for chunk in frame.encode_chunks() {
                    match encode_packet(PacketKind::AoiEntityDelta, outbound_seq, world.tick as u32, &chunk) {
                        Ok(packet) => {
                            outbound_seq = outbound_seq.wrapping_add(1);
                            if let Err(error) = transport.send(peer, DeliveryMode::Unreliable, &packet) {
                                log::warn!("loopback AOI send failed: {error}");
                            }
                        }
                        Err(error) => log::warn!("loopback AOI encode failed: {error}"),
                    }
                }
                let (prompt, prompt_target_id) = world.nearest_prompt(slot);
                let hud = PlayerHudSnapshot {
                    server_tick: world.tick as u32,
                    player_entity_id: player.entity_id,
                    player_x_q16,
                    player_z_q16,
                    health: player.health,
                    max_health: tuning::WILSON_HEALTH,
                    hunger: player.hunger,
                    max_hunger: tuning::WILSON_HUNGER,
                    sanity: player.sanity,
                    max_sanity: tuning::WILSON_SANITY,
                    day_count: world.clock.day,
                    phase: world.clock.phase() as u8,
                    phase_progress_u16: (world.clock.phase_progress() * u16::MAX as f32) as u16,
                    charlie_warning: player.charlie_warning,
                    in_light: player.in_light,
                    alive: player.alive,
                    hands_item: player.hands.item as u8,
                    hands_uses: player.hands.uses,
                    craftable_mask: world.craftable_mask(slot),
                    prompt_kind: prompt as u8,
                    prompt_target_id,
                    slots: player.slots.map(|item| (item.item as u8, item.count)),
                    world_digest: world.survival_digest(),
                };
                match encode_packet(PacketKind::PlayerHudSnapshot, outbound_seq, world.tick as u32, &hud.encode()) {
                    Ok(packet) => {
                        outbound_seq = outbound_seq.wrapping_add(1);
                        if let Err(error) = transport.send(peer, DeliveryMode::Unreliable, &packet) {
                            log::warn!("loopback HUD send failed: {error}");
                        }
                    }
                    Err(error) => log::warn!("loopback HUD encode failed: {error}"),
                }
            }
            let save_peers = std::mem::take(&mut pending_save_peers);
            if !save_peers.is_empty() {
                let save_path = std::env::temp_dir().join("opendst_host_play_save").join("day1_save.odsv");
                let (saved_ok, digest) = match write_day1_save_atomic(&save_path, &world) {
                    Ok(digest) => (true, digest),
                    Err(error) => {
                        log::error!("loopback host save to {} failed: {error}", save_path.display());
                        (false, world.survival_digest())
                    }
                };
                let ack = SaveAck { server_tick: world.tick as u32, saved_ok, world_digest: digest };
                for peer in save_peers {
                    match encode_packet(PacketKind::SaveAck, outbound_seq, ack.server_tick, &ack.encode()) {
                        Ok(packet) => {
                            outbound_seq = outbound_seq.wrapping_add(1);
                            if let Err(error) = transport.send(peer, DeliveryMode::ReliableOrdered, &packet) {
                                log::warn!("loopback SaveAck send failed: {error}");
                            }
                        }
                        Err(error) => log::warn!("loopback SaveAck encode failed: {error}"),
                    }
                }
            }
        } else {
            thread::sleep(Duration::from_millis(2));
        }
    }
}

fn snapshot_inventory_count(hud: &PlayerHudSnapshot, item: u8) -> u16 {
    hud.slots.iter().filter(|(kind, _)| *kind == item).map(|(_, count)| *count).sum()
}

fn nearest_entity(client: &NetworkClient, prefab_id: u16) -> Option<(u32, f32, f32, f32)> {
    let hud = client.last_hud.as_ref()?;
    let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
    client.client_replica.values().filter_map(|entity| {
        if entity.prefab_id != prefab_id { return None }
        let state = entity.sg_and_facing >> 2;
        if matches!(prefab_id, 3 | 4 | 6) && state == 3 { return None }
        let (x, z) = QuantizedEntityNetState::to_world_pos(entity.x_q16, entity.z_q16);
        Some((entity.entity_id, x, z, (x - px).hypot(z - pz)))
    }).min_by(|a, b| a.3.total_cmp(&b.3).then_with(|| a.0.cmp(&b.0)))
}

fn gather_day1_materials(client: &mut NetworkClient) -> Result<(), String> {
    let requirements = [
        (3u16, ItemKind::Twigs as u8, 1u16),
        (4u16, ItemKind::CutGrass as u8, 3u16),
        (5u16, ItemKind::Flint as u8, 1u16),
        (6u16, ItemKind::Berries as u8, 1u16),
    ];
    let deadline = Instant::now() + Duration::from_secs(42);
    let mut last_action = Instant::now() - Duration::from_secs(1);
    let mut last_move = Instant::now() - Duration::from_secs(1);
    while Instant::now() < deadline {
        client.pump()?;
        let Some(hud) = client.last_hud.as_ref() else { continue };
        let missing: Vec<_> = requirements.iter().copied().filter(|(_, item, required)| snapshot_inventory_count(hud, *item) < *required).collect();
        if missing.is_empty() { return Ok(()) }
        let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
        let candidate = client.client_replica.values().filter_map(|entity| {
            if !missing.iter().any(|(prefab, _, _)| *prefab == entity.prefab_id) { return None }
            if matches!(entity.prefab_id, 3 | 4 | 6) && entity.sg_and_facing >> 2 == 3 { return None }
            let (x, z) = QuantizedEntityNetState::to_world_pos(entity.x_q16, entity.z_q16);
            Some((entity.entity_id, x, z, (x - px).hypot(z - pz)))
        }).min_by(|a, b| a.3.total_cmp(&b.3).then_with(|| a.0.cmp(&b.0)));
        let Some((target_id, x, z, distance)) = candidate else {
            thread::sleep(Duration::from_millis(8));
            continue;
        };
        let prompt_target_id = hud.prompt_target_id;
        let stop_distance = if prompt_target_id == target_id { 2.8 } else { 0.55 };
        if distance > stop_distance {
            if last_move.elapsed() >= Duration::from_millis(33) {
                let len = distance.max(0.001);
                client.send_command(NetCommandKind::MoveIntent { x: (x - px) / len, z: (z - pz) / len })?;
                last_move = Instant::now();
            }
        } else {
            if last_move.elapsed() >= Duration::from_millis(33) {
                client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
                last_move = Instant::now();
            }
            if prompt_target_id == target_id && last_action.elapsed() >= Duration::from_millis(90) {
                client.send_command(NetCommandKind::SmartAction)?;
                last_action = Instant::now();
            }
        }
        thread::sleep(Duration::from_millis(3));
    }
    Err("timed out gathering the Day-1 axe and campfire materials".into())
}

fn chop_evergreen_and_pick_logs(client: &mut NetworkClient) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(55);
    let mut last_move = Instant::now() - Duration::from_secs(1);
    let mut last_action = Instant::now() - Duration::from_secs(1);
    while Instant::now() < deadline {
        client.pump()?;
        let Some(hud) = client.last_hud.as_ref() else { continue };
        if snapshot_inventory_count(hud, ItemKind::Log as u8) >= 4 { return Ok(()) }
        let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
        let tree = nearest_entity(client, 2);
        let log = nearest_entity(client, 8);
        let target = match (tree, log) {
            (Some(tree), Some(log)) if log.3 <= tree.3 => log,
            (Some(tree), _) => tree,
            (None, Some(log)) => log,
            (None, None) => return Err("server AOI has no evergreen or dropped logs".into()),
        };
        let (target_id, x, z, distance) = target;
        let is_tree = client.client_replica.get(&target_id).is_some_and(|entity| entity.prefab_id == 2);
        let prompt_target_id = hud.prompt_target_id;
        let stop_distance = if prompt_target_id == target_id { 2.8 } else { 0.55 };
        if distance > stop_distance {
            if last_move.elapsed() >= Duration::from_millis(33) {
                let len = distance.max(0.001);
                client.send_command(NetCommandKind::MoveIntent { x: (x - px) / len, z: (z - pz) / len })?;
                last_move = Instant::now();
            }
        } else {
            if last_move.elapsed() >= Duration::from_millis(33) {
                client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
                last_move = Instant::now();
            }
            if prompt_target_id == target_id && last_action.elapsed() >= Duration::from_millis(if is_tree { 90 } else { 70 }) {
                client.send_command(NetCommandKind::SmartAction)?;
                last_action = Instant::now();
            }
        }
        thread::sleep(Duration::from_millis(4));
    }
    Err("timed out chopping evergreens and collecting four logs".into())
}

fn save_rgba_png(rgba: Vec<u8>, width: u32, height: u32, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|error| format!("create screenshot directory: {error}"))?;
    }
    image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "Vulkan readback returned an invalid RGBA frame".to_string())?
        .save(path)
        .map_err(|error| format!("save screenshot {}: {error}", path.display()))
}

fn capture_live_frame(client: &NetworkClient, scene: &mut WorldScene, camera: &mut DstCamera, renderer: &mut WgpuRenderer, path: &Path, label: &str) -> Result<(), String> {
    let hud = client.last_hud.as_ref().ok_or_else(|| "server HUD snapshot missing during capture".to_string())?;
    (camera.target_x, camera.target_z) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
    scene.sync_from_net_entities(&client.client_replica);
    let time = phase_time(hud.phase);
    let packet = scene.build_frame_packet(camera, 1280.0 / 720.0, time, hud.server_tick as f32 / 30.0, CameraMode::Base);
    let uploads = scene.drain_pending_sprite_textures();
    if !uploads.is_empty() { renderer.upload_sprite_textures(&uploads); }
    let stats = HudStats {
        fps: 0.0,
        p1_low_fps: 0.0,
        frame_ms: 0.0,
        visible_entities: packet.visible_entities,
        total_entities: packet.total_entities,
        draw_calls: 0,
        triangles: 0,
        heading_deg: camera.heading_deg,
        zoom: camera.distance,
        time_of_day: time,
        world_label: label.to_string(),
        gameplay: Some(gameplay_hud(hud)),
    };
    let (rgba, _, _) = renderer.render_headless_rgba(&packet, &stats)?;
    save_rgba_png(rgba, 1280, 720, path)
}

fn hex_digest(digest: &[u8; 16]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn final_state(hud: &PlayerHudSnapshot, replica: &BTreeMap<u32, QuantizedEntityNetState>, replica_tick: Option<u32>) -> Result<serde_json::Value, String> {
    if replica_tick != Some(hud.server_tick) {
        return Err("final HUD and AOI replica snapshots do not share a server tick".into());
    }
    let campfire = replica.values().find(|entity| entity.prefab_id == 7)
        .ok_or_else(|| "live replica has no crafted campfire".to_string())?;
    let state = campfire.sg_and_facing >> 2;
    let inventory: Vec<[u16; 2]> = hud.slots.iter().filter(|(item, count)| *item != 0 && *count != 0)
        .map(|(item, count)| [*item as u16, *count]).collect();
    Ok(serde_json::json!({
        "hp": hud.health,
        "hunger": hud.hunger,
        "sanity": hud.sanity,
        "day": hud.day_count,
        "hands": { "item": hud.hands_item, "uses": hud.hands_uses },
        "inventory": inventory,
        "campfire": { "lit": (4..=6).contains(&state), "fuel_pct": campfire.hp_pct },
    }))
}

fn wait_for_save_ack(
    client: &mut NetworkClient,
    timeout: Duration,
) -> Result<(SaveAck, PlayerHudSnapshot, BTreeMap<u32, QuantizedEntityNetState>), String> {
    client.last_save_ack = None;
    client.send_command(NetCommandKind::RequestSave)?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        client.pump()?;
        if let Some(ack) = client.last_save_ack {
            if !ack.saved_ok {
                return Err("server reported SaveAck saved_ok=false".into());
            }
            if let (Some(hud), Some(replica)) = (
                client.tick_hud_history.get(&ack.server_tick),
                client.tick_replica_history.get(&ack.server_tick),
            ) {
                if hud.world_digest == ack.world_digest {
                    return Ok((ack, hud.clone(), replica.clone()));
                }
            }
        }
        thread::sleep(Duration::from_millis(4));
    }
    Err("timed out waiting for successful SaveAck and matching HUD/AOI tick snapshot".into())
}

pub fn run_day1_e2e(addr: &str, screenshots_dir: &Path) -> Result<serde_json::Value, String> {
    std::fs::create_dir_all(screenshots_dir).map_err(|error| format!("create screenshot directory: {error}"))?;
    let mut client = NetworkClient::connect(addr, "opendst-day1-e2e", Duration::from_secs(12))?;
    let mut scene = WorldScene::build_day1_ground_scene(None);
    let mut camera = DstCamera::new(0.0, 0.0);
    camera.set_mode_immediate(CameraMode::Base, (0.0, 0.0), scene.world_span);
    camera.set_distance_immediate(21.0);
    let mut renderer = WgpuRenderer::new_headless(1280, 720)?;
    let ground = scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(scene.terrain_vertices());

    let shot1 = screenshots_dir.join("01_spawn.png");
    capture_live_frame(&client, &mut scene, &mut camera, &mut renderer, &shot1, "DAY1_SPAWN")?;
    gather_day1_materials(&mut client)?;
    client.send_command(NetCommandKind::CraftRecipe { recipe_id: 1 })?;
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        client.pump()?;
        if client.last_hud.as_ref().is_some_and(|hud| hud.hands_item == ItemKind::Axe as u8) { break }
        thread::sleep(Duration::from_millis(5));
    }
    if !client.last_hud.as_ref().is_some_and(|hud| hud.hands_item == ItemKind::Axe as u8) {
        return Err("server did not equip the crafted axe".into());
    }
    let shot2 = screenshots_dir.join("02_axe_crafted.png");
    capture_live_frame(&client, &mut scene, &mut camera, &mut renderer, &shot2, "AXE_CRAFTED")?;
    chop_evergreen_and_pick_logs(&mut client)?;
    let campfire_deadline = Instant::now() + Duration::from_secs(40);
    while Instant::now() < campfire_deadline {
        client.pump()?;
        let Some(hud) = client.last_hud.as_ref() else { continue };
        let phase_progress = hud.phase_progress_u16 as f32 / u16::MAX as f32;
        if hud.phase != 0 || phase_progress >= 0.90 { break }
        client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
        client.pump_for(Duration::from_millis(34))?;
    }
    client.send_command(NetCommandKind::CraftRecipe { recipe_id: 2 })?;
    let fire_deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < fire_deadline {
        client.pump()?;
        if client.client_replica.values().any(|entity| entity.prefab_id == 7 && (4..=6).contains(&(entity.sg_and_facing >> 2))) { break }
        thread::sleep(Duration::from_millis(5));
    }
    let has_fire = client.client_replica.values().any(|entity| entity.prefab_id == 7 && (4..=6).contains(&(entity.sg_and_facing >> 2)));
    if !has_fire { return Err("server did not replicate the crafted lit campfire".into()) }
    client.pump_for(Duration::from_millis(100))?;
    if let Some(hud) = client.last_hud.as_ref() {
        let spare_log_slots: Vec<u8> = hud.slots.iter().enumerate()
            .filter_map(|(index, (item, count))| (*item == ItemKind::Log as u8 && *count > 0).then_some(index as u8))
            .collect();
        for slot in spare_log_slots.into_iter().take(2) {
            client.send_command(NetCommandKind::UseItem { slot })?;
        }
    }
    let shot3 = screenshots_dir.join("03_tree_chopped.png");
    capture_live_frame(&client, &mut scene, &mut camera, &mut renderer, &shot3, "TREE_CHOPPED")?;

    let night_deadline = Instant::now() + Duration::from_secs(75);
    let mut night_ticks = 0u32;
    let mut last_tick = 0;
    while Instant::now() < night_deadline {
        client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
        client.pump_for(Duration::from_millis(34))?;
        if let Some(hud) = &client.last_hud {
            if hud.phase == 2 && hud.server_tick != last_tick {
                night_ticks = night_ticks.saturating_add(1);
                last_tick = hud.server_tick;
            }
            if night_ticks >= 10 && hud.in_light && !hud.charlie_warning && hud.alive && (hud.health - hud.max_health).abs() < 0.001 { break }
        }
    }
    let safe_night = client.last_hud.as_ref().is_some_and(|hud| hud.phase == 2 && hud.in_light && !hud.charlie_warning && hud.alive && (hud.health - hud.max_health).abs() < 0.001 && night_ticks >= 10);
    if !safe_night {
        let hud = client.last_hud.as_ref();
        let fire = client.client_replica.values().find(|entity| entity.prefab_id == 7);
        return Err(format!(
            "player did not survive ten night ticks in campfire light at full health (phase={}, night_ticks={}, hp={:.1}/{:.1}, in_light={}, warning={}, alive={}, campfire_state={}, fuel_pct={})",
            hud.map_or(255, |state| state.phase),
            night_ticks,
            hud.map_or(0.0, |state| state.health),
            hud.map_or(0.0, |state| state.max_health),
            hud.is_some_and(|state| state.in_light),
            hud.is_some_and(|state| state.charlie_warning),
            hud.is_some_and(|state| state.alive),
            fire.map_or(255, |state| state.sg_and_facing >> 2),
            fire.map_or(0, |state| state.hp_pct),
        ));
    }
    let shot4 = screenshots_dir.join("04_night_campfire.png");
    capture_live_frame(&client, &mut scene, &mut camera, &mut renderer, &shot4, "NIGHT_CAMPFIRE")?;
    let (save_ack, saved_hud, saved_replica) = wait_for_save_ack(&mut client, Duration::from_secs(8))?;
    let state = final_state(&saved_hud, &saved_replica, Some(save_ack.server_tick))?;
    client.disconnect()?;
    let engine_tuning: serde_json::Map<String, serde_json::Value> = tuning::engine_tuning_entries().into_iter()
        .map(|(key, value)| (key.to_string(), serde_json::json!(value))).collect();
    Ok(serde_json::json!({
        "ok": true,
        "world_digest": hex_digest(&save_ack.world_digest),
        "save_ack_digest": hex_digest(&save_ack.world_digest),
        "save_ack_received": true,
        "charlie_hits": 0,
        "in_light": saved_hud.in_light,
        "final_state": state,
        "engine_tuning": engine_tuning,
        "screenshots": {
            "01_spawn": shot1.display().to_string(),
            "02_axe_crafted": shot2.display().to_string(),
            "03_tree_chopped": shot3.display().to_string(),
            "04_night_campfire": shot4.display().to_string(),
        }
    }))
}

pub fn run_day1_reconnect_check(addr: &str, screenshot_out: &Path) -> Result<serde_json::Value, String> {
    let mut client = NetworkClient::connect(addr, "opendst-day1-reconnect", Duration::from_secs(12))?;
    let hud = client.last_hud.as_ref().ok_or_else(|| "restored server omitted HUD state".to_string())?.clone();
    let mut scene = WorldScene::build_day1_ground_scene(None);
    scene.sync_from_net_entities(&client.client_replica);
    let mut camera = DstCamera::new(0.0, 0.0);
    camera.set_mode_immediate(CameraMode::Base, (0.0, 0.0), scene.world_span);
    camera.set_heading_immediate(90.0);
    if let Some(player) = client.client_replica.values().find(|entity| entity.prefab_id == 1) {
        let (x, z) = QuantizedEntityNetState::to_world_pos(player.x_q16, player.z_q16);
        camera.target_x = x;
        camera.target_z = z;
    }
    let mut renderer = WgpuRenderer::new_headless(1280, 720)?;
    let ground = scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(scene.terrain_vertices());
    capture_live_frame(&client, &mut scene, &mut camera, &mut renderer, screenshot_out, "RECONNECTED")?;
    let state = final_state(&hud, &client.client_replica, client.replica_tick)?;
    let world_digest = hex_digest(&hud.world_digest);
    client.disconnect()?;
    Ok(serde_json::json!({ "ok": true, "world_digest": world_digest, "final_state": state }))
}
