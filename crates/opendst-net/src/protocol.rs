//! OpenDST compact UDP protocol frames with a CRC32-protected 16-byte header.

use crc32fast::Hasher;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const PROTO_MAGIC: [u8; 4] = *b"ODST";
pub const PROTO_VERSION: u8 = 1;
pub const HEADER_SIZE: usize = 16;
pub const MAX_UDP_PACKET: usize = 1400;
pub const MAX_AOI_ENTITIES_PER_SNAPSHOT: usize = 96;
pub const ENTITY_NET_SIZE: usize = 12;

pub const FLAG_SMART_ACTION: u8 = 1 << 0;
pub const FLAG_ATTACK: u8 = 1 << 1;
pub const FLAG_USE_SLOT: u8 = 1 << 2;

#[derive(Debug, Error)]
pub enum NetError {
    #[error("网络 IO 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("数据包过短: {0}")]
    PacketTooShort(usize),
    #[error("数据包超过 MTU ({0} > {MAX_UDP_PACKET})")]
    PacketTooLarge(usize),
    #[error("非法协议头 Magic")]
    BadMagic,
    #[error("不支持的协议版本: {0}")]
    BadVersion(u8),
    #[error("未知包类型: {0}")]
    UnknownPacketKind(u8),
    #[error("CRC32 校验失败 (got={got:#010x}, want={want:#010x})")]
    CrcMismatch { got: u32, want: u32 },
    #[error("载荷格式错误: {0}")]
    BadPayload(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum PacketKind {
    ClientHello = 1,
    ServerWelcome = 2,
    // 3 is intentionally unassigned/reserved in OpenDST v0.4.
    ClientInput = 4,
    AoiDeltaSnapshot = 5,
    Ping = 6,
    Pong = 7,
    ClientReconnect = 8,
    ServerReconnectAck = 9,
    ClientCommand = 10,
    AoiEntityDelta = 11,
    Disconnect = 12,
    PlayerHudSnapshot = 13,
    SaveAck = 14,
    RaidStatusSnapshot = 15,
    ShardRedirect = 16,
    ClientShardJoin = 17,
    ShardTransferAck = 18,
    CaveStatusSnapshot = 19,
    V10ParitySnapshot = 20,
    Phase2WorldSnapshot = 21,
}

impl PacketKind {
    pub fn from_u8(v: u8) -> Result<Self, NetError> {
        match v {
            1 => Ok(Self::ClientHello),
            2 => Ok(Self::ServerWelcome),
            4 => Ok(Self::ClientInput),
            5 => Ok(Self::AoiDeltaSnapshot),
            6 => Ok(Self::Ping),
            7 => Ok(Self::Pong),
            8 => Ok(Self::ClientReconnect),
            9 => Ok(Self::ServerReconnectAck),
            10 => Ok(Self::ClientCommand),
            11 => Ok(Self::AoiEntityDelta),
            12 => Ok(Self::Disconnect),
            13 => Ok(Self::PlayerHudSnapshot),
            14 => Ok(Self::SaveAck),
            15 => Ok(Self::RaidStatusSnapshot),
            16 => Ok(Self::ShardRedirect),
            17 => Ok(Self::ClientShardJoin),
            18 => Ok(Self::ShardTransferAck),
            19 => Ok(Self::CaveStatusSnapshot),
            20 => Ok(Self::V10ParitySnapshot),
            21 => Ok(Self::Phase2WorldSnapshot),
            other => Err(NetError::UnknownPacketKind(other)),
        }
    }
}

/// 严格 16 字节帧头：`magic(4) + ver(1) + kind(1) + seq(2) + tick(4) + crc32(4)`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketHeader {
    pub version: u8,
    pub kind: PacketKind,
    pub seq: u16,
    pub tick: u32,
    pub crc32: u32,
}

/// 严格 12 字节量化实体状态：`entity_id(4) + x_q16(2) + z_q16(2) + prefab_id(2) + sg_and_facing(1) + hp_pct(1)`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QuantizedEntityNetState {
    pub entity_id: u32,
    pub x_q16: i16,
    pub z_q16: i16,
    pub prefab_id: u16,
    pub sg_and_facing: u8,
    pub hp_pct: u8,
}

impl QuantizedEntityNetState {
    pub fn from_world_pos(x: f32, z: f32) -> (i16, i16) {
        let xq = (x * 16.0).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        let zq = (z * 16.0).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        (xq, zq)
    }

    pub fn to_world_pos(xq: i16, zq: i16) -> (f32, f32) {
        (xq as f32 / 16.0, zq as f32 / 16.0)
    }

