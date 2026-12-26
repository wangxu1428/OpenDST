//! Native client command validation, replay protection, and reconnect state.

use crate::protocol::NetError;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const REPLAY_WINDOW: u32 = 128;
const MAX_FORWARD_SEQUENCE_JUMP: u32 = 4096;
const MAX_MOVE_COMPONENT: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionToken(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientReconnect {
    pub session_token: u64,
    pub last_received_tick: u32,
}

impl ClientReconnect {
    pub fn encode(self) -> [u8; 12] {
        let mut out = [0; 12];
        out[..8].copy_from_slice(&self.session_token.to_le_bytes());
        out[8..].copy_from_slice(&self.last_received_tick.to_le_bytes());
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() != 12 {
            return Err(NetError::BadPayload("invalid ClientReconnect length".into()));
        }
        Ok(Self {
            session_token: u64::from_le_bytes(data[..8].try_into().unwrap()),
            last_received_tick: u32::from_le_bytes(data[8..12].try_into().unwrap()),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerReconnectAck {
    pub accepted: bool,
    pub session_token: u64,
    pub resume_tick: u32,
    pub full_resync_required: bool,
}

impl ServerReconnectAck {
    pub fn encode(self) -> [u8; 14] {
        let mut out = [0; 14];
        out[0] = u8::from(self.accepted);
        out[1..9].copy_from_slice(&self.session_token.to_le_bytes());
        out[9..13].copy_from_slice(&self.resume_tick.to_le_bytes());
        out[13] = u8::from(self.full_resync_required);
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() != 14 || data[0] > 1 || data[13] > 1 {
            return Err(NetError::BadPayload("invalid ServerReconnectAck".into()));
        }
        Ok(Self {
            accepted: data[0] == 1,
            session_token: u64::from_le_bytes(data[1..9].try_into().unwrap()),
            resume_tick: u32::from_le_bytes(data[9..13].try_into().unwrap()),
            full_resync_required: data[13] == 1,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum NetCommandKind {
    MoveIntent { x: f32, z: f32 },
    HarvestResource { target_raw: u64, amount: u16 },
    AttackEntity { target_raw: u64 },
    UseItem { slot: u8 },
    ChatPing { code: u16 },
    SmartAction,
    CraftRecipe { recipe_id: u8 },
    RequestSave,
    AttackNearest,
    CookpotInsert { slot: u8 },
    ContainerTransfer { container_id: u32, slot: u8, to_container: bool },
    FarmInteract { plot_id: u32, action: u8, item_slot: u8 },
    ScenarioAdvanceClimate { season: u8, season_day: u16, rain_rate_u8: u8 },
    ContainerCasOp {
        container_id: u32,
        slot: u8,
        op_kind: u8,
        item_kind: u8,
        count: u16,
        expected_version: u64,
        client_op_id: u32,
    },
    ReviveInteract { mode: u8, target_id: u32 },
    ScenarioRaidTrigger { action: u8, target_slot: u8 },
    /// Stage 5 (`v0.9`): initiate atomic shard transfer through `portal_id` (0 = nearest portal).
    UsePortal { portal_id: u32 },
    /// Stage 5 (`v0.9`): cave light control (`0=toggle`, `1=refuel from slot/255`, `2=drop lantern`).
    CaveLightAction { action: u8, slot: u8 },
    /// Stage 6 (`v1.0`): select playable character (`0..=5`: Wilson..Wickerbottom).
    SelectCharacter { character_id: u8 },
    /// Stage 6 (`v1.0`): invoke character perk / station interaction (`0=primary`, `1=tent_sleep`, `2=panflute`, `3=v10_probe`).
    UseCharacterPerk { action: u8, param: u8 },
    /// Stage 8/9: deploy craftable structure at exact world `(x, z)` coordinates.
    DeployStructureAt { recipe_id: u8, x: f32, z: f32 },
    /// Stage 9 (`v2.1`): select full 18-character roster (`0..=17`).
    SelectFullCharacter { character_id: u8 },
    /// Stage 9 (`v2.1`): invoke extended character / extended boss action (`0..=8`).
    UseExtendedPerk { action: u8, param: u8 },
    /// Stage 10 (`v2.2`): evaluate 81-recipe crockpot with ingredient table indices.
    CookFullPot {
        ing0: u8,
        ing1: u8,
        ing2: u8,
        ing3: u8,
        portable: bool,
    },
    /// Stage 10 (`v2.2`): interact with ecosystem actors (beefalo, pig king, beebox, pond).
    EcosystemAction {
        action: u8,
        target_id: u32,
        param: u8,
    },
    /// Stage 10 (`v2.2`): interact with 14-crop giant farming or Ruins Ancient Altar.
    FarmingRuinsAction {
        action: u8,
        x_q: i16,
        z_q: i16,
        param: u8,
    },
    /// Stage 11 (`v2.3`): boat platform & Malbatross interaction.
    OceanBoatAction {
        action: u8,
        dir_x_q: i16,
        dir_z_q: i16,
        param: u8,
    },
    /// Stage 11 (`v2.3`): lunar island, enlightenment, planar bosses, and moon phase probe.
    LunarEndgameAction { action: u8, param: u8 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClientCommandPacket {
    pub client_seq: u32,
    pub client_tick: u32,
    pub kind: NetCommandKind,
}

impl ClientCommandPacket {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(19);
        out.extend_from_slice(&self.client_seq.to_le_bytes());
        out.extend_from_slice(&self.client_tick.to_le_bytes());
        match self.kind {
            NetCommandKind::MoveIntent { x, z } => {
                out.push(0);
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&z.to_le_bytes());
            }
            NetCommandKind::HarvestResource { target_raw, amount } => {
                out.push(1);
                out.extend_from_slice(&target_raw.to_le_bytes());
                out.extend_from_slice(&amount.to_le_bytes());
            }
            NetCommandKind::AttackEntity { target_raw } => {
                out.push(2);
                out.extend_from_slice(&target_raw.to_le_bytes());
            }
            NetCommandKind::UseItem { slot } => {
                out.push(3);
                out.push(slot);
            }
            NetCommandKind::ChatPing { code } => {
                out.push(4);
                out.extend_from_slice(&code.to_le_bytes());
            }
            NetCommandKind::SmartAction => out.push(5),
            NetCommandKind::CraftRecipe { recipe_id } => {
                out.push(6);
                out.push(recipe_id);
            }
            NetCommandKind::RequestSave => out.push(7),
            NetCommandKind::AttackNearest => out.push(8),
            NetCommandKind::CookpotInsert { slot } => {
                out.push(9);
                out.push(slot);
            }
            NetCommandKind::ContainerTransfer { container_id, slot, to_container } => {
                out.push(10);
                out.extend_from_slice(&container_id.to_le_bytes());
                out.push(slot);
                out.push(u8::from(to_container));
            }
            NetCommandKind::FarmInteract { plot_id, action, item_slot } => {
                out.push(11);
                out.extend_from_slice(&plot_id.to_le_bytes());
                out.push(action);
                out.push(item_slot);
            }
            NetCommandKind::ScenarioAdvanceClimate { season, season_day, rain_rate_u8 } => {
                out.push(12);
                out.push(season);
                out.extend_from_slice(&season_day.to_le_bytes());
                out.push(rain_rate_u8);
            }
            NetCommandKind::ContainerCasOp {
                container_id,
                slot,
                op_kind,
                item_kind,
                count,
                expected_version,
                client_op_id,
            } => {
                out.push(13);
                out.extend_from_slice(&container_id.to_le_bytes());
                out.push(slot);
                out.push(op_kind);
                out.push(item_kind);
                out.extend_from_slice(&count.to_le_bytes());
                out.extend_from_slice(&expected_version.to_le_bytes());
                out.extend_from_slice(&client_op_id.to_le_bytes());
            }
            NetCommandKind::ReviveInteract { mode, target_id } => {
                out.push(14);
                out.push(mode);
                out.extend_from_slice(&target_id.to_le_bytes());
            }
            NetCommandKind::ScenarioRaidTrigger { action, target_slot } => {
                out.push(15);
                out.push(action);
                out.push(target_slot);
            }
            NetCommandKind::UsePortal { portal_id } => {
                out.push(16);
                out.extend_from_slice(&portal_id.to_le_bytes());
            }
            NetCommandKind::CaveLightAction { action, slot } => {
                out.push(17);
                out.push(action);
                out.push(slot);
            }
            NetCommandKind::SelectCharacter { character_id } => {
                out.push(18);
                out.push(character_id);
            }
            NetCommandKind::UseCharacterPerk { action, param } => {
                out.push(19);
                out.push(action);
                out.push(param);
            }
            NetCommandKind::DeployStructureAt { recipe_id, x, z } => {
                out.push(20);
                out.push(recipe_id);
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&z.to_le_bytes());
            }
            NetCommandKind::SelectFullCharacter { character_id } => {
                out.push(21);
                out.push(character_id);
            }
            NetCommandKind::UseExtendedPerk { action, param } => {
                out.push(22);
                out.push(action);
                out.push(param);
            }
            NetCommandKind::CookFullPot {
                ing0,
                ing1,
                ing2,
                ing3,
                portable,
            } => {
                out.push(23);
                out.push(ing0);
                out.push(ing1);
                out.push(ing2);
                out.push(ing3);
                out.push(u8::from(portable));
            }
            NetCommandKind::EcosystemAction {
                action,
                target_id,
                param,
            } => {
                out.push(24);
                out.push(action);
                out.extend_from_slice(&target_id.to_le_bytes());
                out.push(param);
            }
            NetCommandKind::FarmingRuinsAction {
                action,
                x_q,
                z_q,
                param,
            } => {
                out.push(25);
                out.push(action);
                out.extend_from_slice(&x_q.to_le_bytes());
                out.extend_from_slice(&z_q.to_le_bytes());
                out.push(param);
            }
            NetCommandKind::OceanBoatAction {
                action,
                dir_x_q,
                dir_z_q,
                param,
            } => {
                out.push(26);
                out.push(action);
                out.extend_from_slice(&dir_x_q.to_le_bytes());
                out.extend_from_slice(&dir_z_q.to_le_bytes());
                out.push(param);
            }
            NetCommandKind::LunarEndgameAction { action, param } => {
                out.push(27);
                out.push(action);
                out.push(param);
            }
        }
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() < 9 {
            return Err(NetError::BadPayload("truncated ClientCommandPacket".into()));
        }
        let client_seq = u32::from_le_bytes(data[..4].try_into().unwrap());
        let client_tick = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let kind = match data[8] {
            0 if data.len() == 17 => NetCommandKind::MoveIntent {
                x: f32::from_le_bytes(data[9..13].try_into().unwrap()),
                z: f32::from_le_bytes(data[13..17].try_into().unwrap()),
            },
            1 if data.len() == 19 => NetCommandKind::HarvestResource {
                target_raw: u64::from_le_bytes(data[9..17].try_into().unwrap()),
                amount: u16::from_le_bytes(data[17..19].try_into().unwrap()),
            },
            2 if data.len() == 17 => NetCommandKind::AttackEntity {
                target_raw: u64::from_le_bytes(data[9..17].try_into().unwrap()),
            },
            3 if data.len() == 10 => NetCommandKind::UseItem { slot: data[9] },
            4 if data.len() == 11 => NetCommandKind::ChatPing {
                code: u16::from_le_bytes(data[9..11].try_into().unwrap()),
            },
            5 if data.len() == 9 => NetCommandKind::SmartAction,
            6 if data.len() == 10 => NetCommandKind::CraftRecipe { recipe_id: data[9] },
            7 if data.len() == 9 => NetCommandKind::RequestSave,
            8 if data.len() == 9 => NetCommandKind::AttackNearest,
            9 if data.len() == 10 => NetCommandKind::CookpotInsert { slot: data[9] },
            10 if data.len() == 15 => {
                if data[14] > 1 {
                    return Err(NetError::BadPayload(
                        "invalid ContainerTransfer direction flag".into(),
                    ));
                }
                NetCommandKind::ContainerTransfer {
                    container_id: u32::from_le_bytes(data[9..13].try_into().unwrap()),
                    slot: data[13],
                    to_container: data[14] == 1,
                }
            }
            11 if data.len() == 15 => NetCommandKind::FarmInteract {
                plot_id: u32::from_le_bytes(data[9..13].try_into().unwrap()),
                action: data[13],
                item_slot: data[14],
            },
            12 if data.len() == 13 => NetCommandKind::ScenarioAdvanceClimate {
                season: data[9],
                season_day: u16::from_le_bytes([data[10], data[11]]),
                rain_rate_u8: data[12],
            },
            13 if data.len() == 30 => NetCommandKind::ContainerCasOp {
                container_id: u32::from_le_bytes(data[9..13].try_into().unwrap()),
                slot: data[13],
                op_kind: data[14],
                item_kind: data[15],
                count: u16::from_le_bytes([data[16], data[17]]),
                expected_version: u64::from_le_bytes(data[18..26].try_into().unwrap()),
                client_op_id: u32::from_le_bytes(data[26..30].try_into().unwrap()),
            },
            14 if data.len() == 14 => NetCommandKind::ReviveInteract {
                mode: data[9],
                target_id: u32::from_le_bytes(data[10..14].try_into().unwrap()),
            },
            15 if data.len() == 11 => NetCommandKind::ScenarioRaidTrigger {
                action: data[9],
                target_slot: data[10],
            },
            16 if data.len() == 13 => NetCommandKind::UsePortal {
                portal_id: u32::from_le_bytes(data[9..13].try_into().unwrap()),
            },
            17 if data.len() == 11 => NetCommandKind::CaveLightAction {
                action: data[9],
                slot: data[10],
            },
            18 if data.len() == 10 => NetCommandKind::SelectCharacter {
                character_id: data[9],
            },
            19 if data.len() == 11 => NetCommandKind::UseCharacterPerk {
                action: data[9],
                param: data[10],
            },
            20 if data.len() == 18 => NetCommandKind::DeployStructureAt {
                recipe_id: data[9],
                x: f32::from_le_bytes([data[10], data[11], data[12], data[13]]),
                z: f32::from_le_bytes([data[14], data[15], data[16], data[17]]),
            },
            21 if data.len() == 10 => NetCommandKind::SelectFullCharacter {
                character_id: data[9],
            },
            22 if data.len() == 11 => NetCommandKind::UseExtendedPerk {
                action: data[9],
                param: data[10],
            },
            23 if data.len() == 14 => {
                if data[13] > 1 {
                    return Err(NetError::BadPayload(
                        "invalid CookFullPot portable flag".into(),
                    ));
                }
                NetCommandKind::CookFullPot {
                    ing0: data[9],
                    ing1: data[10],
                    ing2: data[11],
                    ing3: data[12],
                    portable: data[13] == 1,
                }
            }
            24 if data.len() == 15 => NetCommandKind::EcosystemAction {
                action: data[9],
                target_id: u32::from_le_bytes([data[10], data[11], data[12], data[13]]),
                param: data[14],
            },
            25 if data.len() == 15 => NetCommandKind::FarmingRuinsAction {
                action: data[9],
                x_q: i16::from_le_bytes([data[10], data[11]]),
                z_q: i16::from_le_bytes([data[12], data[13]]),
                param: data[14],
            },
            26 if data.len() == 15 => NetCommandKind::OceanBoatAction {
                action: data[9],
                dir_x_q: i16::from_le_bytes([data[10], data[11]]),
                dir_z_q: i16::from_le_bytes([data[12], data[13]]),
                param: data[14],
            },
            27 if data.len() == 11 => NetCommandKind::LunarEndgameAction {
                action: data[9],
                param: data[10],
            },
            0..=27 => {
                return Err(NetError::BadPayload(
                    "invalid ClientCommandPacket length".into(),
                ))
            }
            _ => return Err(NetError::BadPayload("unknown ClientCommand kind".into())),
        };
        Ok(Self {
            client_seq,
            client_tick,
            kind,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ValidatedClientCommand {
    pub client_seq: u32,
    pub client_tick: u32,
    pub kind: NetCommandKind,
}

/// Thread-safe handoff from network workers to the authoritative simulation tick.
#[derive(Debug, Clone)]
pub struct ValidatedCommandQueue {
    commands: Arc<Mutex<VecDeque<ValidatedClientCommand>>>,
    capacity: usize,
}

impl ValidatedCommandQueue {
    pub fn new(capacity: usize) -> Self {
        Self {
            commands: Arc::new(Mutex::new(VecDeque::new())),
            capacity: capacity.max(1),
        }
    }

    /// Returns ownership of a command if the tick queue is full.
    pub fn push(&self, command: ValidatedClientCommand) -> Result<(), ValidatedClientCommand> {
        let mut commands = self
            .commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if commands.len() >= self.capacity {
            return Err(command);
        }
        commands.push_back(command);
        Ok(())
    }

    /// Drains the validated records at a simulation tick boundary.
    pub fn drain_tick(&self) -> Vec<ValidatedClientCommand> {
        let mut commands = self
            .commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        commands.drain(..).collect()
    }

    pub fn len(&self) -> usize {
        self.commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandRejectReason {
    DuplicateOrReplayed,
    InvalidBounds,
    CommandBurst,
    SequenceJump,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputValidationStats {
    pub accepted_commands: u64,
    pub duplicate_commands_dropped: u64,
    pub invalid_commands_rejected: u64,
}

/// Validates commands before the authoritative tick thread receives them.
#[derive(Debug, Clone)]
pub struct InputValidator {
    max_commands_per_tick: usize,
    last_seq: Option<u32>,
    replay_bitmap: u128,
    counted_tick: Option<u32>,
    commands_this_tick: usize,
    stats: InputValidationStats,
}

impl InputValidator {
    pub fn new(max_commands_per_tick: usize) -> Self {
        Self {
            max_commands_per_tick: max_commands_per_tick.max(1),
            last_seq: None,
            replay_bitmap: 0,
            counted_tick: None,
            commands_this_tick: 0,
            stats: InputValidationStats::default(),
        }
    }

    pub fn stats(&self) -> InputValidationStats {
        self.stats
    }

    pub fn sequence_watermark(&self) -> Option<u32> {
        self.last_seq
    }

    pub fn validate(
        &mut self,
        packet: ClientCommandPacket,
        authoritative_tick: u32,
    ) -> Result<ValidatedClientCommand, CommandRejectReason> {
        if !is_valid_kind(&packet.kind) {
            self.stats.invalid_commands_rejected += 1;
            return Err(CommandRejectReason::InvalidBounds);
        }
        if self.counted_tick != Some(authoritative_tick) {
            self.counted_tick = Some(authoritative_tick);
            self.commands_this_tick = 0;
        }
        if self.commands_this_tick >= self.max_commands_per_tick {
            self.stats.invalid_commands_rejected += 1;
            return Err(CommandRejectReason::CommandBurst);
        }
        if self.sequence_jump_too_far(packet.client_seq) {
            self.stats.invalid_commands_rejected += 1;
            return Err(CommandRejectReason::SequenceJump);
        }
        if !self.mark_sequence(packet.client_seq) {
            self.stats.duplicate_commands_dropped += 1;
            return Err(CommandRejectReason::DuplicateOrReplayed);
        }
        self.commands_this_tick += 1;
        self.stats.accepted_commands += 1;
        // Always stamp the server-authoritative execution tick; never allow client-supplied
        // `client_tick = 0` to control cross-peer canonical command or CAS ordering priority.
        let _ = packet.client_tick;
        Ok(ValidatedClientCommand {
            client_seq: packet.client_seq,
            client_tick: authoritative_tick,
            kind: packet.kind,
        })
    }

    fn mark_sequence(&mut self, seq: u32) -> bool {
        let Some(last) = self.last_seq else {
            self.last_seq = Some(seq);
            self.replay_bitmap = 1;
            return true;
        };
        let forward = seq.wrapping_sub(last);
        if forward != 0 && forward < (1 << 31) {
            self.replay_bitmap = if forward >= REPLAY_WINDOW {
                1
            } else {
                (self.replay_bitmap << forward) | 1
            };
            self.last_seq = Some(seq);
            return true;
        }
        let behind = last.wrapping_sub(seq);
        if behind >= REPLAY_WINDOW {
            return false;
        }
        let bit = 1u128 << behind;
        if self.replay_bitmap & bit != 0 {
            false
        } else {
            self.replay_bitmap |= bit;
            true
        }
    }

    fn sequence_jump_too_far(&self, seq: u32) -> bool {
        self.last_seq.is_some_and(|last| {
            let forward = seq.wrapping_sub(last);
            forward > MAX_FORWARD_SEQUENCE_JUMP && forward < (1 << 31)
        })
    }
}

fn is_valid_kind(kind: &NetCommandKind) -> bool {
    match kind {
        NetCommandKind::MoveIntent { x, z } => {
            x.is_finite()
                && z.is_finite()
                && x.abs() <= MAX_MOVE_COMPONENT
                && z.abs() <= MAX_MOVE_COMPONENT
        }
        NetCommandKind::HarvestResource { target_raw, amount } => *target_raw != 0 && *amount != 0,
        NetCommandKind::AttackEntity { target_raw } => *target_raw != 0,
        NetCommandKind::UseItem { slot } => *slot < 23,
        NetCommandKind::ChatPing { .. } => true,
        NetCommandKind::SmartAction | NetCommandKind::RequestSave => true,
        NetCommandKind::AttackNearest => true,
        NetCommandKind::CookpotInsert { slot } => *slot < 15,
        NetCommandKind::CraftRecipe { recipe_id } => (1..=36).contains(recipe_id),
        NetCommandKind::ContainerTransfer { slot, to_container, .. } => {
            if *to_container { *slot < 23 } else { *slot < 9 }
        }
        NetCommandKind::FarmInteract { action, item_slot, .. } => *action <= 3 && *item_slot < 23,
        NetCommandKind::ScenarioAdvanceClimate { season, season_day, .. } => {
            let max_days = match *season {
                0 | 2 => 20, // Autumn / Spring
                1 | 3 => 15, // Winter / Summer
                _ => return false,
            };
            (1..=max_days).contains(season_day)
        }
        NetCommandKind::ContainerCasOp {
            container_id,
            slot,
            op_kind,
            item_kind,
            count,
            ..
        } => {
            *container_id != 0
                && *slot < 9
                && *op_kind <= 1
                && (1..=53).contains(item_kind)
                && (1..=40).contains(count)
        }
        NetCommandKind::ReviveInteract { mode, .. } => *mode <= 1,
        NetCommandKind::ScenarioRaidTrigger { action, target_slot } => {
            *action <= 4 && *target_slot < 4
        }
        NetCommandKind::UsePortal { .. } => true,
        NetCommandKind::CaveLightAction { action, slot } => {
            *action <= 2 && (*slot < 23 || *slot == u8::MAX)
        }
        NetCommandKind::SelectCharacter { character_id } => *character_id <= 5,
        NetCommandKind::UseCharacterPerk { action, .. } => *action <= 3,
        NetCommandKind::DeployStructureAt { recipe_id, x, z } => {
            (1..=36).contains(recipe_id)
                && x.is_finite()
                && z.is_finite()
                && x.abs() <= 512.0
                && z.abs() <= 512.0
        }
        NetCommandKind::SelectFullCharacter { character_id } => *character_id <= 17,
        NetCommandKind::UseExtendedPerk { action, .. } => *action <= 8,
        NetCommandKind::CookFullPot {
            ing0,
            ing1,
            ing2,
            ing3,
            ..
        } => [*ing0, *ing1, *ing2, *ing3].into_iter().all(|i| i < 128),
        NetCommandKind::EcosystemAction { action, .. } => *action <= 7,
        NetCommandKind::FarmingRuinsAction {
            action, x_q, z_q, ..
        } => *action <= 8 && (-1024..=1024).contains(x_q) && (-1024..=1024).contains(z_q),
        NetCommandKind::OceanBoatAction { action, .. } => *action <= 7,
        NetCommandKind::LunarEndgameAction { action, .. } => *action <= 7,
    }
}

#[derive(Debug, Clone)]
pub struct ClientSessionState {
    pub session_token: SessionToken,
    pub player_slot: u32,
    pub entity_id: u32,
    pub validator: InputValidator,
}

impl ClientSessionState {
    pub fn new(
        session_token: SessionToken,
        player_slot: u32,
        entity_id: u32,
        max_commands_per_tick: usize,
    ) -> Self {
        Self {
            session_token,
            player_slot,
            entity_id,
            validator: InputValidator::new(max_commands_per_tick),
        }
    }

    pub fn validate_command(
        &mut self,
        packet: ClientCommandPacket,
        authoritative_tick: u32,
    ) -> Result<ValidatedClientCommand, CommandRejectReason> {
        self.validator.validate(packet, authoritative_tick)
    }

    pub fn reconnect(
        &self,
        request: ClientReconnect,
        current_tick: u32,
        oldest_available_tick: u32,
    ) -> ServerReconnectAck {
        let accepted = request.session_token == self.session_token.0;
        let full_resync_required = accepted
            && request.last_received_tick.wrapping_sub(oldest_available_tick) >= (1 << 31);
        ServerReconnectAck {
            accepted,
            session_token: self.session_token.0,
            resume_tick: current_tick,
            full_resync_required,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn harvest(seq: u32) -> ClientCommandPacket {
        ClientCommandPacket {
            client_seq: seq,
            client_tick: 9,
            kind: NetCommandKind::HarvestResource {
                target_raw: 42,
                amount: 1,
            },
        }
    }

    #[test]
    fn commands_roundtrip_and_replay_window_handles_reordering() {
        let original = harvest(10);
        assert_eq!(ClientCommandPacket::decode(&original.encode()).unwrap(), original);
        let mut validator = InputValidator::new(8);
        for seq in [10, 12, 11] {
            assert!(validator.validate(harvest(seq), 100).is_ok());
        }
        assert_eq!(
            validator.validate(harvest(11), 100),
            Err(CommandRejectReason::DuplicateOrReplayed)
        );
        assert_eq!(validator.stats().accepted_commands, 3);
    }

    #[test]
    fn day_one_commands_roundtrip_and_validate_recipe_ids() {
        let commands = [
            NetCommandKind::SmartAction,
            NetCommandKind::CraftRecipe { recipe_id: 1 },
            NetCommandKind::CraftRecipe { recipe_id: 2 },
            NetCommandKind::CraftRecipe { recipe_id: 3 },
            NetCommandKind::CraftRecipe { recipe_id: 13 },
            NetCommandKind::RequestSave,
            NetCommandKind::AttackNearest,
            NetCommandKind::CookpotInsert { slot: 3 },
        ];
        let mut validator = InputValidator::new(8);
        for (index, kind) in commands.into_iter().enumerate() {
            let packet = ClientCommandPacket {
                client_seq: index as u32 + 1,
                client_tick: 12,
                kind,
            };
            assert_eq!(ClientCommandPacket::decode(&packet.encode()).unwrap(), packet);
            assert!(validator.validate(packet, 12).is_ok());
        }

        let mut v10_recipe_validator = InputValidator::new(16);
        for (index, recipe_id) in [23u8, 24, 25, 26, 27, 35, 36].into_iter().enumerate() {
            let valid = ClientCommandPacket {
                client_seq: index as u32 + 1,
                client_tick: 12,
                kind: NetCommandKind::CraftRecipe { recipe_id },
            };
            assert!(v10_recipe_validator.validate(valid, 12).is_ok());
        }

        for (index, recipe_id) in [0, 37, 99].into_iter().enumerate() {
            let invalid = ClientCommandPacket {
                client_seq: index as u32 + 5,
                client_tick: 12,
                kind: NetCommandKind::CraftRecipe { recipe_id },
            };
            assert_eq!(
                validator.validate(invalid, 12),
                Err(CommandRejectReason::InvalidBounds)
            );
        }

        let invalid_cookpot_slot = ClientCommandPacket {
            client_seq: 20,
            client_tick: 12,
            kind: NetCommandKind::CookpotInsert { slot: 15 },
        };
        assert_eq!(
            validator.validate(invalid_cookpot_slot, 12),
            Err(CommandRejectReason::InvalidBounds)
        );

        let invalid_use_slot = ClientCommandPacket {
            client_seq: 21,
            client_tick: 12,
            kind: NetCommandKind::UseItem { slot: 23 },
        };
        assert_eq!(
            validator.validate(invalid_use_slot, 12),
            Err(CommandRejectReason::InvalidBounds)
        );

        // Stage 3 (v0.7) commands roundtrip & strict bounds.
        let mut v07_validator = InputValidator::new(16);
        let v07_valid = [
            NetCommandKind::CraftRecipe { recipe_id: 14 },
            NetCommandKind::CraftRecipe { recipe_id: 21 },
            NetCommandKind::UseItem { slot: 22 },
            NetCommandKind::ContainerTransfer { container_id: 7, slot: 2, to_container: true },
            NetCommandKind::ContainerTransfer { container_id: 7, slot: 8, to_container: false },
            NetCommandKind::FarmInteract { plot_id: 9, action: 0, item_slot: 1 },
            NetCommandKind::FarmInteract { plot_id: 0, action: 3, item_slot: 0 },
            NetCommandKind::ScenarioAdvanceClimate { season: 0, season_day: 20, rain_rate_u8: 0 },
            NetCommandKind::ScenarioAdvanceClimate { season: 1, season_day: 5, rain_rate_u8: 0 },
            NetCommandKind::ScenarioAdvanceClimate { season: 1, season_day: 15, rain_rate_u8: 0 },
            NetCommandKind::ScenarioAdvanceClimate { season: 2, season_day: 3, rain_rate_u8: 200 },
            NetCommandKind::ScenarioAdvanceClimate { season: 2, season_day: 20, rain_rate_u8: 128 },
            NetCommandKind::ScenarioAdvanceClimate { season: 3, season_day: 15, rain_rate_u8: 0 },
        ];
        for (i, kind) in v07_valid.into_iter().enumerate() {
            let packet = ClientCommandPacket {
                client_seq: i as u32 + 1,
                client_tick: 50,
                kind,
            };
            assert_eq!(ClientCommandPacket::decode(&packet.encode()).unwrap(), packet);
            assert!(v07_validator.validate(packet, 50).is_ok());
        }
        let v07_invalid = [
            NetCommandKind::ContainerTransfer { container_id: 1, slot: 23, to_container: true },
            NetCommandKind::ContainerTransfer { container_id: 1, slot: 9, to_container: false },
            NetCommandKind::FarmInteract { plot_id: 1, action: 4, item_slot: 0 },
            NetCommandKind::FarmInteract { plot_id: 1, action: 0, item_slot: 23 },
            NetCommandKind::ScenarioAdvanceClimate { season: 4, season_day: 1, rain_rate_u8: 0 },
            NetCommandKind::ScenarioAdvanceClimate { season: 1, season_day: 0, rain_rate_u8: 0 },
            NetCommandKind::ScenarioAdvanceClimate { season: 0, season_day: 21, rain_rate_u8: 0 },
            NetCommandKind::ScenarioAdvanceClimate { season: 1, season_day: 16, rain_rate_u8: 0 },
            NetCommandKind::ScenarioAdvanceClimate { season: 2, season_day: 21, rain_rate_u8: 0 },
            NetCommandKind::ScenarioAdvanceClimate { season: 3, season_day: 16, rain_rate_u8: 0 },
        ];
        for (i, kind) in v07_invalid.into_iter().enumerate() {
            let packet = ClientCommandPacket {
                client_seq: i as u32 + 100,
                client_tick: 50,
                kind,
            };
            assert_eq!(
                v07_validator.validate(packet, 50),
                Err(CommandRejectReason::InvalidBounds)
            );
        }

        // Stage 4 (v0.8) commands roundtrip & strict bounds.
        let mut v08_validator = InputValidator::new(16);
        let v08_valid = [
            NetCommandKind::CraftRecipe { recipe_id: 22 },
            NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 0,
                op_kind: 1,
                item_kind: 15,
                count: 1,
                expected_version: 5,
                client_op_id: 42,
            },
            NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 8,
                op_kind: 0,
                item_kind: 51,
                count: 1,
                expected_version: 0,
                client_op_id: 99,
            },
            NetCommandKind::ReviveInteract { mode: 0, target_id: 1 },
            NetCommandKind::ReviveInteract { mode: 1, target_id: 0 },
            NetCommandKind::ScenarioRaidTrigger { action: 0, target_slot: 0 },
            NetCommandKind::ScenarioRaidTrigger { action: 4, target_slot: 3 },
        ];
        for (i, kind) in v08_valid.into_iter().enumerate() {
            let packet = ClientCommandPacket {
                client_seq: i as u32 + 1,
                client_tick: 70,
                kind,
            };
            assert_eq!(ClientCommandPacket::decode(&packet.encode()).unwrap(), packet);
            assert!(v08_validator.validate(packet, 70).is_ok());
        }
        let v08_invalid = [
            NetCommandKind::ContainerCasOp {
                container_id: 0,
                slot: 0,
                op_kind: 1,
                item_kind: 15,
                count: 1,
                expected_version: 5,
                client_op_id: 1,
            },
            NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 9,
                op_kind: 1,
                item_kind: 15,
                count: 1,
                expected_version: 5,
                client_op_id: 2,
            },
            NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 0,
                op_kind: 2,
                item_kind: 15,
                count: 1,
                expected_version: 5,
                client_op_id: 3,
            },
            NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 0,
                op_kind: 1,
                item_kind: 0,
                count: 1,
                expected_version: 5,
                client_op_id: 4,
            },
            NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 0,
                op_kind: 1,
                item_kind: 54,
                count: 1,
                expected_version: 5,
                client_op_id: 5,
            },
            NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 0,
                op_kind: 1,
                item_kind: 15,
                count: 0,
                expected_version: 5,
                client_op_id: 6,
            },
            NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 0,
                op_kind: 1,
                item_kind: 15,
                count: 41,
                expected_version: 5,
                client_op_id: 7,
            },
            NetCommandKind::ReviveInteract { mode: 2, target_id: 0 },
            NetCommandKind::ScenarioRaidTrigger { action: 5, target_slot: 0 },
            NetCommandKind::ScenarioRaidTrigger { action: 0, target_slot: 4 },
        ];
        for (i, kind) in v08_invalid.into_iter().enumerate() {
            let packet = ClientCommandPacket {
                client_seq: i as u32 + 200,
                client_tick: 70,
                kind,
            };
            assert_eq!(
                v08_validator.validate(packet, 70),
                Err(CommandRejectReason::InvalidBounds)
            );
        }
    }

    #[test]
    fn implausible_sequence_jump_does_not_poison_watermark() {
        let mut validator = InputValidator::new(8);
        assert!(validator.validate(harvest(100), 1).is_ok());
        assert_eq!(
            validator.validate(harvest(100_000), 1),
            Err(CommandRejectReason::SequenceJump)
        );
        assert!(validator.validate(harvest(101), 1).is_ok());
        assert_eq!(validator.sequence_watermark(), Some(101));
    }

    #[test]
    fn reconnect_preserves_session_and_requires_resync_when_behind() {
        let mut session = ClientSessionState::new(SessionToken(55), 2, 99, 8);
        assert!(session.validate_command(harvest(7), 3).is_ok());
        let ack = session.reconnect(
            ClientReconnect {
                session_token: 55,
                last_received_tick: 10,
            },
            200,
            100,
        );
        assert!(ack.accepted && ack.full_resync_required);
        assert_eq!(session.player_slot, 2);
        assert_eq!(session.entity_id, 99);
        assert_eq!(
            session.validate_command(harvest(7), 201),
            Err(CommandRejectReason::DuplicateOrReplayed)
        );
    }

    #[test]
    fn validator_rejects_non_finite_movement_and_command_bursts() {
        let mut validator = InputValidator::new(1);
        let invalid = ClientCommandPacket {
            client_seq: 1,
            client_tick: 1,
            kind: NetCommandKind::MoveIntent {
                x: f32::NAN,
                z: 0.0,
            },
        };
        assert_eq!(
            validator.validate(invalid, 10),
            Err(CommandRejectReason::InvalidBounds)
        );
        assert!(validator.validate(harvest(1), 10).is_ok());
        assert_eq!(
            validator.validate(harvest(2), 10),
            Err(CommandRejectReason::CommandBurst)
        );
        assert!(validator.validate(harvest(2), 11).is_ok());
        assert_eq!(validator.stats().invalid_commands_rejected, 2);
    }

    #[test]
    fn command_decoder_rejects_malformed_lengths_without_panicking() {
        for size in 0..24 {
            let bytes = vec![0xFF; size];
            let _ = ClientCommandPacket::decode(&bytes);
        }
        let mut bad = harvest(1).encode();
        bad.push(0);
        assert!(ClientCommandPacket::decode(&bad).is_err());
    }

    #[test]
    fn validated_records_wait_for_tick_boundary_drain() {
        let queue = ValidatedCommandQueue::new(1);
        let command = InputValidator::new(1)
            .validate(harvest(1), 2)
            .unwrap();
        queue.push(command.clone()).unwrap();
        let rejected = queue.push(command).unwrap_err();
        assert_eq!(rejected.client_seq, 1);
        assert_eq!(queue.drain_tick().len(), 1);
        assert!(queue.is_empty());
    }

    #[test]
    fn validator_stamps_authoritative_tick_ignoring_forged_client_tick_zero() {
        let mut validator = InputValidator::new(8);
        let forged = ClientCommandPacket {
            client_seq: 1,
            client_tick: 0,
            kind: NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 0,
                op_kind: 1,
                item_kind: 15,
                count: 1,
                expected_version: 5,
                client_op_id: 42,
            },
        };
        let validated = validator.validate(forged, 250).unwrap();
        assert_eq!(
            validated.client_tick, 250,
            "validator must stamp server authoritative_tick instead of client-supplied 0"
        );
    }
}
