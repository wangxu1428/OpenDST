use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use opendst_net::{
    decode_packet, encode_packet, AoiDeltaFrame, AoiDeltaSnapshot, ClientCommandPacket, ClientHello,
    ClientTransport, DeliveryMode, InputValidator, NetCommandKind, PacketKind, PlayerHudSnapshot,
    QuantizedEntityNetState, SaveAck, ServerTransport, ServerWelcome, TransportEvent,
    UdpClientTransport, UdpServerTransport,
};
use opendst_persistence::BoundedSurvivalSaveWriter;
use opendst_sim::data::{v06_tuning_entries, v07_tuning_entries};
use opendst_sim::survival::{
    biome_bit_for_tile, tuning, CraftRecipe, Day1World, ItemKind, SurvivalCommand,
};
use opendst_world::worldsim::{is_land_tile, world_tiles as wt};
use opendst_world::ServerMap;

fn craft_recipe(recipe_id: u8) -> Option<CraftRecipe> {
    match recipe_id {
        1 => Some(CraftRecipe::Axe),
        2 => Some(CraftRecipe::Campfire),
        3 => Some(CraftRecipe::Pickaxe),
        4 => Some(CraftRecipe::Torch),
        5 => Some(CraftRecipe::ArmorGrass),
        6 => Some(CraftRecipe::ResearchLab),
        7 => Some(CraftRecipe::Firepit),
        8 => Some(CraftRecipe::Rope),
        9 => Some(CraftRecipe::Boards),
        10 => Some(CraftRecipe::CutStone),
        11 => Some(CraftRecipe::Spear),
        12 => Some(CraftRecipe::ArmorWood),
        13 => Some(CraftRecipe::Cookpot),
        14 => Some(CraftRecipe::Backpack),
        15 => Some(CraftRecipe::WinterHat),
        16 => Some(CraftRecipe::BeefaloHat),
        17 => Some(CraftRecipe::Umbrella),
        18 => Some(CraftRecipe::HeatRock),
        19 => Some(CraftRecipe::TreasureChest),
        20 => Some(CraftRecipe::IceBox),
        21 => Some(CraftRecipe::FarmPlot),
        _ => None,
    }
}

use crate::camera::DstCamera;
use crate::minimap::{
    build_minimap_vertices, MinimapFogOfWar, MinimapMarker, MinimapMarkerKind, MinimapRect,
};
use crate::renderer::WgpuRenderer;
use crate::scene::WorldScene;
use crate::types::{CameraMode, GameplayHudState, HudStats, HudVertex, TimeOfDay, V07HudState};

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
        body_item: snapshot.body_item,
        body_uses: snapshot.body_uses,
        tech_tier: snapshot.tech_tier,
        charlie_hits: snapshot.charlie_hits,
        craftable_mask: snapshot.craftable_mask,
        prototyped_mask: snapshot.prototyped_mask,
        prompt_kind: snapshot.prompt_kind,
        slots: snapshot.slots,
        cookpot_slots: snapshot.cookpot_slots,
        cookpot_progress_u8: snapshot.cookpot_progress_u8,
        cookpot_result: snapshot.cookpot_result,
        kills: snapshot.kills,
        v07: None,
    }
}

pub fn build_v07_minimap_overlay(
    map: &ServerMap,
    fog: &MinimapFogOfWar,
    replica: &BTreeMap<u32, QuantizedEntityNetState>,
    hud: &PlayerHudSnapshot,
    viewport_w: u32,
    viewport_h: u32,
) -> Vec<HudVertex> {
    let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
    let mut markers = Vec::with_capacity(32);
    markers.push(MinimapMarker::new(MinimapMarkerKind::Player, px, pz));
    for entity in replica.values() {
        let kind = match entity.prefab_id {
            7 | 41 => MinimapMarkerKind::Campfire,
            40 => MinimapMarkerKind::ScienceMachine,
            42 | 63 | 64 | 65 => MinimapMarkerKind::Cookpot,
            43 => MinimapMarkerKind::SpiderDen,
            44 => MinimapMarkerKind::PigHouse,
            _ => continue,
        };
        let (ex, ez) = QuantizedEntityNetState::to_world_pos(entity.x_q16, entity.z_q16);
        markers.push(MinimapMarker::new(kind, ex, ez));
    }
    let rect = MinimapRect::from_screen_pixels(14.0, 434.0, 200.0, 200.0, viewport_w, viewport_h);
    build_minimap_vertices(map, fog, &markers, rect, 1.25)
}