    pub fn pack_sg_facing(sg_state: u8, facing_rad: f32) -> u8 {
        let sg = (sg_state & 0x0F) << 4;
        let norm = facing_rad.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
        let dir = ((norm * 16.0).round() as u8) & 0x0F;
        sg | dir
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.entity_id.to_le_bytes());
        out.extend_from_slice(&self.x_q16.to_le_bytes());
        out.extend_from_slice(&self.z_q16.to_le_bytes());
        out.extend_from_slice(&self.prefab_id.to_le_bytes());
        out.push(self.sg_and_facing);
        out.push(self.hp_pct);
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() < ENTITY_NET_SIZE {
            return Err(NetError::BadPayload("entity net state truncated".into()));
        }
        Ok(Self {
            entity_id: u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            x_q16: i16::from_le_bytes([data[4], data[5]]),
            z_q16: i16::from_le_bytes([data[6], data[7]]),
            prefab_id: u16::from_le_bytes([data[8], data[9]]),
            sg_and_facing: data[10],
            hp_pct: data[11],
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHello {
    pub name: String,
}

impl ClientHello {
    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = self.name.as_bytes().to_vec();
        bytes.truncate(64);
        let mut out = Vec::with_capacity(1 + bytes.len());
        out.push(bytes.len() as u8);
        out.extend_from_slice(&bytes);
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.is_empty() {
            return Err(NetError::BadPayload("empty ClientHello".into()));
        }
        let len = data[0] as usize;
        if data.len() < 1 + len {
            return Err(NetError::BadPayload("truncated ClientHello".into()));
        }
        let name = String::from_utf8_lossy(&data[1..1 + len]).into_owned();
        Ok(Self { name })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerWelcome {
    pub client_id: u32,
    pub player_slot: u32,
    pub world_seed: u64,
    pub world_w: u32,
    pub world_h: u32,
}

impl ServerWelcome {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(24);
        out.extend_from_slice(&self.client_id.to_le_bytes());
        out.extend_from_slice(&self.player_slot.to_le_bytes());
        out.extend_from_slice(&self.world_seed.to_le_bytes());
        out.extend_from_slice(&self.world_w.to_le_bytes());
        out.extend_from_slice(&self.world_h.to_le_bytes());
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() < 24 {
            return Err(NetError::BadPayload("truncated ServerWelcome".into()));
        }
        Ok(Self {
            client_id: u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            player_slot: u32::from_le_bytes([data[4], data[5], data[6], data[7]]),
            world_seed: u64::from_le_bytes([
                data[8], data[9], data[10], data[11], data[12], data[13], data[14], data[15],
            ]),
            world_w: u32::from_le_bytes([data[16], data[17], data[18], data[19]]),
            world_h: u32::from_le_bytes([data[20], data[21], data[22], data[23]]),
        })
    }
}

const PLAYER_HUD_SNAPSHOT_SIZE: usize = 153;

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerHudSnapshot {
    pub server_tick: u32,
    pub player_entity_id: u32,
    pub player_x_q16: i16,
    pub player_z_q16: i16,
    pub health: f32,
    pub max_health: f32,
    pub hunger: f32,
    pub max_hunger: f32,
    pub sanity: f32,
    pub max_sanity: f32,
    pub day_count: u32,
    pub phase: u8,
    pub phase_progress_u16: u16,
    pub charlie_warning: bool,
    pub in_light: bool,
    pub alive: bool,
    pub hands_item: u8,
    pub hands_uses: u16,
    pub body_item: u8,
    pub body_uses: u16,
    pub tech_tier: u8,
    pub charlie_hits: u16,
    pub craftable_mask: u16,
    pub prototyped_mask: u16,
    pub prompt_kind: u8,
    pub prompt_target_id: u32,
    pub slots: [(u8, u16); 15],
    pub cookpot_slots: [u8; 4],
    pub cookpot_progress_u8: u8,
    pub cookpot_result: u8,
    pub kills: u16,
    pub world_digest: [u8; 16],
    // Stage 3 (v0.7) fields:
    pub season: u8,
    pub season_day: u16,
    pub ambient_temp_c_x10: i16,
    pub player_temp_c_x10: i16,
    pub wetness_u8: u8,
    pub rain_rate_u8: u8,
    pub current_tile_id: u16,
    pub head_item: u8,
    pub head_uses: u16,
    pub backpack_item_count: u8,
    pub chest_item_count: u8,
    pub farm_stage: u8,
    pub farm_growth_u8: u8,
    pub biomes_visited_mask: u16,
}

impl PlayerHudSnapshot {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(PLAYER_HUD_SNAPSHOT_SIZE);
        out.extend_from_slice(&self.server_tick.to_le_bytes());
        out.extend_from_slice(&self.player_entity_id.to_le_bytes());
        out.extend_from_slice(&self.player_x_q16.to_le_bytes());
        out.extend_from_slice(&self.player_z_q16.to_le_bytes());
        out.extend_from_slice(&self.health.to_le_bytes());
        out.extend_from_slice(&self.max_health.to_le_bytes());
        out.extend_from_slice(&self.hunger.to_le_bytes());
        out.extend_from_slice(&self.max_hunger.to_le_bytes());
        out.extend_from_slice(&self.sanity.to_le_bytes());
        out.extend_from_slice(&self.max_sanity.to_le_bytes());
        out.extend_from_slice(&self.day_count.to_le_bytes());
        out.push(self.phase);
        out.extend_from_slice(&self.phase_progress_u16.to_le_bytes());
        out.push(u8::from(self.charlie_warning));
        out.push(u8::from(self.in_light));
        out.push(u8::from(self.alive));
        out.push(self.hands_item);
        out.extend_from_slice(&self.hands_uses.to_le_bytes());
        out.push(self.body_item);
        out.extend_from_slice(&self.body_uses.to_le_bytes());
        out.push(self.tech_tier);
        out.extend_from_slice(&self.charlie_hits.to_le_bytes());
        out.extend_from_slice(&self.craftable_mask.to_le_bytes());
        out.extend_from_slice(&self.prototyped_mask.to_le_bytes());
        out.push(self.prompt_kind);
        out.extend_from_slice(&self.prompt_target_id.to_le_bytes());
        for (item_kind, count) in self.slots {
            out.push(item_kind);
            out.extend_from_slice(&count.to_le_bytes());
        }
        out.extend_from_slice(&self.cookpot_slots);
        out.push(self.cookpot_progress_u8);
        out.push(self.cookpot_result);
        out.extend_from_slice(&self.kills.to_le_bytes());
        out.extend_from_slice(&self.world_digest);
        out.push(self.season);
        out.extend_from_slice(&self.season_day.to_le_bytes());
        out.extend_from_slice(&self.ambient_temp_c_x10.to_le_bytes());
        out.extend_from_slice(&self.player_temp_c_x10.to_le_bytes());
        out.push(self.wetness_u8);
        out.push(self.rain_rate_u8);
        out.extend_from_slice(&self.current_tile_id.to_le_bytes());
        out.push(self.head_item);
        out.extend_from_slice(&self.head_uses.to_le_bytes());
        out.push(self.backpack_item_count);
        out.push(self.chest_item_count);
        out.push(self.farm_stage);
        out.push(self.farm_growth_u8);
        out.extend_from_slice(&self.biomes_visited_mask.to_le_bytes());
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() != PLAYER_HUD_SNAPSHOT_SIZE {
            return Err(NetError::BadPayload(
                "invalid PlayerHudSnapshot length".into(),
            ));
        }
        let health = f32::from_le_bytes(data[12..16].try_into().unwrap());
        let max_health = f32::from_le_bytes(data[16..20].try_into().unwrap());
        let hunger = f32::from_le_bytes(data[20..24].try_into().unwrap());
        let max_hunger = f32::from_le_bytes(data[24..28].try_into().unwrap());
        let sanity = f32::from_le_bytes(data[28..32].try_into().unwrap());
        let max_sanity = f32::from_le_bytes(data[32..36].try_into().unwrap());
        if ![health, max_health, hunger, max_hunger, sanity, max_sanity]
            .into_iter()
            .all(f32::is_finite)
        {
            return Err(NetError::BadPayload(
                "non-finite PlayerHudSnapshot stat".into(),
            ));
        }
        if max_health <= 0.0
            || max_hunger <= 0.0
            || max_sanity <= 0.0
            || health < 0.0
            || hunger < 0.0
            || sanity < 0.0
        {
            return Err(NetError::BadPayload(
                "out-of-range PlayerHudSnapshot stat".into(),
            ));
        }
        if data[40] > 2 || data[43..46].iter().any(|flag| *flag > 1) {
            return Err(NetError::BadPayload(
                "invalid PlayerHudSnapshot phase or flags".into(),
            ));
        }

        let season = data[133];
        let season_day = u16::from_le_bytes([data[134], data[135]]);
        let ambient_temp_c_x10 = i16::from_le_bytes([data[136], data[137]]);
        let player_temp_c_x10 = i16::from_le_bytes([data[138], data[139]]);
        let wetness_u8 = data[140];
        let rain_rate_u8 = data[141];
        let current_tile_id = u16::from_le_bytes([data[142], data[143]]);
        let head_item = data[144];
        let head_uses = u16::from_le_bytes([data[145], data[146]]);
        let backpack_item_count = data[147];
        let chest_item_count = data[148];
        let farm_stage = data[149];
        let farm_growth_u8 = data[150];
        let biomes_visited_mask = u16::from_le_bytes([data[151], data[152]]);

        if season > 3
            || season_day == 0
            || wetness_u8 > 100
            || farm_stage > 4
            || farm_growth_u8 > 100
            || !(-500..=1500).contains(&ambient_temp_c_x10)
            || !(-500..=1500).contains(&player_temp_c_x10)
        {
            return Err(NetError::BadPayload(
                "out-of-range PlayerHudSnapshot v0.7 field".into(),
            ));
        }

        let mut slots = [(0, 0); 15];
        for (index, slot) in slots.iter_mut().enumerate() {
            let offset = 64 + index * 3;
            *slot = (
                data[offset],
                u16::from_le_bytes([data[offset + 1], data[offset + 2]]),
            );
        }
        let mut cookpot_slots = [0; 4];
        cookpot_slots.copy_from_slice(&data[109..113]);
        let mut world_digest = [0; 16];
        world_digest.copy_from_slice(&data[117..133]);
        Ok(Self {
            server_tick: u32::from_le_bytes(data[0..4].try_into().unwrap()),
            player_entity_id: u32::from_le_bytes(data[4..8].try_into().unwrap()),
            player_x_q16: i16::from_le_bytes(data[8..10].try_into().unwrap()),
            player_z_q16: i16::from_le_bytes(data[10..12].try_into().unwrap()),
            health,
            max_health,
            hunger,
            max_hunger,
            sanity,
            max_sanity,
            day_count: u32::from_le_bytes(data[36..40].try_into().unwrap()),
            phase: data[40],
            phase_progress_u16: u16::from_le_bytes([data[41], data[42]]),
            charlie_warning: data[43] == 1,
            in_light: data[44] == 1,
            alive: data[45] == 1,
            hands_item: data[46],
            hands_uses: u16::from_le_bytes([data[47], data[48]]),
            body_item: data[49],
            body_uses: u16::from_le_bytes([data[50], data[51]]),
            tech_tier: data[52],
            charlie_hits: u16::from_le_bytes([data[53], data[54]]),
            craftable_mask: u16::from_le_bytes([data[55], data[56]]),
            prototyped_mask: u16::from_le_bytes([data[57], data[58]]),
            prompt_kind: data[59],
            prompt_target_id: u32::from_le_bytes(data[60..64].try_into().unwrap()),
            slots,
            cookpot_slots,
            cookpot_progress_u8: data[113],
            cookpot_result: data[114],
            kills: u16::from_le_bytes([data[115], data[116]]),
            world_digest,
            season,
            season_day,
            ambient_temp_c_x10,
            player_temp_c_x10,
            wetness_u8,
            rain_rate_u8,
            current_tile_id,
            head_item,
            head_uses,
            backpack_item_count,
            chest_item_count,
            farm_stage,
            farm_growth_u8,
            biomes_visited_mask,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveAck {
    pub server_tick: u32,
    pub saved_ok: bool,
    pub world_digest: [u8; 16],
}

impl SaveAck {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(21);
        out.extend_from_slice(&self.server_tick.to_le_bytes());
        out.push(u8::from(self.saved_ok));
        out.extend_from_slice(&self.world_digest);
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() != 21 || data[4] > 1 {
            return Err(NetError::BadPayload("invalid SaveAck".into()));
        }
        let mut world_digest = [0; 16];
        world_digest.copy_from_slice(&data[5..21]);
        Ok(Self {
            server_tick: u32::from_le_bytes(data[0..4].try_into().unwrap()),
            saved_ok: data[4] == 1,
            world_digest,
        })
    }
}

const RAID_STATUS_SNAPSHOT_SIZE: usize = 96;

/// Compact Stage 4 (`v0.8`) authoritative raid, multi-player, boss, revival, and
/// versioned shared-chest status snapshot (`PacketKind::RaidStatusSnapshot = 15`).
#[derive(Debug, Clone, PartialEq)]
pub struct RaidStatusSnapshot {
    pub server_tick: u32,
    pub player_slot: u8,
    pub connected_players: u8,
    pub life_state: u8,
    pub health_penalty_pct: u8,
    pub freeze_timer_ds: u8,
    pub sleep_timer_ds: u8,
    pub reviving_progress_u8: u8,
    pub revival_count: u16,
    pub last_revive_method: u8,
    pub hound_wave_state: u8,
    pub hound_wave_index: u16,
    pub hounds_alive: u8,
    pub hounds_killed: u16,
    pub waves_cleared: u16,
    pub boss_kind: u8,
    pub boss_entity_id: u32,
    pub boss_hp: f32,
    pub boss_max_hp: f32,
    pub boss_phase: u8,
    pub boss_state: u8,
    pub boss_killed: bool,
    pub deerclops_eyeball_looted: bool,
    pub bearger_verified: bool,
    pub own_boss_damage_dealt: f32,
    pub chest_container_id: u32,
    pub chest_version: u64,
    pub chest_slots: [(u8, u16); 9],
    pub chest_conflicts_arbitrated: u32,
    pub chest_items_duplicated: u16,
    pub chest_conservation_ok: bool,
    pub last_cas_op_id: u32,
    pub last_cas_accepted: bool,
    pub last_cas_conflict_reason: u8,
}

impl RaidStatusSnapshot {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(RAID_STATUS_SNAPSHOT_SIZE);
        out.extend_from_slice(&self.server_tick.to_le_bytes());
        out.push(self.player_slot);
        out.push(self.connected_players);
        out.push(self.life_state);
        out.push(self.health_penalty_pct);
        out.push(self.freeze_timer_ds);
        out.push(self.sleep_timer_ds);
        out.push(self.reviving_progress_u8);
        out.extend_from_slice(&self.revival_count.to_le_bytes());
        out.push(self.last_revive_method);
        out.push(self.hound_wave_state);
        out.extend_from_slice(&self.hound_wave_index.to_le_bytes());
        out.push(self.hounds_alive);
        out.extend_from_slice(&self.hounds_killed.to_le_bytes());
        out.extend_from_slice(&self.waves_cleared.to_le_bytes());
        out.push(self.boss_kind);
        out.extend_from_slice(&self.boss_entity_id.to_le_bytes());
        out.extend_from_slice(&self.boss_hp.to_le_bytes());
        out.extend_from_slice(&self.boss_max_hp.to_le_bytes());
        out.push(self.boss_phase);
        out.push(self.boss_state);
        out.push(u8::from(self.boss_killed));
        out.push(u8::from(self.deerclops_eyeball_looted));
        out.push(u8::from(self.bearger_verified));
        out.extend_from_slice(&self.own_boss_damage_dealt.to_le_bytes());
        out.extend_from_slice(&self.chest_container_id.to_le_bytes());
        out.extend_from_slice(&self.chest_version.to_le_bytes());
        for (item_kind, count) in self.chest_slots {
            out.push(item_kind);
            out.extend_from_slice(&count.to_le_bytes());
        }
        out.extend_from_slice(&self.chest_conflicts_arbitrated.to_le_bytes());
        out.extend_from_slice(&self.chest_items_duplicated.to_le_bytes());
        out.push(u8::from(self.chest_conservation_ok));
        out.extend_from_slice(&self.last_cas_op_id.to_le_bytes());
        out.push(u8::from(self.last_cas_accepted));
        out.push(self.last_cas_conflict_reason);
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() != RAID_STATUS_SNAPSHOT_SIZE {
            return Err(NetError::BadPayload(
                "invalid RaidStatusSnapshot length".into(),
            ));
        }
        let player_slot = data[4];
        let connected_players = data[5];
        let life_state = data[6];
        let health_penalty_pct = data[7];
        let last_revive_method = data[13];
        let hound_wave_state = data[14];
        let boss_kind = data[22];
        let boss_hp = f32::from_le_bytes(data[27..31].try_into().unwrap());
        let boss_max_hp = f32::from_le_bytes(data[31..35].try_into().unwrap());
        let boss_phase = data[35];
        let boss_state = data[36];
        let boss_killed_raw = data[37];
        let eyeball_raw = data[38];
        let bearger_raw = data[39];
        let own_boss_damage_dealt = f32::from_le_bytes(data[40..44].try_into().unwrap());
        let conservation_raw = data[89];
        let last_cas_accepted_raw = data[94];
        let last_cas_conflict_reason = data[95];

        if player_slot >= 4
            || connected_players == 0
            || connected_players > 4
            || life_state > 2
            || health_penalty_pct > 75
            || last_revive_method > 2
            || hound_wave_state > 4
            || boss_kind > 2
            || boss_killed_raw > 1
            || eyeball_raw > 1
            || bearger_raw > 1
            || conservation_raw > 1
            || last_cas_accepted_raw > 1
            || (last_cas_conflict_reason > 8 && last_cas_conflict_reason != u8::MAX)
        {
            return Err(NetError::BadPayload(
                "out-of-range RaidStatusSnapshot field".into(),
            ));
        }
        if ![boss_hp, boss_max_hp, own_boss_damage_dealt]
            .into_iter()
            .all(|v| v.is_finite() && v >= 0.0)
        {
            return Err(NetError::BadPayload(
                "non-finite or negative RaidStatusSnapshot float".into(),
            ));
        }

        let mut chest_slots = [(0u8, 0u16); 9];
        for (idx, slot) in chest_slots.iter_mut().enumerate() {
            let off = 56 + idx * 3;
            *slot = (data[off], u16::from_le_bytes([data[off + 1], data[off + 2]]));
        }

        Ok(Self {
            server_tick: u32::from_le_bytes(data[0..4].try_into().unwrap()),
            player_slot,
            connected_players,
            life_state,
            health_penalty_pct,
            freeze_timer_ds: data[8],
            sleep_timer_ds: data[9],
            reviving_progress_u8: data[10],
            revival_count: u16::from_le_bytes([data[11], data[12]]),
            last_revive_method,
            hound_wave_state,
            hound_wave_index: u16::from_le_bytes([data[15], data[16]]),
            hounds_alive: data[17],
            hounds_killed: u16::from_le_bytes([data[18], data[19]]),
            waves_cleared: u16::from_le_bytes([data[20], data[21]]),
            boss_kind,
            boss_entity_id: u32::from_le_bytes(data[23..27].try_into().unwrap()),
            boss_hp,
            boss_max_hp,
            boss_phase,
            boss_state,
            boss_killed: boss_killed_raw == 1,
            deerclops_eyeball_looted: eyeball_raw == 1,
            bearger_verified: bearger_raw == 1,
            own_boss_damage_dealt,
            chest_container_id: u32::from_le_bytes(data[44..48].try_into().unwrap()),
            chest_version: u64::from_le_bytes(data[48..56].try_into().unwrap()),
            chest_slots,
            chest_conflicts_arbitrated: u32::from_le_bytes(data[83..87].try_into().unwrap()),
            chest_items_duplicated: u16::from_le_bytes([data[87], data[88]]),
            chest_conservation_ok: conservation_raw == 1,
            last_cas_op_id: u32::from_le_bytes(data[90..94].try_into().unwrap()),
            last_cas_accepted: last_cas_accepted_raw == 1,
            last_cas_conflict_reason,
        })
    }
}

pub const SHARD_REDIRECT_SIZE: usize = 61;

/// Stage 5 (`v0.9`) server -> client atomic shard redirect (`PacketKind::ShardRedirect = 16`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShardRedirect {
    pub target_ip: [u8; 4],
    pub target_port: u16,
    pub target_shard_id: u16,
    pub target_shard_kind: u8,
    pub target_portal_id: u32,
    pub player_id: u64,
    pub transfer_id: u64,
    pub migration_epoch: u64,
    pub one_time_ticket: u64,
    pub item_conservation_hash: [u8; 16],
}

impl ShardRedirect {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(SHARD_REDIRECT_SIZE);
        out.extend_from_slice(&self.target_ip);
        out.extend_from_slice(&self.target_port.to_le_bytes());
        out.extend_from_slice(&self.target_shard_id.to_le_bytes());
        out.push(self.target_shard_kind);
        out.extend_from_slice(&self.target_portal_id.to_le_bytes());
        out.extend_from_slice(&self.player_id.to_le_bytes());
        out.extend_from_slice(&self.transfer_id.to_le_bytes());
        out.extend_from_slice(&self.migration_epoch.to_le_bytes());
        out.extend_from_slice(&self.one_time_ticket.to_le_bytes());
        out.extend_from_slice(&self.item_conservation_hash);
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() != SHARD_REDIRECT_SIZE {
            return Err(NetError::BadPayload("invalid ShardRedirect length".into()));
        }
        let target_ip: [u8; 4] = data[0..4].try_into().unwrap();
        let target_port = u16::from_le_bytes([data[4], data[5]]);
        let target_shard_id = u16::from_le_bytes([data[6], data[7]]);
        let target_shard_kind = data[8];
        let target_portal_id = u32::from_le_bytes(data[9..13].try_into().unwrap());
        let player_id = u64::from_le_bytes(data[13..21].try_into().unwrap());
        let transfer_id = u64::from_le_bytes(data[21..29].try_into().unwrap());
        let migration_epoch = u64::from_le_bytes(data[29..37].try_into().unwrap());
        let one_time_ticket = u64::from_le_bytes(data[37..45].try_into().unwrap());
        let mut item_conservation_hash = [0u8; 16];
        item_conservation_hash.copy_from_slice(&data[45..61]);
        if target_port == 0 || target_shard_kind > 1 || transfer_id == 0 || migration_epoch == 0 {
            return Err(NetError::BadPayload("out-of-range ShardRedirect field".into()));
        }
        Ok(Self {
            target_ip,
            target_port,
            target_shard_id,
            target_shard_kind,
            target_portal_id,
            player_id,
            transfer_id,
            migration_epoch,
            one_time_ticket,
            item_conservation_hash,
        })
    }
}

pub const CLIENT_SHARD_JOIN_SIZE: usize = 32;

/// Stage 5 (`v0.9`) client -> target shard join handshake (`PacketKind::ClientShardJoin = 17`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientShardJoin {
    pub player_id: u64,
    pub transfer_id: u64,
    pub migration_epoch: u64,
    pub one_time_ticket: u64,
}

impl ClientShardJoin {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(CLIENT_SHARD_JOIN_SIZE);
        out.extend_from_slice(&self.player_id.to_le_bytes());
        out.extend_from_slice(&self.transfer_id.to_le_bytes());
        out.extend_from_slice(&self.migration_epoch.to_le_bytes());
        out.extend_from_slice(&self.one_time_ticket.to_le_bytes());
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() != CLIENT_SHARD_JOIN_SIZE {
            return Err(NetError::BadPayload("invalid ClientShardJoin length".into()));
        }
        let player_id = u64::from_le_bytes(data[0..8].try_into().unwrap());
        let transfer_id = u64::from_le_bytes(data[8..16].try_into().unwrap());
        let migration_epoch = u64::from_le_bytes(data[16..24].try_into().unwrap());
        let one_time_ticket = u64::from_le_bytes(data[24..32].try_into().unwrap());
        if transfer_id == 0 || migration_epoch == 0 {
            return Err(NetError::BadPayload("out-of-range ClientShardJoin field".into()));
        }
        Ok(Self {
            player_id,
            transfer_id,
            migration_epoch,
            one_time_ticket,
        })
    }
}

