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
            0..=9 => {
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
        Ok(ValidatedClientCommand {
            client_seq: packet.client_seq,
            client_tick: packet.client_tick,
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
        NetCommandKind::UseItem { slot } => *slot < 15,
        NetCommandKind::ChatPing { .. } => true,
        NetCommandKind::SmartAction | NetCommandKind::RequestSave => true,
        NetCommandKind::AttackNearest => true,
        NetCommandKind::CookpotInsert { slot } => *slot < 15,
        NetCommandKind::CraftRecipe { recipe_id } => (1..=13).contains(recipe_id),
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

        for (index, recipe_id) in [0, 14, 99].into_iter().enumerate() {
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
            kind: NetCommandKind::UseItem { slot: 15 },
        };
        assert_eq!(
            validator.validate(invalid_use_slot, 12),
            Err(CommandRejectReason::InvalidBounds)
        );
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
}