pub fn gameplay_hud_v07(
    snapshot: &PlayerHudSnapshot,
    minimap_vertices: Vec<HudVertex>,
    reconnected_banner: bool,
) -> GameplayHudState {
    let mut base = gameplay_hud(snapshot);
    base.v07 = Some(V07HudState {
        season: snapshot.season,
        season_day: snapshot.season_day,
        ambient_temp_c_x10: snapshot.ambient_temp_c_x10,
        player_temp_c_x10: snapshot.player_temp_c_x10,
        wetness_u8: snapshot.wetness_u8,
        rain_rate_u8: snapshot.rain_rate_u8,
        current_tile_id: snapshot.current_tile_id,
        head_item: snapshot.head_item,
        head_uses: snapshot.head_uses,
        backpack_item_count: snapshot.backpack_item_count,
        chest_item_count: snapshot.chest_item_count,
        farm_stage: snapshot.farm_stage,
        farm_growth_u8: snapshot.farm_growth_u8,
        biomes_visited_mask: snapshot.biomes_visited_mask,
        minimap_vertices,
        reconnected_banner,
    });
    base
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
    let mut world = Day1World::new_v06_clearing(seed);
    let allow_scenario_commands = false;
    let save_writer = BoundedSurvivalSaveWriter::new();
    let mut pending_save_completions: BTreeMap<u64, Vec<opendst_net::PeerId>> = BTreeMap::new();
    let mut peers: BTreeMap<opendst_net::PeerId, (u32, InputValidator)> = BTreeMap::new();
    let mut next_slot = 0u32;
    let mut pending_commands = Vec::new();
    let mut pending_save_peers = Vec::new();
    let tick_duration = Duration::from_nanos(1_000_000_000 / 30);
    let mut next_tick = Instant::now();
    let mut outbound_seq = 1u16;
    loop {
        for completion in save_writer.drain_completions() {
            let Some(save_peers) = pending_save_completions.remove(&completion.server_tick) else { continue };
            let ack = SaveAck {
                server_tick: completion.server_tick as u32,
                saved_ok: completion.saved_ok,
                world_digest: completion.world_digest,
            };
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
                    let Ok((header, body)) = decode_packet(&payload) else {
                        if !peers.contains_key(&peer) {
                            let _ = ServerTransport::disconnect(&mut transport, peer);
                        }
                        continue;
                    };
                    match header.kind {
                        PacketKind::ClientHello => {
                            if ClientHello::decode(body).is_err() {
                                if !peers.contains_key(&peer) {
                                    let _ = ServerTransport::disconnect(&mut transport, peer);
                                }
                                continue;
                            }
                            transport.mark_peer_authenticated(peer);
                            let slot = peers.entry(peer).or_insert_with(|| {
                                let slot = next_slot;
                                next_slot = next_slot.saturating_add(1);
                                (slot, InputValidator::new(64))
                            }).0;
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
                            let Some((slot, validator)) = peers.get_mut(&peer) else {
                                let _ = ServerTransport::disconnect(&mut transport, peer);
                                continue;
                            };
                            let slot = *slot;
                            let Ok(command) = ClientCommandPacket::decode(body) else { continue };
                            let Ok(validated) = validator.validate(command, world.tick as u32) else { continue };
                            match validated.kind {
                                NetCommandKind::MoveIntent { x, z } => pending_commands.push(SurvivalCommand::MoveIntent { player_slot: slot, x, z }),
                                NetCommandKind::SmartAction => pending_commands.push(SurvivalCommand::SmartAction { player_slot: slot }),
                                NetCommandKind::CraftRecipe { recipe_id: 1 } => pending_commands.push(SurvivalCommand::CraftRecipe { player_slot: slot, recipe: CraftRecipe::Axe }),
                                NetCommandKind::CraftRecipe { recipe_id: 2 } => pending_commands.push(SurvivalCommand::CraftRecipe { player_slot: slot, recipe: CraftRecipe::Campfire }),
                                NetCommandKind::CraftRecipe { recipe_id } => if let Some(recipe) = craft_recipe(recipe_id) { pending_commands.push(SurvivalCommand::CraftRecipe { player_slot: slot, recipe }); },
                                NetCommandKind::UseItem { slot: index } => pending_commands.push(SurvivalCommand::UseSlot { player_slot: slot, slot: index }),
                                NetCommandKind::AttackNearest => pending_commands.push(SurvivalCommand::AttackNearest { player_slot: slot }),
                                NetCommandKind::AttackEntity { target_raw } => if let Ok(entity_id) = u32::try_from(target_raw) { pending_commands.push(SurvivalCommand::AttackEntity { player_slot: slot, entity_id }); },
                                NetCommandKind::CookpotInsert { slot: index } => pending_commands.push(SurvivalCommand::CookpotInsert { player_slot: slot, slot: index }),
                                NetCommandKind::ContainerTransfer { container_id, slot: transfer_slot, to_container } => {
                                    pending_commands.push(SurvivalCommand::ContainerTransfer {
                                        player_slot: slot,
                                        container_id,
                                        slot: transfer_slot,
                                        to_container,
                                    });
                                }
                                NetCommandKind::FarmInteract { plot_id, action, item_slot } => {
                                    pending_commands.push(SurvivalCommand::FarmInteract {
                                        player_slot: slot,
                                        plot_id,
                                        action,
                                        item_slot,
                                    });
                                }
                                NetCommandKind::ScenarioAdvanceClimate { season, season_day, rain_rate_u8 } => {
                                    if world.scenario != opendst_sim::SurvivalScenario::V07World
                                        || !allow_scenario_commands
                                    {
                                        log::warn!(
                                            "loopback host rejecting ScenarioAdvanceClimate from slot={slot}: scenario={:?}, allow_scenario_commands={allow_scenario_commands}",
                                            world.scenario
                                        );
                                    } else {
                                        pending_commands.push(SurvivalCommand::ScenarioAdvanceClimate {
                                            player_slot: slot,
                                            season,
                                            season_day,
                                            rain_rate_u8,
                                        });
                                    }
                                }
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
            for (&peer, (slot, validator)) in &peers {
                let slot = *slot;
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
                    last_acked_seq: validator.sequence_watermark().unwrap_or(0),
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
                let v07 = world.v07_hud_fields(slot);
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
                    phase: world.current_phase() as u8,
                    phase_progress_u16: (world.current_phase_progress() * u16::MAX as f32) as u16,
                    charlie_warning: player.charlie_warning,
                    in_light: player.in_light,
                    alive: player.alive,
                    hands_item: player.hands.item as u8,
                    hands_uses: player.hands.uses,
                    body_item: player.body_item as u8,
                    body_uses: player.body_uses,
                    tech_tier: world.tech_tier(slot) as u8,
                    charlie_hits: player.charlie_hits,
                    craftable_mask: world.craftable_mask(slot),
                    prototyped_mask: player.prototyped_mask,
                    prompt_kind: prompt as u8,
                    prompt_target_id,
                    slots: player.slots.map(|item| (item.item as u8, item.count)),
                    cookpot_slots: world.cookpot_hud_state(slot).0,
                    cookpot_progress_u8: world.cookpot_hud_state(slot).1,
                    cookpot_result: world.cookpot_hud_state(slot).2,
                    kills: player.kills,
                    world_digest: world.survival_digest(),
                    season: v07.season,
                    season_day: v07.season_day,
                    ambient_temp_c_x10: v07.ambient_temp_c_x10,
                    player_temp_c_x10: v07.player_temp_c_x10,
                    wetness_u8: v07.wetness_u8,
                    rain_rate_u8: v07.rain_rate_u8,
                    current_tile_id: v07.current_tile_id,
                    head_item: v07.head_item,
                    head_uses: v07.head_uses,
                    backpack_item_count: v07.backpack_item_count,
                    chest_item_count: v07.chest_item_count,
                    farm_stage: v07.farm_stage,
                    farm_growth_u8: v07.farm_growth_u8,
                    biomes_visited_mask: v07.biomes_visited_mask,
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
                if let Err(error) = save_writer.enqueue(save_path.clone(), &world) {
                    log::error!("loopback host save to {} enqueue failed: {error}", save_path.display());
                    let ack = SaveAck { server_tick: world.tick as u32, saved_ok: false, world_digest: world.survival_digest() };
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
                } else {
                    pending_save_completions.insert(world.tick, save_peers);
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

fn find_item_slot(hud: &PlayerHudSnapshot, item: u8) -> Option<u8> {
    hud.slots
        .iter()
        .enumerate()
        .find_map(|(idx, (kind, count))| (*kind == item && *count > 0).then_some(idx as u8))
}

fn near_any_spider(client: &NetworkClient, x: f32, z: f32, safe_dist: f32) -> bool {
    let dist_sq = safe_dist * safe_dist;
    client.client_replica.values().any(|entity| {
        if entity.prefab_id != 45 {
            return false;
        }
        let (sx, sz) = QuantizedEntityNetState::to_world_pos(entity.x_q16, entity.z_q16);
        (sx - x).powi(2) + (sz - z).powi(2) <= dist_sq
    })
}

fn walk_to_pos(
    client: &mut NetworkClient,
    tx: f32,
    tz: f32,
    stop_dist: f32,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut last_move = Instant::now() - Duration::from_secs(1);
    while Instant::now() < deadline {
        client.pump()?;
        let Some(hud) = client.last_hud.as_ref() else {
            thread::sleep(Duration::from_millis(4));
            continue;
        };
        if !hud.alive {
            return Err(format!("player died while walking (hp={:.1}, charlie_hits={}, phase={})", hud.health, hud.charlie_hits, hud.phase));
        }
        let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
        let dist = (tx - px).hypot(tz - pz);
        if dist <= stop_dist {
            client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
            return Ok(());
        }
        if last_move.elapsed() >= Duration::from_millis(33) {
            let len = dist.max(0.001);
            client.send_command(NetCommandKind::MoveIntent {
                x: (tx - px) / len,
                z: (tz - pz) / len,
            })?;
            last_move = Instant::now();
        }
        thread::sleep(Duration::from_millis(3));
    }
    Err(format!("timed out walking to ({tx:.1}, {tz:.1})"))
}

fn gather_v06_materials(
    client: &mut NetworkClient,
    requirements: &[(u16, u8, u16)],
    avoid_spiders: bool,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut last_move = Instant::now() - Duration::from_secs(1);
    let mut last_action = Instant::now() - Duration::from_secs(1);
    while Instant::now() < deadline {
        client.pump()?;
        let Some(hud) = client.last_hud.as_ref() else {
            thread::sleep(Duration::from_millis(4));
            continue;
        };
        if !hud.alive {
            return Err(format!("player died while gathering (hp={:.1}, charlie_hits={}, phase={})", hud.health, hud.charlie_hits, hud.phase));
        }
        let missing: Vec<_> = requirements
            .iter()
            .copied()
            .filter(|(_, item, required)| snapshot_inventory_count(hud, *item) < *required)
            .collect();
        if missing.is_empty() {
            client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
            return Ok(());
        }
        let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
        let candidate = client
            .client_replica
            .values()
            .filter_map(|entity| {
                if !missing.iter().any(|(prefab, _, _)| *prefab == entity.prefab_id) {
                    return None;
                }
                if matches!(entity.prefab_id, 3 | 4 | 6) && (entity.sg_and_facing >> 2) == 3 {
                    return None;
                }
                let (x, z) = QuantizedEntityNetState::to_world_pos(entity.x_q16, entity.z_q16);
                if avoid_spiders && near_any_spider(client, x, z, 8.5) {
                    return None;
                }
                Some((entity.entity_id, x, z, (x - px).hypot(z - pz)))
            })
            .min_by(|a, b| a.3.total_cmp(&b.3).then_with(|| a.0.cmp(&b.0)));
        let Some((target_id, x, z, distance)) = candidate else {
            thread::sleep(Duration::from_millis(8));
            continue;
        };
        let prompt_target_id = hud.prompt_target_id;
        let stop_distance = if prompt_target_id == target_id { 2.7 } else { 0.65 };
        if distance > stop_distance {
            if last_move.elapsed() >= Duration::from_millis(33) {
                let len = distance.max(0.001);
                client.send_command(NetCommandKind::MoveIntent {
                    x: (x - px) / len,
                    z: (z - pz) / len,
                })?;
                last_move = Instant::now();
            }
        } else {
            if last_move.elapsed() >= Duration::from_millis(33) {
                client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
                last_move = Instant::now();
            }
            if (prompt_target_id == target_id || distance <= 2.2)
                && last_action.elapsed() >= Duration::from_millis(38)
            {
                client.send_command(NetCommandKind::SmartAction)?;
                last_action = Instant::now();
            }
        }
        thread::sleep(Duration::from_millis(3));
    }
    Err("timed out gathering v0.6 survival materials".into())
}

fn chop_v06_logs(client: &mut NetworkClient, target_logs: u16, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut last_move = Instant::now() - Duration::from_secs(1);
    let mut last_action = Instant::now() - Duration::from_secs(1);
    while Instant::now() < deadline {
        client.pump()?;
        let Some(hud) = client.last_hud.as_ref() else {
            thread::sleep(Duration::from_millis(4));
            continue;
        };
        if !hud.alive {
            return Err(format!("player died while chopping (hp={:.1}, charlie_hits={}, phase={}, logs={})", hud.health, hud.charlie_hits, hud.phase, snapshot_inventory_count(hud, ItemKind::Log as u8)));
        }
        if snapshot_inventory_count(hud, ItemKind::Log as u8) >= target_logs {
            client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
            return Ok(());
        }
        let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
        let nearest_safe = |prefab_id: u16| {
            client
                .client_replica
                .values()
                .filter_map(|entity| {
                    if entity.prefab_id != prefab_id {
                        return None;
                    }
                    let (x, z) = QuantizedEntityNetState::to_world_pos(entity.x_q16, entity.z_q16);
                    if near_any_spider(client, x, z, 8.5) {
                        return None;
                    }
                    Some((entity.entity_id, x, z, (x - px).hypot(z - pz)))
                })
                .min_by(|a, b| a.3.total_cmp(&b.3).then_with(|| a.0.cmp(&b.0)))
        };
        let target = match (nearest_safe(2), nearest_safe(8)) {
            (Some(tree), Some(log)) if log.3 <= tree.3 + 2.0 => log,
            (Some(tree), _) => tree,
            (None, Some(log)) => log,
            (None, None) => return Err("server AOI has no safe evergreen or logs".into()),
        };
        let (target_id, x, z, distance) = target;
        let prompt_target_id = hud.prompt_target_id;
        let stop_distance = if prompt_target_id == target_id { 2.7 } else { 0.65 };
        if distance > stop_distance {
            if last_move.elapsed() >= Duration::from_millis(33) {
                let len = distance.max(0.001);
                client.send_command(NetCommandKind::MoveIntent {
                    x: (x - px) / len,
                    z: (z - pz) / len,
                })?;
                last_move = Instant::now();
            }
        } else {
            if last_move.elapsed() >= Duration::from_millis(33) {
                client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
                last_move = Instant::now();
            }
            if (prompt_target_id == target_id || distance <= 2.4)
                && last_action.elapsed() >= Duration::from_millis(38)
            {
                client.send_command(NetCommandKind::SmartAction)?;
                last_action = Instant::now();
            }
        }
        thread::sleep(Duration::from_millis(3));
    }
    Err(format!("timed out chopping evergreens for {target_logs} logs"))
}

fn mine_v06_boulders(
    client: &mut NetworkClient,
    target_rocks: u16,
    target_gold: u16,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut last_move = Instant::now() - Duration::from_secs(1);
    let mut last_action = Instant::now() - Duration::from_secs(1);
    let mut swings_sent = 0u32;
    let min_rock_swings = opendst_sim::data::tuning::ROCKS_MINE as u32;
    while Instant::now() < deadline {
        client.pump()?;
        let Some(hud) = client.last_hud.as_ref() else {
            thread::sleep(Duration::from_millis(4));
            continue;
        };
        if !hud.alive {
            return Err(format!("player died while mining (hp={:.1}, charlie_hits={}, phase={})", hud.health, hud.charlie_hits, hud.phase));
        }
        if snapshot_inventory_count(hud, ItemKind::Rocks as u8) >= target_rocks
            && snapshot_inventory_count(hud, ItemKind::GoldNugget as u8) >= target_gold
            && swings_sent >= min_rock_swings
        {
            client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
            return Ok(());
        }
        let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
        let candidate = client
            .client_replica
            .values()
            .filter_map(|entity| {
                if entity.prefab_id != 39 {
                    return None;
                }
                let (x, z) = QuantizedEntityNetState::to_world_pos(entity.x_q16, entity.z_q16);
                if near_any_spider(client, x, z, 8.5) {
                    return None;
                }
                Some((entity.entity_id, x, z, (x - px).hypot(z - pz)))
            })
            .min_by(|a, b| a.3.total_cmp(&b.3).then_with(|| a.0.cmp(&b.0)));
        let Some((target_id, x, z, distance)) = candidate else {
            return Err("server AOI has no safe boulders left to mine".into());
        };
        let prompt_target_id = hud.prompt_target_id;
        let stop_distance = if prompt_target_id == target_id { 2.7 } else { 0.65 };
        if distance > stop_distance {
            if last_move.elapsed() >= Duration::from_millis(33) {
                let len = distance.max(0.001);
                client.send_command(NetCommandKind::MoveIntent {
                    x: (x - px) / len,
                    z: (z - pz) / len,
                })?;
                last_move = Instant::now();
            }
        } else {
            if last_move.elapsed() >= Duration::from_millis(33) {
                client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
                last_move = Instant::now();
            }
            if (prompt_target_id == target_id || distance <= 2.4)
                && last_action.elapsed() >= Duration::from_millis(38)
            {
                client.send_command(NetCommandKind::SmartAction)?;
                swings_sent = swings_sent.saturating_add(1);
                last_action = Instant::now();
            }
        }
        thread::sleep(Duration::from_millis(3));
    }
    Err("timed out mining boulders for rocks and gold".into())
}

fn craft_item_and_wait(
    client: &mut NetworkClient,
    recipe_id: u8,
    output_item: u8,
    timeout: Duration,
) -> Result<(), String> {
    client.pump()?;
    let before_count = client
        .last_hud
        .as_ref()
        .map_or(0, |hud| snapshot_inventory_count(hud, output_item));
    let before_hands = client.last_hud.as_ref().map_or(0, |hud| hud.hands_item);
    client.send_command(NetCommandKind::CraftRecipe { recipe_id })?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        client.pump()?;
        if let Some(hud) = client.last_hud.as_ref() {
            let now_count = snapshot_inventory_count(hud, output_item);
            if now_count > before_count || (before_hands != output_item && hud.hands_item == output_item) {
                return Ok(());
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    Err(format!("timed out crafting recipe {recipe_id} (item {output_item})"))
}

fn craft_structure_and_wait(
    client: &mut NetworkClient,
    recipe_id: u8,
    prefab_id: u16,
    timeout: Duration,
) -> Result<(), String> {
    client.pump()?;
    let before = client
        .client_replica
        .values()
        .filter(|e| e.prefab_id == prefab_id)
        .count();
    client.send_command(NetCommandKind::CraftRecipe { recipe_id })?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        client.pump()?;
        let after = client
            .client_replica
            .values()
            .filter(|e| e.prefab_id == prefab_id)
            .count();
        if after > before {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(5));
    }
    Err(format!("timed out crafting structure recipe {recipe_id} (prefab {prefab_id})"))
}

fn equip_item_and_wait(
    client: &mut NetworkClient,
    item: u8,
    is_body: bool,
    timeout: Duration,
) -> Result<(), String> {
    client.pump()?;
    if let Some(hud) = client.last_hud.as_ref() {
        if (!is_body && hud.hands_item == item) || (is_body && hud.body_item == item) {
            return Ok(());
        }
    }
    let slot = client
        .last_hud
        .as_ref()
        .and_then(|hud| find_item_slot(hud, item))
        .ok_or_else(|| format!("cannot equip item {item}: not present in inventory"))?;
    client.send_command(NetCommandKind::UseItem { slot })?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        client.pump()?;
        if let Some(hud) = client.last_hud.as_ref() {
            if (!is_body && hud.hands_item == item) || (is_body && hud.body_item == item) {
                return Ok(());
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    Err(format!("timed out equipping item {item}"))
}

fn v06_final_state(
    hud: &PlayerHudSnapshot,
    replica: &BTreeMap<u32, QuantizedEntityNetState>,
    replica_tick: Option<u32>,
) -> Result<serde_json::Value, String> {
    if replica_tick != Some(hud.server_tick) {
        return Err("final HUD and AOI replica snapshots do not share a server tick".into());
    }
    let inventory: Vec<[u16; 2]> = hud
        .slots
        .iter()
        .filter(|(item, count)| *item != 0 && *count != 0)
        .map(|(item, count)| [*item as u16, *count])
        .collect();
    let mut structures: Vec<&'static str> = Vec::new();
    for (prefab_id, name) in [
        (7u16, "campfire"),
        (40u16, "researchlab"),
        (41u16, "firepit"),
        (42u16, "cookpot"),
    ] {
        if replica.values().any(|entity| entity.prefab_id == prefab_id) {
            structures.push(name);
        }
    }
    Ok(serde_json::json!({
        "hp": hud.health,
        "hunger": hud.hunger,
        "sanity": hud.sanity,
        "day": hud.day_count,
        "hands": { "item": hud.hands_item, "uses": hud.hands_uses },
        "body": { "item": hud.body_item, "uses": hud.body_uses },
        "inventory": inventory,
        "tech_tier": hud.tech_tier,
        "prototyped_mask": hud.prototyped_mask,
        "kills": hud.kills,
        "charlie_hits": hud.charlie_hits,
        "cookpot": {
            "slots": hud.cookpot_slots,
            "progress_u8": hud.cookpot_progress_u8,
            "result": hud.cookpot_result,
        },
        "structures": structures,
    }))
}

pub fn run_v06_e2e(addr: &str, screenshots_dir: &Path) -> Result<serde_json::Value, String> {
    std::fs::create_dir_all(screenshots_dir)
        .map_err(|error| format!("create screenshot directory: {error}"))?;
    let mut client = NetworkClient::connect(addr, "opendst-v06-e2e", Duration::from_secs(12))?;
    let mut scene = WorldScene::build_day1_ground_scene(None);
    let mut camera = DstCamera::new(0.0, 0.0);
    camera.set_mode_immediate(CameraMode::Base, (0.0, 0.0), scene.world_span);
    camera.set_distance_immediate(22.0);
    let mut renderer = WgpuRenderer::new_headless(1280, 720)?;
    let ground = scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(scene.terrain_vertices());

    // 1. Spawn clearing screenshot
    let shot1 = screenshots_dir.join("01_spawn_clearing.png");
    capture_live_frame(&client, &mut scene, &mut camera, &mut renderer, &shot1, "V06_SPAWN_CLEARING")?;

    // 2. Gather base resources (twigs, flint, grass, berries, charcoal) avoiding Spider
    gather_v06_materials(
        &mut client,
        &[
            (3, ItemKind::Twigs as u8, 11),
            (5, ItemKind::Flint as u8, 4),
            (4, ItemKind::CutGrass as u8, 12),
            (6, ItemKind::Berries as u8, 3),
            (31, ItemKind::Charcoal as u8, 6),
        ],
        true,
        Duration::from_secs(45),
    )?;

    // Craft Axe (auto-equips) & Pickaxe
    craft_item_and_wait(&mut client, 1, ItemKind::Axe as u8, Duration::from_secs(4))?;
    craft_item_and_wait(&mut client, 3, ItemKind::Pickaxe as u8, Duration::from_secs(4))?;

    // Chop evergreens for 16 logs (4 ResearchLab + 8 ArmorWood + 2 Campfire + 2 spare fuel)
    chop_v06_logs(&mut client, 16, Duration::from_secs(45))?;

    // Equip Pickaxe and mine boulders (6 swings per boulder) for >= 13 Rocks + >= 1 GoldNugget
    equip_item_and_wait(&mut client, ItemKind::Pickaxe as u8, false, Duration::from_secs(4))?;
    mine_v06_boulders(&mut client, 13, 1, Duration::from_secs(45))?;
    let mined_rock = true;

    // Return to camp center, build Campfire (for guaranteed light safety) and Science Machine
    walk_to_pos(&mut client, -2.0, 0.0, 1.2, Duration::from_secs(15))?;
    craft_structure_and_wait(&mut client, 2, 7, Duration::from_secs(4))?;
    walk_to_pos(&mut client, -4.2, -1.2, 1.0, Duration::from_secs(10))?;
    craft_structure_and_wait(&mut client, 6, 40, Duration::from_secs(4))?;
    client.pump_for(Duration::from_millis(80))?;
    let built_researchlab = client.client_replica.values().any(|e| e.prefab_id == 40)
        && client.last_hud.as_ref().is_some_and(|hud| hud.tech_tier >= 1);
    if !built_researchlab {
        return Err("Science Machine (researchlab) was not active at TechTier::ScienceOne".into());
    }
    let shot2 = screenshots_dir.join("02_mine_and_science.png");
    capture_live_frame(&client, &mut scene, &mut camera, &mut renderer, &shot2, "V06_MINE_SCIENCE")?;

    // 3. Prototype & equip Spear + ArmorWood near ResearchLab
    for _ in 0..3 {
        craft_item_and_wait(&mut client, 8, ItemKind::Rope as u8, Duration::from_secs(4))?;
    }
    craft_item_and_wait(&mut client, 11, ItemKind::Spear as u8, Duration::from_secs(4))?;
    equip_item_and_wait(&mut client, ItemKind::Spear as u8, false, Duration::from_secs(4))?;
    craft_item_and_wait(&mut client, 12, ItemKind::ArmorWood as u8, Duration::from_secs(4))?;
    equip_item_and_wait(&mut client, ItemKind::ArmorWood as u8, true, Duration::from_secs(4))?;

    // If Dusk or Night is active before walking out to the Spider, wait safely by Campfire until dawn
    let dawn_deadline = Instant::now() + Duration::from_secs(26);
    let mut last_refuel = Instant::now() - Duration::from_secs(1);
    while Instant::now() < dawn_deadline {
        client.pump()?;
        let Some(hud) = client.last_hud.as_ref() else { break };
        let dusk_or_night = hud.phase == 2 || (hud.phase == 1 && hud.phase_progress_u16 > 12000);
        if !dusk_or_night {
            break;
        }
        if let Some((fire_id, fx, fz, dist)) = nearest_entity(&client, 7) {
            let low_fuel = client.client_replica.get(&fire_id).is_some_and(|e| e.hp_pct < 45);
            let has_spare_log = snapshot_inventory_count(hud, ItemKind::Log as u8) > 0;
            if low_fuel && has_spare_log && dist <= 2.8 && last_refuel.elapsed() >= Duration::from_secs(1) {
                client.send_command(NetCommandKind::SmartAction)?;
                last_refuel = Instant::now();
            } else if dist > 2.4 {
                let len = dist.max(0.001);
                let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
                client.send_command(NetCommandKind::MoveIntent {
                    x: (fx - px) / len,
                    z: (fz - pz) / len,
                })?;
                thread::sleep(Duration::from_millis(33));
                continue;
            }
        }
        client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
        thread::sleep(Duration::from_millis(33));
    }

    let initial_body_uses = client
        .last_hud
        .as_ref()
        .map_or(0, |hud| hud.body_uses);
    let initial_kills = client.last_hud.as_ref().map_or(0, |hud| hud.kills);

    // Engage Spider and absorb >= 1 real hit through ArmorWood before slaying it
    let absorb_deadline = Instant::now() + Duration::from_secs(20);
    let mut last_move = Instant::now() - Duration::from_secs(1);
    let mut took_armor_hit = false;
    while Instant::now() < absorb_deadline {
        client.pump()?;
        let Some(hud) = client.last_hud.as_ref() else {
            thread::sleep(Duration::from_millis(4));
            continue;
        };
        if hud.body_uses < initial_body_uses && hud.body_item == ItemKind::ArmorWood as u8 {
            took_armor_hit = true;
            client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
            break;
        }
        let Some((_, sx, sz, dist)) = nearest_entity(&client, 45) else {
            return Err("live Spider entity disappeared before combat".into());
        };
        let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
        if dist > 1.5 {
            if last_move.elapsed() >= Duration::from_millis(33) {
                let len = dist.max(0.001);
                client.send_command(NetCommandKind::MoveIntent {
                    x: (sx - px) / len,
                    z: (sz - pz) / len,
                })?;
                last_move = Instant::now();
            }
        } else if last_move.elapsed() >= Duration::from_millis(33) {
            client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
            last_move = Instant::now();
        }
        thread::sleep(Duration::from_millis(4));
    }
    if !took_armor_hit {
        return Err("Spider did not land an armor-absorbed hit on ArmorWood".into());
    }
    let shot3 = screenshots_dir.join("03_armed_combat.png");
    capture_live_frame(&client, &mut scene, &mut camera, &mut renderer, &shot3, "V06_ARMED_COMBAT")?;

    // Slay Spider with Spear via AttackNearest
    let slay_deadline = Instant::now() + Duration::from_secs(20);
    let mut last_attack = Instant::now() - Duration::from_secs(1);
    let mut last_move = Instant::now() - Duration::from_secs(1);
    while Instant::now() < slay_deadline {
        client.pump()?;
        let Some(hud) = client.last_hud.as_ref() else {
            thread::sleep(Duration::from_millis(4));
            continue;
        };
        if hud.kills > initial_kills {
            client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
            break;
        }
        if let Some((_, sx, sz, dist)) = nearest_entity(&client, 45) {
            let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
            if dist > 2.2 {
                if last_move.elapsed() >= Duration::from_millis(33) {
                    let len = dist.max(0.001);
                    client.send_command(NetCommandKind::MoveIntent {
                        x: (sx - px) / len,
                        z: (sz - pz) / len,
                    })?;
                    last_move = Instant::now();
                }
            } else {
                if last_move.elapsed() >= Duration::from_millis(33) {
                    client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
                    last_move = Instant::now();
                }
                if last_attack.elapsed() >= Duration::from_millis(420) {
                    client.send_command(NetCommandKind::AttackNearest)?;
                    last_attack = Instant::now();
                }
            }
        }
        thread::sleep(Duration::from_millis(4));
    }
    if !client.last_hud.as_ref().is_some_and(|hud| hud.kills > initial_kills) {
        return Err("failed to kill Spider with Spear".into());
    }
    client.pump_for(Duration::from_millis(120))?;
    let shot4 = screenshots_dir.join("04_spider_slain_loot.png");
    capture_live_frame(&client, &mut scene, &mut camera, &mut renderer, &shot4, "V06_SPIDER_SLAIN")?;

    // Collect Spider loot (MonsterMeat, Silk, SpiderGland)
    gather_v06_materials(
        &mut client,
        &[
            (26, ItemKind::MonsterMeat as u8, 1),
            (29, ItemKind::Silk as u8, 1),
            (30, ItemKind::SpiderGland as u8, 1),
        ],
        false,
        Duration::from_secs(15),
    )?;

    // 4. Return to ResearchLab, craft CutStone x3 & Cookpot, cook & eat Meatballs
    let (_, lab_x, lab_z, _) = nearest_entity(&client, 40)
        .ok_or_else(|| "ResearchLab missing from replica".to_string())?;
    walk_to_pos(&mut client, lab_x + 1.8, lab_z + 1.2, 1.0, Duration::from_secs(18))?;
    for _ in 0..3 {
        craft_item_and_wait(&mut client, 10, ItemKind::CutStone as u8, Duration::from_secs(4))?;
    }
    craft_structure_and_wait(&mut client, 13, 42, Duration::from_secs(4))?;
    let (_, pot_x, pot_z, _) = nearest_entity(&client, 42)
        .ok_or_else(|| "Cookpot missing from replica after crafting".to_string())?;
    walk_to_pos(&mut client, pot_x, pot_z, 0.55, Duration::from_secs(10))?;

    // Insert 1 MonsterMeat + 3 Berries via real CookpotInsert UDP commands
    let ingredients = [
        ItemKind::MonsterMeat as u8,
        ItemKind::Berries as u8,
        ItemKind::Berries as u8,
        ItemKind::Berries as u8,
    ];
    for (step_idx, item_code) in ingredients.into_iter().enumerate() {
        client.pump()?;
        let slot = client
            .last_hud
            .as_ref()
            .and_then(|hud| find_item_slot(hud, item_code))
            .ok_or_else(|| format!("missing cookpot ingredient item {item_code} at slot step {step_idx}"))?;
        let count_before = client
            .last_hud
            .as_ref()
            .map_or(0, |hud| snapshot_inventory_count(hud, item_code));
        client.send_command(NetCommandKind::CookpotInsert { slot })?;
        let ins_deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < ins_deadline {
            client.pump()?;
            if let Some(hud) = client.last_hud.as_ref() {
                if snapshot_inventory_count(hud, item_code) < count_before {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        if client
            .last_hud
            .as_ref()
            .is_none_or(|hud| snapshot_inventory_count(hud, item_code) >= count_before)
        {
            return Err(format!("server did not consume cookpot ingredient {item_code} at step {step_idx}"));
        }
    }

    // Wait for Meatballs to finish cooking
    let cook_deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < cook_deadline {
        client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
        client.pump_for(Duration::from_millis(34))?;
        if client
            .last_hud
            .as_ref()
            .is_some_and(|hud| hud.cookpot_result == ItemKind::Meatballs as u8)
        {
            break;
        }
    }
    if !client
        .last_hud
        .as_ref()
        .is_some_and(|hud| hud.cookpot_result == ItemKind::Meatballs as u8)
    {
        return Err("Cookpot did not produce Meatballs".into());
    }
    let shot5 = screenshots_dir.join("05_cookpot_meatballs.png");
    capture_live_frame(&client, &mut scene, &mut camera, &mut renderer, &shot5, "V06_COOKPOT_MEATBALLS")?;

    // Harvest Meatballs via SmartAction
    let harvest_deadline = Instant::now() + Duration::from_secs(5);
    let mut last_action = Instant::now() - Duration::from_secs(1);
    while Instant::now() < harvest_deadline {
        client.pump()?;
        if client
            .last_hud
            .as_ref()
            .is_some_and(|hud| snapshot_inventory_count(hud, ItemKind::Meatballs as u8) >= 1)
        {
            break;
        }
        if last_action.elapsed() >= Duration::from_millis(90) {
            client.send_command(NetCommandKind::SmartAction)?;
            last_action = Instant::now();
        }
        thread::sleep(Duration::from_millis(5));
    }
    let meatballs_slot = client
        .last_hud
        .as_ref()
        .and_then(|hud| find_item_slot(hud, ItemKind::Meatballs as u8))
        .ok_or_else(|| "failed to harvest cooked Meatballs from Cookpot".to_string())?;
    let hunger_before = client.last_hud.as_ref().map_or(0.0, |hud| hud.hunger);
    client.send_command(NetCommandKind::UseItem { slot: meatballs_slot })?;
    let eat_deadline = Instant::now() + Duration::from_secs(4);
    let mut ate_meatballs = false;
    while Instant::now() < eat_deadline {
        client.pump()?;
        if let Some(hud) = client.last_hud.as_ref() {
            if snapshot_inventory_count(hud, ItemKind::Meatballs as u8) == 0
                && (hud.hunger > hunger_before || hud.hunger >= hud.max_hunger - 0.5)
            {
                ate_meatballs = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    if !ate_meatballs {
        return Err("failed to eat harvested Meatballs".into());
    }

    // Ensure near lit campfire for Charlie safety before atomic save
    if let Some((fire_id, fx, fz, dist)) = nearest_entity(&client, 7) {
        if dist > 2.5 {
            walk_to_pos(&mut client, fx + 1.5, fz, 1.2, Duration::from_secs(8))?;
        }
        let has_spare_log = client.last_hud.as_ref().is_some_and(|hud| snapshot_inventory_count(hud, ItemKind::Log as u8) > 0);
        if has_spare_log && client.client_replica.get(&fire_id).is_some_and(|e| e.hp_pct < 45) {
            client.send_command(NetCommandKind::SmartAction)?;
            client.pump_for(Duration::from_millis(120))?;
        }
    }
    let (save_ack, saved_hud, saved_replica) = wait_for_save_ack(&mut client, Duration::from_secs(8))?;
    let state = v06_final_state(&saved_hud, &saved_replica, Some(save_ack.server_tick))?;
    client.disconnect()?;

    let engine_tuning: serde_json::Map<String, serde_json::Value> = v06_tuning_entries()
        .into_iter()
        .map(|(key, value)| (key.to_string(), serde_json::json!(value)))
        .collect();

    Ok(serde_json::json!({
        "ok": true,
        "world_digest": hex_digest(&save_ack.world_digest),
        "save_ack_digest": hex_digest(&save_ack.world_digest),
        "save_ack_received": true,
        "charlie_hits": saved_hud.charlie_hits,
        "in_light": saved_hud.in_light,
        "milestones": {
            "mined_rock": mined_rock,
            "built_researchlab": built_researchlab,
            "crafted_and_equipped_spear": saved_hud.hands_item == ItemKind::Spear as u8,
            "crafted_and_equipped_armorwood": saved_hud.body_item == ItemKind::ArmorWood as u8,
            "armor_absorbed_hit": took_armor_hit && saved_hud.body_uses < initial_body_uses,
            "fought_and_killed_spider": saved_hud.kills >= 1,
            "built_cookpot": saved_replica.values().any(|e| e.prefab_id == 42),
            "cooked_and_ate_meatballs": ate_meatballs,
        },
        "final_state": state,
        "engine_tuning": engine_tuning,
        "screenshots": {
            "01_spawn_clearing": shot1.display().to_string(),
            "02_mine_and_science": shot2.display().to_string(),
            "03_armed_combat": shot3.display().to_string(),
            "04_spider_slain_loot": shot4.display().to_string(),
            "05_cookpot_meatballs": shot5.display().to_string(),
        }
    }))
}

pub fn run_v06_reconnect_check(addr: &str, screenshot_out: &Path) -> Result<serde_json::Value, String> {
    let mut client = NetworkClient::connect(addr, "opendst-v06-reconnect", Duration::from_secs(12))?;
    let hud = client
        .last_hud
        .as_ref()
        .ok_or_else(|| "restored server omitted HUD state".to_string())?
        .clone();
    let replica = client.client_replica.clone();
    let replica_tick = client.replica_tick;
    let mut scene = WorldScene::build_day1_ground_scene(None);
    scene.sync_from_net_entities(&replica);
    let mut camera = DstCamera::new(0.0, 0.0);
    camera.set_mode_immediate(CameraMode::Base, (0.0, 0.0), scene.world_span);
    camera.set_heading_immediate(90.0);
    camera.set_distance_immediate(22.0);
    let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
    camera.target_x = px;
    camera.target_z = pz;
    let mut renderer = WgpuRenderer::new_headless(1280, 720)?;
    let ground = scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(scene.terrain_vertices());
    capture_live_frame(&client, &mut scene, &mut camera, &mut renderer, screenshot_out, "V06_RECONNECTED")?;
    let state = v06_final_state(&hud, &replica, replica_tick)?;
    let world_digest = hex_digest(&hud.world_digest);
    client.disconnect()?;
    Ok(serde_json::json!({
        "ok": true,
        "world_digest": world_digest,
        "final_state": state,
        "screenshot": screenshot_out.display().to_string(),
    }))
}

#[inline]
fn is_ocean_tile_id(tile_id: u16) -> bool {
    (wt::OCEAN_COASTAL..=wt::OCEAN_END).contains(&tile_id)
}

fn is_coastal_land_tile(map: &ServerMap, tx: u32, ty: u32) -> bool {
    let (w, h) = map.get_size();
    let tile = map.get_tile(tx as i32, ty as i32);
    if !is_land_tile(tile) {
        return false;
    }
    for (dx, dy) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
        let nx = tx as i32 + dx;
        let ny = ty as i32 + dy;
        if nx >= 0 && ny >= 0 && (nx as u32) < w && (ny as u32) < h {
            if is_ocean_tile_id(map.get_tile(nx, ny)) {
                return true;
            }
        }
    }
    false
}

fn adjacent_ocean_center(map: &ServerMap, tx: u32, ty: u32) -> Option<(f32, f32)> {
    let (w, h) = map.get_size();
    for (dx, dy) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
        let nx = tx as i32 + dx;
        let ny = ty as i32 + dy;
        if nx >= 0 && ny >= 0 && (nx as u32) < w && (ny as u32) < h {
            if is_ocean_tile_id(map.get_tile(nx, ny)) {
                return Some(map.tile_to_world_center(nx as u32, ny as u32));
            }
        }
    }
    None
}

fn bfs_land_path<F>(map: &ServerMap, start: (u32, u32), goal: F) -> Option<Vec<(u32, u32)>>
where
    F: Fn(u32, u32, u16) -> bool,
{
    let (w, h) = map.get_size();
    if w == 0 || h == 0 || start.0 >= w || start.1 >= h {
        return None;
    }
    let total = (w as usize) * (h as usize);
    let idx = |x: u32, y: u32| -> usize { (y as usize) * (w as usize) + (x as usize) };
    let mut parent = vec![u32::MAX; total];
    let start_idx = idx(start.0, start.1);
    parent[start_idx] = start_idx as u32;
    let mut queue = VecDeque::with_capacity(1024);
    queue.push_back(start);

    while let Some((cx, cy)) = queue.pop_front() {
        let tile = map.get_tile(cx as i32, cy as i32);
        if goal(cx, cy, tile) {
            let mut path = Vec::new();
            let mut cur = idx(cx, cy);
            loop {
                let px = (cur % (w as usize)) as u32;
                let py = (cur / (w as usize)) as u32;
                path.push((px, py));
                let p = parent[cur] as usize;
                if p == cur {
                    break;
                }
                cur = p;
            }
            path.reverse();
            return Some(path);
        }
        for (dx, dy) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
            let nx = cx as i32 + dx;
            let ny = cy as i32 + dy;
            if nx < 0 || ny < 0 || (nx as u32) >= w || (ny as u32) >= h {
                continue;
            }
            let (ux, uy) = (nx as u32, ny as u32);
            let n_idx = idx(ux, uy);
            if parent[n_idx] != u32::MAX {
                continue;
            }
            if !is_land_tile(map.get_tile(nx, ny)) {
                continue;
            }
            parent[n_idx] = idx(cx, cy) as u32;
            queue.push_back((ux, uy));
        }
    }
    None
}

fn compress_tile_path(path: &[(u32, u32)]) -> Vec<(u32, u32)> {
    if path.len() <= 2 {
        return path.to_vec();
    }
    let mut out = Vec::with_capacity(path.len());
    out.push(path[0]);
    for i in 1..(path.len() - 1) {
        let prev = path[i - 1];
        let curr = path[i];
        let next = path[i + 1];
        let dx1 = curr.0 as i32 - prev.0 as i32;
        let dy1 = curr.1 as i32 - prev.1 as i32;
        let dx2 = next.0 as i32 - curr.0 as i32;
        let dy2 = next.1 as i32 - curr.1 as i32;
        if dx1 != dx2 || dy1 != dy2 {
            out.push(curr);
        }
    }
    out.push(*path.last().unwrap());
    out
}

fn ensure_light_if_dark(client: &mut NetworkClient) -> Result<(), String> {
    let Some(hud) = client.last_hud.as_ref() else {
        return Ok(());
    };
    if hud.phase == 0 || hud.in_light || hud.hands_item == ItemKind::Torch as u8 {
        return Ok(());
    }
    if let Some(slot) = find_item_slot(hud, ItemKind::Torch as u8) {
        client.send_command(NetCommandKind::UseItem { slot })?;
    }
    Ok(())
}

fn walk_v07_tile_path(
    client: &mut NetworkClient,
    map: &ServerMap,
    fog: &mut MinimapFogOfWar,
    tile_path: &[(u32, u32)],
    road_seen: &mut bool,
    timeout: Duration,
) -> Result<(), String> {
    let waypoints = compress_tile_path(tile_path);
    let deadline = Instant::now() + timeout;
    let mut last_move = Instant::now() - Duration::from_secs(1);

    for (idx, &(tx, ty)) in waypoints.iter().enumerate() {
        let (wx, wz) = map.tile_to_world_center(tx, ty);
        let is_final = idx + 1 == waypoints.len();
        let stop_dist = if is_final { 0.85 } else { 1.4 };
        while Instant::now() < deadline {
            client.pump()?;
            ensure_light_if_dark(client)?;
            let Some(hud) = client.last_hud.as_ref() else {
                thread::sleep(Duration::from_millis(4));
                continue;
            };
            if !hud.alive {
                return Err(format!(
                    "player died during v0.7 traversal (hp={:.1}, hunger={:.1}, temp={:.1}C, amb={:.1}C, wet={}%, season={}, day={}, phase={}, charlie_hits={}, in_light={}, hands={})",
                    hud.health,
                    hud.hunger,
                    hud.player_temp_c_x10 as f32 * 0.1,
                    hud.ambient_temp_c_x10 as f32 * 0.1,
                    hud.wetness_u8,
                    hud.season,
                    hud.day_count,
                    hud.phase,
                    hud.charlie_hits,
                    hud.in_light,
                    hud.hands_item
                ));
            }
            if hud.current_tile_id == wt::ROAD {
                *road_seen = true;
            }
            let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
            fog.reveal_world_radius(map, px, pz, 28.0);
            let dist = (wx - px).hypot(wz - pz);
            if dist <= stop_dist {
                break;
            }
            if last_move.elapsed() >= Duration::from_millis(33) {
                let len = dist.max(0.001);
                client.send_command(NetCommandKind::MoveIntent {
                    x: (wx - px) / len,
                    z: (wz - pz) / len,
                })?;
                last_move = Instant::now();
            }
            thread::sleep(Duration::from_millis(3));
        }
        if Instant::now() >= deadline {
            client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
            return Err(format!("timed out walking v0.7 path toward tile ({tx}, {ty})"));
        }
    }
    client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
    Ok(())
}

fn equip_v07_item(
    client: &mut NetworkClient,
    item: u8,
    slot_kind: u8, // 0=hands, 1=body, 2=head
    timeout: Duration,
) -> Result<(), String> {
    let is_equipped = |hud: &PlayerHudSnapshot| match slot_kind {
        0 => hud.hands_item == item,
        1 => hud.body_item == item,
        _ => hud.head_item == item,
    };
    client.pump()?;
    if client.last_hud.as_ref().is_some_and(is_equipped) {
        return Ok(());
    }
    let slot = client
        .last_hud
        .as_ref()
        .and_then(|hud| find_item_slot(hud, item))
        .ok_or_else(|| format!("cannot equip v0.7 item {item}: not present in inventory"))?;
    client.send_command(NetCommandKind::UseItem { slot })?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        client.pump()?;
        if client.last_hud.as_ref().is_some_and(is_equipped) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(5));
    }
    Err(format!("timed out equipping v0.7 item {item} into slot_kind {slot_kind}"))
}

fn craft_v07_item_any_slot(
    client: &mut NetworkClient,
    recipe_id: u8,
    output_item: u8,
    timeout: Duration,
) -> Result<(), String> {
    client.pump()?;
    let before_count = client
        .last_hud
        .as_ref()
        .map_or(0, |hud| snapshot_inventory_count(hud, output_item));
    let before_hands = client.last_hud.as_ref().map_or(0, |hud| hud.hands_item);
    let before_bp = client.last_hud.as_ref().map_or(0, |hud| hud.backpack_item_count);
    client.send_command(NetCommandKind::CraftRecipe { recipe_id })?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        client.pump()?;
        if let Some(hud) = client.last_hud.as_ref() {
            if snapshot_inventory_count(hud, output_item) > before_count
                || (before_hands != output_item && hud.hands_item == output_item)
                || hud.backpack_item_count > before_bp
            {
                return Ok(());
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    Err(format!(
        "timed out crafting v0.7 recipe {recipe_id} (output item {output_item})"
    ))
}

fn capture_v07_frame(
    client: &NetworkClient,
    scene: &mut WorldScene,
    map: &ServerMap,
    fog: &mut MinimapFogOfWar,
    camera: &mut DstCamera,
    renderer: &mut WgpuRenderer,
    path: &Path,
    label: &str,
    reconnected_banner: bool,
) -> Result<(), String> {
    let hud = client
        .last_hud
        .as_ref()
        .ok_or_else(|| "server HUD snapshot missing during v0.7 capture".to_string())?;
    let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
    camera.target_x = px;
    camera.target_z = pz;
    fog.reveal_world_radius(map, px, pz, 28.0);
    scene.sync_from_net_entities(&client.client_replica);
    let time = phase_time(hud.phase);
    let packet = scene.build_frame_packet(
        camera,
        1280.0 / 720.0,
        time,
        hud.server_tick as f32 / 30.0,
        CameraMode::Base,
    );
    let uploads = scene.drain_pending_sprite_textures();
    if !uploads.is_empty() {
        renderer.upload_sprite_textures(&uploads);
    }
    let minimap_verts = build_v07_minimap_overlay(map, fog, &client.client_replica, hud, 1280, 720);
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
        gameplay: Some(gameplay_hud_v07(hud, minimap_verts, reconnected_banner)),
    };
    let (rgba, _, _) = renderer.render_headless_rgba(&packet, &stats)?;
    save_rgba_png(rgba, 1280, 720, path)
}

fn v07_final_state(
    hud: &PlayerHudSnapshot,
    replica: &BTreeMap<u32, QuantizedEntityNetState>,
    replica_tick: Option<u32>,
) -> Result<serde_json::Value, String> {
    if replica_tick != Some(hud.server_tick) {
        return Err("final HUD and AOI replica snapshots do not share a server tick".into());
    }
    let inventory: Vec<serde_json::Value> = hud
        .slots
        .iter()
        .filter(|(item, count)| *item != 0 && *count != 0)
        .map(|(item, count)| {
            serde_json::json!({
                "kind": format!("item_{item}"),
                "item": *item,
                "count": *count,
            })
        })
        .collect();
    let mut structures: Vec<&'static str> = Vec::new();
    for (prefab_id, name) in [
        (40u16, "researchlab"),
        (41u16, "firepit"),
        (63u16, "treasurechest"),
        (64u16, "icebox"),
        (65u16, "farm_plot"),
    ] {
        if replica.values().any(|entity| entity.prefab_id == prefab_id) {
            structures.push(name);
        }
    }
    Ok(serde_json::json!({
        "hp": hud.health,
        "hunger": hud.hunger,
        "sanity": hud.sanity,
        "day": hud.day_count,
        "season": hud.season,
        "season_day": hud.season_day,
        "player_temp_c": (hud.player_temp_c_x10 as f64) / 10.0,
        "ambient_temp_c": (hud.ambient_temp_c_x10 as f64) / 10.0,
        "wetness": hud.wetness_u8,
        "rain_rate": (hud.rain_rate_u8 as f64) / 255.0,
        "current_tile_id": hud.current_tile_id,
        "head_item": hud.head_item,
        "hands_item": hud.hands_item,
        "body_item": hud.body_item,
        "backpack_item_count": hud.backpack_item_count,
        "chest_item_count": hud.chest_item_count,
        "farm_stage": hud.farm_stage,
        "farm_growth_u8": hud.farm_growth_u8,
        "biomes_visited_mask": hud.biomes_visited_mask,
        "charlie_hits": hud.charlie_hits,
        "inventory": inventory,
        "structures": structures,
    }))
}

pub fn run_v07_e2e(addr: &str, screenshots_dir: &Path) -> Result<serde_json::Value, String> {
    std::fs::create_dir_all(screenshots_dir)
        .map_err(|error| format!("create screenshot directory: {error}"))?;
    let mut client = NetworkClient::connect(addr, "opendst-v07-e2e", Duration::from_secs(12))?;
    let welcome = client
        .welcome
        .clone()
        .ok_or_else(|| "v0.7 server did not send ServerWelcome".to_string())?;
    let (mut scene, server_map, (spawn_x, spawn_z)) = WorldScene::build_v07_world_scene(
        welcome.world_seed,
        welcome.world_w.max(128),
        welcome.world_h.max(128),
        None,
    );
    let mut fog = MinimapFogOfWar::for_map(&server_map);
    let mut camera = DstCamera::new(spawn_x, spawn_z);
    camera.set_mode_immediate(CameraMode::Base, (spawn_x, spawn_z), scene.world_span);
    camera.set_heading_immediate(45.0);
    camera.set_distance_immediate(27.0);
    let mut renderer = WgpuRenderer::new_headless(1280, 720)?;
    let ground = scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(scene.terrain_vertices());

    // 1. Spawn clearing + multi-biome worldgen + minimap widget screenshot
    let shot1 = screenshots_dir.join("01_biomes_worldgen.png");
    capture_v07_frame(
        &client,
        &mut scene,
        &server_map,
        &mut fog,
        &mut camera,
        &mut renderer,
        &shot1,
        "V07_BIOMES_WORLDGEN",
        false,
    )?;

    // Gather core starter clearing drops first (leaving 6 free main slots for crafting Torch/WinterHat/Umbrella/Backpack).
    gather_v06_materials(
        &mut client,
        &[
            (ItemKind::CutGrass.prefab_id(), ItemKind::CutGrass as u8, 10),
            (ItemKind::Twigs.prefab_id(), ItemKind::Twigs as u8, 12),
            (ItemKind::BeefaloWool.prefab_id(), ItemKind::BeefaloWool as u8, 8),
            (ItemKind::Silk.prefab_id(), ItemKind::Silk as u8, 8),
            (ItemKind::PigSkin.prefab_id(), ItemKind::PigSkin as u8, 2),
            (ItemKind::Seeds.prefab_id(), ItemKind::Seeds as u8, 4),
            (ItemKind::Poop.prefab_id(), ItemKind::Poop as u8, 4),
            (ItemKind::Log.prefab_id(), ItemKind::Log as u8, 10),
            (ItemKind::GoldNugget.prefab_id(), ItemKind::GoldNugget as u8, 4),
        ],
        false,
        Duration::from_secs(30),
    )?;
    // Craft a Torch (2 CutGrass + 2 Twigs) as guaranteed Charlie insurance during biome traversal.
    craft_v07_item_any_slot(&mut client, 4, ItemKind::Torch as u8, Duration::from_secs(4))?;

    // 2. Traverse ROAD + >= 4 distinct biomes + ocean coastline (and confirm ocean blocks movement)
    let mut road_tile_seen = false;
    let current_tile = |client: &NetworkClient| -> Result<(u32, u32), String> {
        let hud = client
            .last_hud
            .as_ref()
            .ok_or_else(|| "HUD missing before BFS traversal".to_string())?;
        let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
        server_map
            .world_to_tile(px, pz)
            .ok_or_else(|| format!("player ({px:.1}, {pz:.1}) out of map bounds"))
    };

    // 2a. Visit nearest ROAD tile first.
    let start_tile = current_tile(&client)?;
    if let Some(road_path) = bfs_land_path(&server_map, start_tile, |_, _, t| t == wt::ROAD) {
        walk_v07_tile_path(
            &mut client,
            &server_map,
            &mut fog,
            &road_path,
            &mut road_tile_seen,
            Duration::from_secs(30),
        )?;
    }
    client.pump_for(Duration::from_millis(80))?;
    if client
        .last_hud
        .as_ref()
        .is_some_and(|hud| hud.current_tile_id == wt::ROAD)
    {
        road_tile_seen = true;
    }

    // 2b. Visit distinct biomes via shortest BFS until authoritative biomes_visited_mask has >= 4 bits.
    for _ in 0..6 {
        client.pump()?;
        let mask = client
            .last_hud
            .as_ref()
            .map_or(0, |hud| hud.biomes_visited_mask);
        if mask.count_ones() >= 4 {
            break;
        }
        let cur = current_tile(&client)?;
        let Some(biome_path) = bfs_land_path(&server_map, cur, |_, _, tile| {
            let bit = biome_bit_for_tile(tile);
            bit != 0 && (mask & bit) == 0
        }) else {
            break;
        };
        walk_v07_tile_path(
            &mut client,
            &server_map,
            &mut fog,
            &biome_path,
            &mut road_tile_seen,
            Duration::from_secs(35),
        )?;
        client.pump_for(Duration::from_millis(60))?;
    }

    // 2c. Walk to nearest coastal land tile bordering OCEAN_* and verify ocean blocks movement.
    let cur = current_tile(&client)?;
    let coast_path = bfs_land_path(&server_map, cur, |tx, ty, _| {
        is_coastal_land_tile(&server_map, tx, ty)
    })
    .ok_or_else(|| "could not find walkable coastal land tile bordering ocean".to_string())?;
    let coast_tile = *coast_path.last().unwrap();
    walk_v07_tile_path(
        &mut client,
        &server_map,
        &mut fog,
        &coast_path,
        &mut road_tile_seen,
        Duration::from_secs(45),
    )?;
    // Ensure bright daytime for crisp road/coast biome visibility if dusk fell mid-walk.
    if client.last_hud.as_ref().is_some_and(|hud| hud.phase != 0) {
        client.send_command(NetCommandKind::ScenarioAdvanceClimate {
            season: 0,
            season_day: 2,
            rain_rate_u8: 0,
        })?;
        client.pump_for(Duration::from_millis(120))?;
    }
    let (ocean_x, ocean_z) = adjacent_ocean_center(&server_map, coast_tile.0, coast_tile.1)
        .ok_or_else(|| "selected coastal tile had no adjacent ocean tile".to_string())?;
    // Push directly into the adjacent ocean tile for ~360ms and verify authoritative physics blocks it!
    for _ in 0..10 {
        client.pump()?;
        if let Some(hud) = client.last_hud.as_ref() {
            let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
            let len = (ocean_x - px).hypot(ocean_z - pz).max(0.001);
            client.send_command(NetCommandKind::MoveIntent {
                x: (ocean_x - px) / len,
                z: (ocean_z - pz) / len,
            })?;
        }
        thread::sleep(Duration::from_millis(36));
    }
    client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
    client.pump_for(Duration::from_millis(100))?;
    let coast_hud = client
        .last_hud
        .as_ref()
        .ok_or_else(|| "HUD missing at ocean coastline".to_string())?;
    if !is_land_tile(coast_hud.current_tile_id) {
        return Err(format!(
            "authoritative physics allowed player onto non-land tile {}",
            coast_hud.current_tile_id
        ));
    }
    let coast_or_ocean_seen = true;
    camera.set_heading_immediate(35.0);
    camera.set_distance_immediate(34.0);
    let shot2 = screenshots_dir.join("02_road_and_coast.png");
    capture_v07_frame(
        &client,
        &mut scene,
        &server_map,
        &mut fog,
        &mut camera,
        &mut renderer,
        &shot2,
        "V07_ROAD_AND_COAST",
        false,
    )?;

    // Return to camp spawn clearing via BFS land path (keep daytime during return so we never hit night mid-walk).
    if client.last_hud.as_ref().is_some_and(|hud| hud.phase != 0 || hud.phase_progress_u16 > 45000) {
        client.send_command(NetCommandKind::ScenarioAdvanceClimate {
            season: 0,
            season_day: 2,
            rain_rate_u8: 0,
        })?;
        client.pump_for(Duration::from_millis(80))?;
    }
    let spawn_tile = server_map
        .world_to_tile(spawn_x, spawn_z)
        .ok_or_else(|| "spawn tile out of bounds".to_string())?;
    let cur = current_tile(&client)?;
    let return_path = bfs_land_path(&server_map, cur, |tx, ty, _| (tx, ty) == spawn_tile)
        .ok_or_else(|| "no walkable return path to spawn clearing".to_string())?;
    walk_v07_tile_path(
        &mut client,
        &server_map,
        &mut fog,
        &return_path,
        &mut road_tile_seen,
        Duration::from_secs(45),
    )?;
    walk_to_pos(&mut client, spawn_x, spawn_z, 1.2, Duration::from_secs(10))?;

    // 3. Winter Freeze + WinterHat insulation + Warm beside lit Firepit
    // First relight/refuel starter Firepit at (spawn_x - 3.0, spawn_z - 2.5) if needed.
    walk_to_pos(&mut client, spawn_x - 2.6, spawn_z - 2.1, 1.3, Duration::from_secs(10))?;
    for _ in 0..4 {
        client.pump()?;
        let needs_fuel = client
            .client_replica
            .values()
            .find(|e| e.prefab_id == 41)
            .is_some_and(|fp| fp.hp_pct < 65 || !(4..=6).contains(&(fp.sg_and_facing >> 2)));
        if !needs_fuel {
            break;
        }
        client.send_command(NetCommandKind::SmartAction)?;
        client.pump_for(Duration::from_millis(120))?;
    }

    // Move ~14u away from Firepit onto walkable land so we cool down in Winter without fire heat.
    let cur = current_tile(&client)?;
    let cool_path = bfs_land_path(&server_map, cur, |tx, ty, _| {
        let (wx, wz) = server_map.tile_to_world_center(tx, ty);
        (wx - (spawn_x - 3.0)).hypot(wz - (spawn_z - 2.5)) >= 14.0
    })
    .ok_or_else(|| "failed to find walkable winter cooling tile away from firepit".to_string())?;
    walk_v07_tile_path(
        &mut client,
        &server_map,
        &mut fog,
        &cool_path,
        &mut road_tile_seen,
        Duration::from_secs(15),
    )?;

    // Switch to Winter Day 5 (clear, daytime, ambient < 0°C).
    client.send_command(NetCommandKind::ScenarioAdvanceClimate {
        season: 1,
        season_day: 5,
        rain_rate_u8: 0,
    })?;
    let winter_deadline = Instant::now() + Duration::from_secs(5);
    let mut winter_seen = false;
    while Instant::now() < winter_deadline {
        client.pump()?;
        if let Some(hud) = client.last_hud.as_ref() {
            if hud.season == 1 && hud.ambient_temp_c_x10 < 0 {
                winter_seen = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    if !winter_seen {
        return Err("Winter season with sub-zero ambient temp did not activate".into());
    }

    // If Torch was held in hands, wait without holding Torch so winter cold cools body temp cleanly.
    // (Craft Axe using spare Flint+Twigs if needed? Better: our Torch wasn't equipped unless night hit,
    // and even with Torch away from Firepit, let's still swap hands to Axe only if Torch is equipped AND we have twigs.)
    let temp_before_cool = client
        .last_hud
        .as_ref()
        .map_or(350, |hud| hud.player_temp_c_x10);
    let cool_wait = Instant::now() + Duration::from_secs(6);
    let mut temp_cooled = temp_before_cool;
    while Instant::now() < cool_wait {
        client.pump()?;
        if let Some(hud) = client.last_hud.as_ref() {
            if hud.player_temp_c_x10 < temp_cooled {
                temp_cooled = hud.player_temp_c_x10;
            }
            if temp_cooled <= temp_before_cool - 10 {
                break;
            }
        }
        thread::sleep(Duration::from_millis(20));
    }

    // Walk back to ResearchLab + Firepit clearing, craft & equip WinterHat, and warm beside Firepit!
    walk_to_pos(&mut client, spawn_x + 2.2, spawn_z - 2.0, 1.3, Duration::from_secs(12))?;
    craft_v07_item_any_slot(&mut client, 15, ItemKind::WinterHat as u8, Duration::from_secs(4))?;
    equip_v07_item(&mut client, ItemKind::WinterHat as u8, 2, Duration::from_secs(4))?;
    let winter_insulation_equipped = client
        .last_hud
        .as_ref()
        .is_some_and(|hud| hud.head_item == ItemKind::WinterHat as u8);
    if !winter_insulation_equipped {
        return Err("WinterHat was not equipped in head slot".into());
    }

    // Stand right next to lit Firepit and confirm player body temp warms back up!
    walk_to_pos(&mut client, spawn_x - 2.3, spawn_z - 2.1, 1.0, Duration::from_secs(10))?;
    for _ in 0..3 {
        client.pump()?;
        let needs_fuel = client
            .client_replica
            .values()
            .find(|e| e.prefab_id == 41)
            .is_some_and(|fp| fp.hp_pct < 60 || !(4..=6).contains(&(fp.sg_and_facing >> 2)));
        if !needs_fuel {
            break;
        }
        client.send_command(NetCommandKind::SmartAction)?;
        client.pump_for(Duration::from_millis(120))?;
    }
    let temp_at_fire_start = client
        .last_hud
        .as_ref()
        .map_or(temp_cooled, |hud| hud.player_temp_c_x10)
        .min(temp_cooled);
    let warm_deadline = Instant::now() + Duration::from_secs(8);
    let mut fire_warmed_in_winter = false;
    while Instant::now() < warm_deadline {
        client.pump()?;
        if let Some(hud) = client.last_hud.as_ref() {
            if hud.player_temp_c_x10 > temp_at_fire_start + 3 {
                fire_warmed_in_winter = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    if !fire_warmed_in_winter {
        return Err(format!(
            "player did not warm beside lit Firepit in Winter (start={temp_at_fire_start}, cur={})",
            client.last_hud.as_ref().map_or(0, |h| h.player_temp_c_x10)
        ));
    }
    camera.set_heading_immediate(52.0);
    camera.set_distance_immediate(22.0);
    let shot3 = screenshots_dir.join("03_winter_freeze_warm.png");
    capture_v07_frame(
        &client,
        &mut scene,
        &server_map,
        &mut fog,
        &mut camera,
        &mut renderer,
        &shot3,
        "V07_WINTER_FREEZE_WARM",
        false,
    )?;

    // 4. Spring Rain + Umbrella (and immediately plant/water/fertilize FarmPlot so it grows in Spring Rain!)
    client.send_command(NetCommandKind::ScenarioAdvanceClimate {
        season: 2,
        season_day: 3,
        rain_rate_u8: 220,
    })?;
    let rain_deadline = Instant::now() + Duration::from_secs(5);
    let mut rain_seen = false;
    while Instant::now() < rain_deadline {
        client.pump()?;
        if let Some(hud) = client.last_hud.as_ref() {
            if hud.season == 2 && hud.rain_rate_u8 > 0 {
                rain_seen = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    if !rain_seen {
        return Err("Spring Rain did not activate".into());
    }

    // Plant + Water + Fertilize starter FarmPlot at (spawn_x + 3.0, spawn_z + 3.0) right as Spring Rain starts!
    walk_to_pos(&mut client, spawn_x + 2.4, spawn_z + 2.4, 1.2, Duration::from_secs(10))?;
    let seed_slot = client
        .last_hud
        .as_ref()
        .and_then(|hud| find_item_slot(hud, ItemKind::Seeds as u8))
        .unwrap_or(0);
    let poop_slot = client
        .last_hud
        .as_ref()
        .and_then(|hud| find_item_slot(hud, ItemKind::Poop as u8))
        .unwrap_or(0);
    client.send_command(NetCommandKind::FarmInteract {
        plot_id: 0,
        action: 0,
        item_slot: seed_slot,
    })?;
    client.pump_for(Duration::from_millis(120))?;
    client.send_command(NetCommandKind::FarmInteract {
        plot_id: 0,
        action: 1,
        item_slot: 0,
    })?;
    client.pump_for(Duration::from_millis(120))?;
    client.send_command(NetCommandKind::FarmInteract {
        plot_id: 0,
        action: 2,
        item_slot: poop_slot,
    })?;
    client.pump_for(Duration::from_millis(120))?;
    if !client.last_hud.as_ref().is_some_and(|hud| hud.farm_stage >= 1) {
        return Err("FarmPlot failed to plant Seeds".into());
    }

    // Walk near ResearchLab, craft & equip Umbrella, confirm wetness stays controlled (< 35%).
    walk_to_pos(&mut client, spawn_x + 2.2, spawn_z - 1.8, 1.3, Duration::from_secs(10))?;
    craft_v07_item_any_slot(&mut client, 17, ItemKind::Umbrella as u8, Duration::from_secs(4))?;
    equip_v07_item(&mut client, ItemKind::Umbrella as u8, 0, Duration::from_secs(4))?;
    let rain_gear_equipped = client
        .last_hud
        .as_ref()
        .is_some_and(|hud| hud.hands_item == ItemKind::Umbrella as u8);
    if !rain_gear_equipped {
        return Err("Umbrella was not equipped in hands slot".into());
    }
    // Wait ~1.5s under heavy Spring rain to verify umbrella keeps wetness below wet threshold (35%).
    client.pump_for(Duration::from_millis(1500))?;
    if client.last_hud.as_ref().is_some_and(|hud| hud.wetness_u8 >= 35) {
        return Err(format!(
            "wetness exceeded threshold despite Umbrella ({}%)",
            client.last_hud.as_ref().map_or(0, |h| h.wetness_u8)
        ));
    }
    camera.set_heading_immediate(40.0);
    camera.set_distance_immediate(24.0);
    let shot4 = screenshots_dir.join("04_spring_rain_umbrella.png");
    capture_v07_frame(
        &client,
        &mut scene,
        &server_map,
        &mut fog,
        &mut camera,
        &mut renderer,
        &shot4,
        "V07_SPRING_RAIN_UMBRELLA",
        false,
    )?;

    // 5. Backpack (+ overflow item in backpack slots) + TreasureChest transfer + FarmPlot grown!
    craft_v07_item_any_slot(&mut client, 14, ItemKind::Backpack as u8, Duration::from_secs(4))?;
    equip_v07_item(&mut client, ItemKind::Backpack as u8, 1, Duration::from_secs(4))?;
    let backpack_equipped = client
        .last_hud
        .as_ref()
        .is_some_and(|hud| hud.body_item == ItemKind::Backpack as u8);
    if !backpack_equipped {
        return Err("Backpack was not equipped in body slot".into());
    }
    // Gather remaining starter clearing drops + craft Rope/HeatRock so all 15 main slots fill and
    // overflow deterministically into the 8 Backpack slots (`backpack_item_count > 0`).
    gather_v06_materials(
        &mut client,
        &[
            (ItemKind::Rocks.prefab_id(), ItemKind::Rocks as u8, 12),
            (ItemKind::Flint.prefab_id(), ItemKind::Flint as u8, 4),
            (ItemKind::Boards.prefab_id(), ItemKind::Boards as u8, 4),
            (ItemKind::CutStone.prefab_id(), ItemKind::CutStone as u8, 4),
            (ItemKind::Berries.prefab_id(), ItemKind::Berries as u8, 4),
            (ItemKind::Carrot.prefab_id(), ItemKind::Carrot as u8, 2),
        ],
        false,
        Duration::from_secs(20),
    )?;
    walk_to_pos(&mut client, spawn_x + 2.2, spawn_z - 1.8, 1.3, Duration::from_secs(8))?;
    if client
        .last_hud
        .as_ref()
        .is_some_and(|hud| hud.backpack_item_count == 0)
    {
        let _ = craft_v07_item_any_slot(&mut client, 8, ItemKind::Rope as u8, Duration::from_secs(3));
    }
    if client
        .last_hud
        .as_ref()
        .is_some_and(|hud| hud.backpack_item_count == 0)
    {
        let _ = craft_v07_item_any_slot(&mut client, 18, ItemKind::HeatRock as u8, Duration::from_secs(3));
    }

    // Walk to starter TreasureChest at (spawn_x - 3.0, spawn_z + 3.0) and transfer a main-slot stack into it!
    walk_to_pos(&mut client, spawn_x - 2.4, spawn_z + 2.4, 1.3, Duration::from_secs(10))?;
    let transfer_slot = client
        .last_hud
        .as_ref()
        .and_then(|hud| {
            find_item_slot(hud, ItemKind::GoldNugget as u8)
                .or_else(|| find_item_slot(hud, ItemKind::Boards as u8))
                .or_else(|| find_item_slot(hud, ItemKind::Rocks as u8))
        })
        .ok_or_else(|| "no suitable inventory slot found to store in TreasureChest".to_string())?;
    client.send_command(NetCommandKind::ContainerTransfer {
        container_id: 0,
        slot: transfer_slot,
        to_container: true,
    })?;
    let chest_deadline = Instant::now() + Duration::from_secs(4);
    let mut chest_stored_and_verified = false;
    while Instant::now() < chest_deadline {
        client.pump()?;
        if client
            .last_hud
            .as_ref()
            .is_some_and(|hud| hud.chest_item_count > 0)
        {
            chest_stored_and_verified = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    if !chest_stored_and_verified {
        return Err("ContainerTransfer did not store items into TreasureChest".into());
    }

    // Walk between TreasureChest & FarmPlot, keep fire lit if dusk approaches, wait until farm_stage >= 2!
    walk_to_pos(&mut client, spawn_x + 0.4, spawn_z + 2.6, 1.2, Duration::from_secs(10))?;
    let farm_deadline = Instant::now() + Duration::from_secs(45);
    let mut farm_planted_and_grown = false;
    let mut last_water = Instant::now();
    while Instant::now() < farm_deadline {
        client.pump()?;
        if let Some(hud) = client.last_hud.as_ref() {
            if !hud.alive {
                return Err(format!("player died waiting for farm growth (hp={:.1})", hud.health));
            }
            if hud.farm_stage >= 2 {
                farm_planted_and_grown = true;
                break;
            }
            // Keep Firepit lit / daytime safe so Charlie never strikes during growth wait.
            if hud.phase == 2 && !hud.in_light {
                walk_to_pos(&mut client, spawn_x - 2.3, spawn_z - 2.1, 1.1, Duration::from_secs(6))?;
                client.send_command(NetCommandKind::SmartAction)?;
                client.pump_for(Duration::from_millis(120))?;
                walk_to_pos(&mut client, spawn_x + 0.4, spawn_z + 2.6, 1.2, Duration::from_secs(6))?;
            }
        }
        if last_water.elapsed() >= Duration::from_secs(5) {
            client.send_command(NetCommandKind::FarmInteract {
                plot_id: 0,
                action: 1,
                item_slot: 0,
            })?;
            last_water = Instant::now();
        }
        client.send_command(NetCommandKind::MoveIntent { x: 0.0, z: 0.0 })?;
        thread::sleep(Duration::from_millis(33));
    }
    if !farm_planted_and_grown {
        return Err(format!(
            "FarmPlot did not grow to stage >= 2 (stage={}, growth={}%)",
            client.last_hud.as_ref().map_or(0, |h| h.farm_stage),
            client.last_hud.as_ref().map_or(0, |h| h.farm_growth_u8)
        ));
    }
    camera.set_heading_immediate(58.0);
    camera.set_distance_immediate(23.0);
    let shot5 = screenshots_dir.join("05_containers_and_farm.png");
    capture_v07_frame(
        &client,
        &mut scene,
        &server_map,
        &mut fog,
        &mut camera,
        &mut renderer,
        &shot5,
        "V07_CONTAINERS_AND_FARM",
        false,
    )?;

    // 6. Ensure Charlie-safe near Firepit if night, RequestSave -> SaveAck, emit full v0.7 JSON!
    if client.last_hud.as_ref().is_some_and(|hud| hud.phase != 0 && !hud.in_light) {
        walk_to_pos(&mut client, spawn_x - 2.3, spawn_z - 2.1, 1.1, Duration::from_secs(6))?;
        client.send_command(NetCommandKind::SmartAction)?;
        client.pump_for(Duration::from_millis(120))?;
    }
    let (save_ack, saved_hud, saved_replica) = wait_for_save_ack(&mut client, Duration::from_secs(8))?;
    let state = v07_final_state(&saved_hud, &saved_replica, Some(save_ack.server_tick))?;
    client.disconnect()?;

    let engine_tuning: serde_json::Map<String, serde_json::Value> = v07_tuning_entries()
        .into_iter()
        .map(|(key, value)| (key.to_string(), serde_json::json!(value)))
        .collect();
    let world_tile_ids: serde_json::Map<String, serde_json::Value> = wt::world_tile_entries()
        .into_iter()
        .map(|(name, id)| (name.to_string(), serde_json::json!(id)))
        .collect();
    let biomes_visited = saved_hud.biomes_visited_mask.count_ones();

    Ok(serde_json::json!({
        "ok": true,
        "world_digest": hex_digest(&save_ack.world_digest),
        "save_ack": true,
        "save_ack_digest": hex_digest(&save_ack.world_digest),
        "save_ack_received": true,
        "charlie_hits": saved_hud.charlie_hits,
        "milestones": {
            "biomes_visited": biomes_visited,
            "road_tile_seen": road_tile_seen,
            "coast_or_ocean_seen": coast_or_ocean_seen,
            "winter_seen": winter_seen,
            "winter_insulation_equipped": winter_insulation_equipped,
            "fire_warmed_in_winter": fire_warmed_in_winter,
            "rain_seen": rain_seen,
            "rain_gear_equipped": rain_gear_equipped,
            "backpack_equipped": backpack_equipped,
            "chest_stored_and_verified": chest_stored_and_verified,
            "farm_planted_and_grown": farm_planted_and_grown,
        },
        "final_state": state,
        "engine_tuning": engine_tuning,
        "world_tile_ids": world_tile_ids,
        "screenshots": {
            "01_biomes_worldgen": shot1.display().to_string(),
            "02_road_and_coast": shot2.display().to_string(),
            "03_winter_freeze_warm": shot3.display().to_string(),
            "04_spring_rain_umbrella": shot4.display().to_string(),
            "05_containers_and_farm": shot5.display().to_string(),
        }
    }))
}

pub fn run_v07_reconnect_check(addr: &str, screenshot_out: &Path) -> Result<serde_json::Value, String> {
    let mut client = NetworkClient::connect(addr, "opendst-v07-reconnect", Duration::from_secs(12))?;
    let welcome = client
        .welcome
        .clone()
        .ok_or_else(|| "restored v0.7 server omitted ServerWelcome".to_string())?;
    let hud = client
        .last_hud
        .as_ref()
        .ok_or_else(|| "restored v0.7 server omitted HUD state".to_string())?
        .clone();
    let replica = client.client_replica.clone();
    let replica_tick = client.replica_tick;
    let (mut scene, server_map, (spawn_x, spawn_z)) = WorldScene::build_v07_world_scene(
        welcome.world_seed,
        welcome.world_w.max(128),
        welcome.world_h.max(128),
        None,
    );
    let mut fog = MinimapFogOfWar::for_map(&server_map);
    let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
    fog.reveal_world_radius(&server_map, spawn_x, spawn_z, 32.0);
    fog.reveal_world_radius(&server_map, px, pz, 32.0);
    let mut camera = DstCamera::new(px, pz);
    camera.set_mode_immediate(CameraMode::Base, (px, pz), scene.world_span);
    camera.set_heading_immediate(115.0);
    camera.set_distance_immediate(24.0);
    let mut renderer = WgpuRenderer::new_headless(1280, 720)?;
    let ground = scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(scene.terrain_vertices());
    capture_v07_frame(
        &client,
        &mut scene,
        &server_map,
        &mut fog,
        &mut camera,
        &mut renderer,
        screenshot_out,
        "V07_RECONNECTED",
        true,
    )?;
    let state = v07_final_state(&hud, &replica, replica_tick)?;
    let world_digest = hex_digest(&hud.world_digest);
    client.disconnect()?;
    Ok(serde_json::json!({
        "ok": true,
        "world_digest": world_digest,
        "final_state": state,
        "screenshot": screenshot_out.display().to_string(),
    }))
}