pub const SHARD_TRANSFER_ACK_SIZE: usize = 64;

/// Stage 5 (`v0.9`) target shard -> client migration confirmation (`PacketKind::ShardTransferAck = 18`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShardTransferAck {
    pub accepted: bool,
    pub shard_id: u16,
    pub shard_kind: u8,
    pub player_slot: u32,
    pub player_id: u64,
    pub transfer_id: u64,
    pub migration_epoch: u64,
    pub item_conservation_hash: [u8; 16],
    pub world_digest: [u8; 16],
}

impl ShardTransferAck {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(SHARD_TRANSFER_ACK_SIZE);
        out.push(u8::from(self.accepted));
        out.extend_from_slice(&self.shard_id.to_le_bytes());
        out.push(self.shard_kind);
        out.extend_from_slice(&self.player_slot.to_le_bytes());
        out.extend_from_slice(&self.player_id.to_le_bytes());
        out.extend_from_slice(&self.transfer_id.to_le_bytes());
        out.extend_from_slice(&self.migration_epoch.to_le_bytes());
        out.extend_from_slice(&self.item_conservation_hash);
        out.extend_from_slice(&self.world_digest);
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() != SHARD_TRANSFER_ACK_SIZE {
            return Err(NetError::BadPayload("invalid ShardTransferAck length".into()));
        }
        let accepted_raw = data[0];
        let shard_id = u16::from_le_bytes([data[1], data[2]]);
        let shard_kind = data[3];
        if accepted_raw > 1 || shard_kind > 1 {
            return Err(NetError::BadPayload("out-of-range ShardTransferAck field".into()));
        }
        let mut item_conservation_hash = [0u8; 16];
        item_conservation_hash.copy_from_slice(&data[32..48]);
        let mut world_digest = [0u8; 16];
        world_digest.copy_from_slice(&data[48..64]);
        Ok(Self {
            accepted: accepted_raw == 1,
            shard_id,
            shard_kind,
            player_slot: u32::from_le_bytes(data[4..8].try_into().unwrap()),
            player_id: u64::from_le_bytes(data[8..16].try_into().unwrap()),
            transfer_id: u64::from_le_bytes(data[16..24].try_into().unwrap()),
            migration_epoch: u64::from_le_bytes(data[24..32].try_into().unwrap()),
            item_conservation_hash,
            world_digest,
        })
    }
}

pub const CAVE_STATUS_SNAPSHOT_SIZE: usize = 101;

/// Stage 5 (`v0.9`) compact dual-shard & cave survival status snapshot
/// (`PacketKind::CaveStatusSnapshot = 19`). Leaves `PlayerHudSnapshot` (153B) and
/// `RaidStatusSnapshot` (96B) strictly untouched for full backward compatibility.
#[derive(Debug, Clone, PartialEq)]
pub struct CaveStatusSnapshot {
    pub server_tick: u32,
    pub shard_id: u16,
    pub shard_kind: u8,
    pub migration_epoch: u64,
    pub migrations_completed: u32,
    pub active_portal_id: u32,
    pub sinkhole_beam_active: bool,
    pub in_cave_light: bool,
    pub lantern_equipped: bool,
    pub lantern_lit: bool,
    pub lantern_fuel_s: f32,
    pub miner_hat_equipped: bool,
    pub miner_hat_lit: bool,
    pub miner_hat_fuel_s: f32,
    pub wormlight_remaining_s: f32,
    pub quake_phase: u8,
    pub quake_count: u32,
    pub quake_drops_spawned: u32,
    pub lightbulbs_picked: u32,
    pub bats_alive: u16,
    pub bats_killed: u16,
    pub sanity_rate_x1000: i16,
    pub item_count_total: u16,
    pub duplicate_item_uids: u16,
    pub max_simultaneous_shards: u8,
    pub rollback_errors: u16,
    pub item_conservation_hash: [u8; 16],
    pub peer_world_digest: [u8; 16],
    pub peer_save_ack_ok: bool,
    pub peer_connected: bool,
}

impl CaveStatusSnapshot {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(CAVE_STATUS_SNAPSHOT_SIZE);
        out.extend_from_slice(&self.server_tick.to_le_bytes());
        out.extend_from_slice(&self.shard_id.to_le_bytes());
        out.push(self.shard_kind);
        out.extend_from_slice(&self.migration_epoch.to_le_bytes());
        out.extend_from_slice(&self.migrations_completed.to_le_bytes());
        out.extend_from_slice(&self.active_portal_id.to_le_bytes());
        out.push(u8::from(self.sinkhole_beam_active));
        out.push(u8::from(self.in_cave_light));
        out.push(u8::from(self.lantern_equipped));
        out.push(u8::from(self.lantern_lit));
        out.extend_from_slice(&self.lantern_fuel_s.to_le_bytes());
        out.push(u8::from(self.miner_hat_equipped));
        out.push(u8::from(self.miner_hat_lit));
        out.extend_from_slice(&self.miner_hat_fuel_s.to_le_bytes());
        out.extend_from_slice(&self.wormlight_remaining_s.to_le_bytes());
        out.push(self.quake_phase);
        out.extend_from_slice(&self.quake_count.to_le_bytes());
        out.extend_from_slice(&self.quake_drops_spawned.to_le_bytes());
        out.extend_from_slice(&self.lightbulbs_picked.to_le_bytes());
        out.extend_from_slice(&self.bats_alive.to_le_bytes());
        out.extend_from_slice(&self.bats_killed.to_le_bytes());
        out.extend_from_slice(&self.sanity_rate_x1000.to_le_bytes());
        out.extend_from_slice(&self.item_count_total.to_le_bytes());
        out.extend_from_slice(&self.duplicate_item_uids.to_le_bytes());
        out.push(self.max_simultaneous_shards);
        out.extend_from_slice(&self.rollback_errors.to_le_bytes());
        out.extend_from_slice(&self.item_conservation_hash);
        out.extend_from_slice(&self.peer_world_digest);
        out.push(u8::from(self.peer_save_ack_ok));
        out.push(u8::from(self.peer_connected));
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() != CAVE_STATUS_SNAPSHOT_SIZE {
            return Err(NetError::BadPayload(
                "invalid CaveStatusSnapshot length".into(),
            ));
        }
        let shard_kind = data[6];
        let bool_flags = [
            data[23], data[24], data[25], data[26], data[31], data[32], data[99], data[100],
        ];
        if shard_kind > 1 || bool_flags.into_iter().any(|b| b > 1) {
            return Err(NetError::BadPayload(
                "invalid CaveStatusSnapshot shard_kind or flags".into(),
            ));
        }
        let lantern_fuel_s = f32::from_le_bytes(data[27..31].try_into().unwrap());
        let miner_hat_fuel_s = f32::from_le_bytes(data[33..37].try_into().unwrap());
        let wormlight_remaining_s = f32::from_le_bytes(data[37..41].try_into().unwrap());
        let quake_phase = data[41];
        let max_simultaneous_shards = data[64];
        if ![lantern_fuel_s, miner_hat_fuel_s, wormlight_remaining_s]
            .into_iter()
            .all(|v| v.is_finite() && v >= 0.0)
            || quake_phase > 2
            || max_simultaneous_shards > 4
        {
            return Err(NetError::BadPayload(
                "out-of-range CaveStatusSnapshot field".into(),
            ));
        }
        let mut item_conservation_hash = [0u8; 16];
        item_conservation_hash.copy_from_slice(&data[67..83]);
        let mut peer_world_digest = [0u8; 16];
        peer_world_digest.copy_from_slice(&data[83..99]);
        Ok(Self {
            server_tick: u32::from_le_bytes(data[0..4].try_into().unwrap()),
            shard_id: u16::from_le_bytes([data[4], data[5]]),
            shard_kind,
            migration_epoch: u64::from_le_bytes(data[7..15].try_into().unwrap()),
            migrations_completed: u32::from_le_bytes(data[15..19].try_into().unwrap()),
            active_portal_id: u32::from_le_bytes(data[19..23].try_into().unwrap()),
            sinkhole_beam_active: data[23] == 1,
            in_cave_light: data[24] == 1,
            lantern_equipped: data[25] == 1,
            lantern_lit: data[26] == 1,
            lantern_fuel_s,
            miner_hat_equipped: data[31] == 1,
            miner_hat_lit: data[32] == 1,
            miner_hat_fuel_s,
            wormlight_remaining_s,
            quake_phase,
            quake_count: u32::from_le_bytes(data[42..46].try_into().unwrap()),
            quake_drops_spawned: u32::from_le_bytes(data[46..50].try_into().unwrap()),
            lightbulbs_picked: u32::from_le_bytes(data[50..54].try_into().unwrap()),
            bats_alive: u16::from_le_bytes([data[54], data[55]]),
            bats_killed: u16::from_le_bytes([data[56], data[57]]),
            sanity_rate_x1000: i16::from_le_bytes([data[58], data[59]]),
            item_count_total: u16::from_le_bytes([data[60], data[61]]),
            duplicate_item_uids: u16::from_le_bytes([data[62], data[63]]),
            max_simultaneous_shards,
            rollback_errors: u16::from_le_bytes([data[65], data[66]]),
            item_conservation_hash,
            peer_world_digest,
            peer_save_ack_ok: data[99] == 1,
            peer_connected: data[100] == 1,
        })
    }
}

pub const V10_PARITY_SNAPSHOT_SIZE: usize = 60;
pub const PHASE2_WORLD_SNAPSHOT_SIZE: usize = 53;

/// Stage 9–11 (`v2.1`–`v2.3` / `full_dst`) compact Phase 2 state snapshot
/// (`PacketKind::Phase2WorldSnapshot = 21`). Keeps `PacketKind::3` unassigned and rejected.
#[derive(Debug, Clone, PartialEq)]
pub struct Phase2WorldSnapshot {
    pub server_tick: u64,
    pub full_character_id: u8,
    pub active_boss_kind: u8,
    pub active_boss_hp: f32,
    pub active_boss_max_hp: f32,
    pub active_boss_phase: u8,
    pub bosses_defeated_mask: u16,
    pub beefalo_mounted: bool,
    pub beefalo_domestication_permille: u16,
    pub cooked_dishes_count: u32,
    pub giant_crops_harvested: u16,
    pub nightmare_phase: u8,
    pub ancient_altar_repaired: bool,
    pub on_boat: bool,
    pub boat_hull_hp: f32,
    pub boat_leaks: u8,
    pub moon_phase: u8,
    pub enlightenment_pct: u8,
    pub fuelweaver_hp: f32,
    pub champion_phase: u8,
    pub champion_hp: f32,
    pub deployed_structures_count: u32,
}

impl Phase2WorldSnapshot {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(PHASE2_WORLD_SNAPSHOT_SIZE);
        out.extend_from_slice(&self.server_tick.to_le_bytes());
        out.push(self.full_character_id);
        out.push(self.active_boss_kind);
        out.extend_from_slice(&self.active_boss_hp.to_le_bytes());
        out.extend_from_slice(&self.active_boss_max_hp.to_le_bytes());
        out.push(self.active_boss_phase);
        out.extend_from_slice(&self.bosses_defeated_mask.to_le_bytes());
        out.push(u8::from(self.beefalo_mounted));
        out.extend_from_slice(&self.beefalo_domestication_permille.to_le_bytes());
        out.extend_from_slice(&self.cooked_dishes_count.to_le_bytes());
        out.extend_from_slice(&self.giant_crops_harvested.to_le_bytes());
        out.push(self.nightmare_phase);
        out.push(u8::from(self.ancient_altar_repaired));
        out.push(u8::from(self.on_boat));
        out.extend_from_slice(&self.boat_hull_hp.to_le_bytes());
        out.push(self.boat_leaks);
        out.push(self.moon_phase);
        out.push(self.enlightenment_pct);
        out.extend_from_slice(&self.fuelweaver_hp.to_le_bytes());
        out.push(self.champion_phase);
        out.extend_from_slice(&self.champion_hp.to_le_bytes());
        out.extend_from_slice(&self.deployed_structures_count.to_le_bytes());
        debug_assert_eq!(out.len(), PHASE2_WORLD_SNAPSHOT_SIZE);
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() != PHASE2_WORLD_SNAPSHOT_SIZE {
            return Err(NetError::BadPayload(
                "invalid Phase2WorldSnapshot length".into(),
            ));
        }
        let full_character_id = data[8];
        let active_boss_kind = data[9];
        let active_boss_phase = data[18];
        let bosses_defeated_mask = u16::from_le_bytes([data[19], data[20]]);
        let beefalo_domestication_permille = u16::from_le_bytes([data[22], data[23]]);
        let nightmare_phase = data[30];
        let moon_phase = data[38];
        let enlightenment_pct = data[39];
        let champion_phase = data[44];
        let bool_flags = [data[21], data[31], data[32]];
        if full_character_id > 17
            || (active_boss_kind > 5 && active_boss_kind != u8::MAX)
            || active_boss_phase > 15
            || bosses_defeated_mask > 0x01FF
            || beefalo_domestication_permille > 1000
            || nightmare_phase > 3
            || moon_phase > 3
            || enlightenment_pct > 100
            || champion_phase > 4
            || bool_flags.into_iter().any(|b| b > 1)
        {
            return Err(NetError::BadPayload(
                "invalid Phase2WorldSnapshot enum or flag field".into(),
            ));
        }
        let active_boss_hp = f32::from_le_bytes(data[10..14].try_into().unwrap());
        let active_boss_max_hp = f32::from_le_bytes(data[14..18].try_into().unwrap());
        let boat_hull_hp = f32::from_le_bytes(data[33..37].try_into().unwrap());
        let fuelweaver_hp = f32::from_le_bytes(data[40..44].try_into().unwrap());
        let champion_hp = f32::from_le_bytes(data[45..49].try_into().unwrap());
        if ![active_boss_hp, active_boss_max_hp]
            .into_iter()
            .all(|v| v.is_finite() && (0.0..=1_000_000.0).contains(&v))
            || !(boat_hull_hp.is_finite() && (0.0..=10_000.0).contains(&boat_hull_hp))
            || ![fuelweaver_hp, champion_hp]
                .into_iter()
                .all(|v| v.is_finite() && (0.0..=100_000.0).contains(&v))
        {
            return Err(NetError::BadPayload(
                "out-of-range Phase2WorldSnapshot float field".into(),
            ));
        }
        Ok(Self {
            server_tick: u64::from_le_bytes(data[0..8].try_into().unwrap()),
            full_character_id,
            active_boss_kind,
            active_boss_hp,
            active_boss_max_hp,
            active_boss_phase,
            bosses_defeated_mask,
            beefalo_mounted: data[21] == 1,
            beefalo_domestication_permille,
            cooked_dishes_count: u32::from_le_bytes(data[24..28].try_into().unwrap()),
            giant_crops_harvested: u16::from_le_bytes([data[28], data[29]]),
            nightmare_phase,
            ancient_altar_repaired: data[31] == 1,
            on_boat: data[32] == 1,
            boat_hull_hp,
            boat_leaks: data[37],
            moon_phase,
            enlightenment_pct,
            fuelweaver_hp,
            champion_phase,
            champion_hp,
            deployed_structures_count: u32::from_le_bytes(data[49..53].try_into().unwrap()),
        })
    }
}

/// Stage 6 (`v1.0`) compact multi-character, tech prototyper, minimap & audio hook parity snapshot
/// (`PacketKind::V10ParitySnapshot = 20`). Leaves `PlayerHudSnapshot` (153B), `RaidStatusSnapshot`
/// (96B), and `CaveStatusSnapshot` (101B) strictly untouched for full backward compatibility.
#[derive(Debug, Clone, PartialEq)]
pub struct V10ParitySnapshot {
    pub server_tick: u32,
    pub character_id: u8,
    pub max_health: f32,
    pub max_hunger: f32,
    pub max_sanity: f32,
    pub wolfgang_form: u8,
    pub abigail_active: bool,
    pub abigail_hp: f32,
    pub wx78_gears_eaten: u16,
    pub lighter_fuel_s: f32,
    pub beard_days: u16,
    pub prototyped_mask_u64: u64,
    pub highest_tech_tier: u8,
    pub has_researchlab2: bool,
    pub has_researchlab4: bool,
    pub audio_events_emitted: u32,
    pub last_audio_event_kind: u8,
    pub characters_verified_mask: u8,
    pub anim_state_transitions: u32,
    pub revealed_chunks_count: u16,
    pub wickerbottom_book_uses: u16,
    pub panflute_used: bool,
    pub tent_blocked_wickerbottom: bool,
    pub last_prototype_sanity_bonus_x10: u16,
}

impl V10ParitySnapshot {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(V10_PARITY_SNAPSHOT_SIZE);
        out.extend_from_slice(&self.server_tick.to_le_bytes());
        out.push(self.character_id);
        out.extend_from_slice(&self.max_health.to_le_bytes());
        out.extend_from_slice(&self.max_hunger.to_le_bytes());
        out.extend_from_slice(&self.max_sanity.to_le_bytes());
        out.push(self.wolfgang_form);
        out.push(u8::from(self.abigail_active));
        out.extend_from_slice(&self.abigail_hp.to_le_bytes());
        out.extend_from_slice(&self.wx78_gears_eaten.to_le_bytes());
        out.extend_from_slice(&self.lighter_fuel_s.to_le_bytes());
        out.extend_from_slice(&self.beard_days.to_le_bytes());
        out.extend_from_slice(&self.prototyped_mask_u64.to_le_bytes());
        out.push(self.highest_tech_tier);
        out.push(u8::from(self.has_researchlab2));
        out.push(u8::from(self.has_researchlab4));
        out.extend_from_slice(&self.audio_events_emitted.to_le_bytes());
        out.push(self.last_audio_event_kind);
        out.push(self.characters_verified_mask);
        out.extend_from_slice(&self.anim_state_transitions.to_le_bytes());
        out.extend_from_slice(&self.revealed_chunks_count.to_le_bytes());
        out.extend_from_slice(&self.wickerbottom_book_uses.to_le_bytes());
        out.push(u8::from(self.panflute_used));
        out.push(u8::from(self.tent_blocked_wickerbottom));
        out.extend_from_slice(&self.last_prototype_sanity_bonus_x10.to_le_bytes());
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() != V10_PARITY_SNAPSHOT_SIZE {
            return Err(NetError::BadPayload(
                "invalid V10ParitySnapshot length".into(),
            ));
        }
        let character_id = data[4];
        let wolfgang_form = data[17];
        let highest_tech_tier = data[39];
        let last_audio_event_kind = data[46];
        let characters_verified_mask = data[47];
        let revealed_chunks_count = u16::from_le_bytes([data[52], data[53]]);
        let last_prototype_sanity_bonus_x10 = u16::from_le_bytes([data[58], data[59]]);
        let bool_flags = [data[18], data[40], data[41], data[56], data[57]];
        if character_id > 5
            || wolfgang_form > 2
            || highest_tech_tier > 3
            || last_audio_event_kind > 10
            || characters_verified_mask > 0x3F
            || revealed_chunks_count > 256
            || last_prototype_sanity_bonus_x10 > 1000
            || bool_flags.into_iter().any(|b| b > 1)
        {
            return Err(NetError::BadPayload(
                "invalid V10ParitySnapshot enum or flag field".into(),
            ));
        }
        let max_health = f32::from_le_bytes(data[5..9].try_into().unwrap());
        let max_hunger = f32::from_le_bytes(data[9..13].try_into().unwrap());
        let max_sanity = f32::from_le_bytes(data[13..17].try_into().unwrap());
        let abigail_hp = f32::from_le_bytes(data[19..23].try_into().unwrap());
        let lighter_fuel_s = f32::from_le_bytes(data[25..29].try_into().unwrap());
        if ![max_health, max_hunger, max_sanity]
            .into_iter()
            .all(|v| v.is_finite() && v > 0.0 && v <= 2000.0)
            || ![abigail_hp, lighter_fuel_s]
                .into_iter()
                .all(|v| v.is_finite() && v >= 0.0 && v <= 2000.0)
        {
            return Err(NetError::BadPayload(
                "out-of-range V10ParitySnapshot float field".into(),
            ));
        }
        Ok(Self {
            server_tick: u32::from_le_bytes(data[0..4].try_into().unwrap()),
            character_id,
            max_health,
            max_hunger,
            max_sanity,
            wolfgang_form,
            abigail_active: data[18] == 1,
            abigail_hp,
            wx78_gears_eaten: u16::from_le_bytes([data[23], data[24]]),
            lighter_fuel_s,
            beard_days: u16::from_le_bytes([data[29], data[30]]),
            prototyped_mask_u64: u64::from_le_bytes(data[31..39].try_into().unwrap()),
            highest_tech_tier,
            has_researchlab2: data[40] == 1,
            has_researchlab4: data[41] == 1,
            audio_events_emitted: u32::from_le_bytes(data[42..46].try_into().unwrap()),
            last_audio_event_kind,
            characters_verified_mask,
            anim_state_transitions: u32::from_le_bytes(data[48..52].try_into().unwrap()),
            revealed_chunks_count,
            wickerbottom_book_uses: u16::from_le_bytes([data[54], data[55]]),
            panflute_used: data[56] == 1,
            tent_blocked_wickerbottom: data[57] == 1,
            last_prototype_sanity_bonus_x10,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientInput {
    pub client_tick: u32,
    pub move_x_i8: i8,
    pub move_z_i8: i8,
    pub action_flags: u8,
    pub hotbar_slot: u8,
}

impl ClientInput {
    pub fn encode(&self) -> [u8; 8] {
        let t = self.client_tick.to_le_bytes();
        [
            t[0],
            t[1],
            t[2],
            t[3],
            self.move_x_i8 as u8,
            self.move_z_i8 as u8,
            self.action_flags,
            self.hotbar_slot,
        ]
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() < 8 {
            return Err(NetError::BadPayload("truncated ClientInput".into()));
        }
        Ok(Self {
            client_tick: u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            move_x_i8: data[4] as i8,
            move_z_i8: data[5] as i8,
            action_flags: data[6],
            hotbar_slot: data[7],
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AoiDeltaSnapshot {
    pub server_tick: u32,
    pub last_acked_input_tick: u32,
    pub self_x_q16: i16,
    pub self_z_q16: i16,
    pub hp_pct: u8,
    pub hunger_pct: u8,
    pub sanity_pct: u8,
    pub temp_c_i8: i8,
    pub entities: Vec<QuantizedEntityNetState>,
}

impl AoiDeltaSnapshot {
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        let count = self.entities.len().min(MAX_AOI_ENTITIES_PER_SNAPSHOT);
        out.clear();
        out.reserve(18 + count * ENTITY_NET_SIZE);
        out.extend_from_slice(&self.server_tick.to_le_bytes());
        out.extend_from_slice(&self.last_acked_input_tick.to_le_bytes());
        out.extend_from_slice(&self.self_x_q16.to_le_bytes());
        out.extend_from_slice(&self.self_z_q16.to_le_bytes());
        out.push(self.hp_pct);
        out.push(self.hunger_pct);
        out.push(self.sanity_pct);
        out.push(self.temp_c_i8 as u8);
        out.extend_from_slice(&(count as u16).to_le_bytes());
        for ent in &self.entities[..count] {
            ent.encode(out);
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode_into(&mut out);
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() < 18 {
            return Err(NetError::BadPayload("truncated AoiDeltaSnapshot".into()));
        }
        let count = u16::from_le_bytes([data[16], data[17]]) as usize;
        if count > MAX_AOI_ENTITIES_PER_SNAPSHOT || data.len() < 18 + count * ENTITY_NET_SIZE {
            return Err(NetError::BadPayload("invalid entity count in snapshot".into()));
        }
        let mut entities = Vec::with_capacity(count);
        let mut off = 18;
        for _ in 0..count {
            entities.push(QuantizedEntityNetState::decode(&data[off..off + ENTITY_NET_SIZE])?);
            off += ENTITY_NET_SIZE;
        }
        Ok(Self {
            server_tick: u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            last_acked_input_tick: u32::from_le_bytes([data[4], data[5], data[6], data[7]]),
            self_x_q16: i16::from_le_bytes([data[8], data[9]]),
            self_z_q16: i16::from_le_bytes([data[10], data[11]]),
            hp_pct: data[12],
            hunger_pct: data[13],
            sanity_pct: data[14],
            temp_c_i8: data[15] as i8,
            entities,
        })
    }
}

fn compute_crc(kind: u8, seq: u16, tick: u32, payload: &[u8]) -> u32 {
    let mut hasher = Hasher::new();
    hasher.update(&PROTO_MAGIC);
    hasher.update(&[PROTO_VERSION, kind]);
    hasher.update(&seq.to_le_bytes());
    hasher.update(&tick.to_le_bytes());
    hasher.update(payload);
    hasher.finalize()
}

pub fn encode_packet(
    kind: PacketKind,
    seq: u16,
    tick: u32,
    payload: &[u8],
) -> Result<Vec<u8>, NetError> {
    let total = HEADER_SIZE + payload.len();
    if total > MAX_UDP_PACKET {
        return Err(NetError::PacketTooLarge(total));
    }
    let crc = compute_crc(kind as u8, seq, tick, payload);
    let mut buf = Vec::with_capacity(total);
    buf.extend_from_slice(&PROTO_MAGIC);
    buf.push(PROTO_VERSION);
    buf.push(kind as u8);
    buf.extend_from_slice(&seq.to_le_bytes());
    buf.extend_from_slice(&tick.to_le_bytes());
    buf.extend_from_slice(&crc.to_le_bytes());
    buf.extend_from_slice(payload);
    Ok(buf)
}

pub fn decode_packet(bytes: &[u8]) -> Result<(PacketHeader, &[u8]), NetError> {
    if bytes.len() > MAX_UDP_PACKET {
        return Err(NetError::PacketTooLarge(bytes.len()));
    }
    if bytes.len() < HEADER_SIZE {
        return Err(NetError::PacketTooShort(bytes.len()));
    }
    if bytes[0..4] != PROTO_MAGIC {
        return Err(NetError::BadMagic);
    }
    let version = bytes[4];
    if version != PROTO_VERSION {
        return Err(NetError::BadVersion(version));
    }
    let kind = PacketKind::from_u8(bytes[5])?;
    let seq = u16::from_le_bytes([bytes[6], bytes[7]]);
    let tick = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let got_crc = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let payload = &bytes[HEADER_SIZE..];
    let want_crc = compute_crc(kind as u8, seq, tick, payload);
    if got_crc != want_crc {
        return Err(NetError::CrcMismatch {
            got: got_crc,
            want: want_crc,
        });
    }
    Ok((
        PacketHeader {
            version,
            kind,
            seq,
            tick,
            crc32: got_crc,
        },
        payload,
    ))
}
