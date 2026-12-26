//! Pure-Rust crash-safe snapshot persistence for OpenDST v0.4.
//!
//! Snapshots are captured in-memory from a consistent tick boundary so slow disk I/O
//! never holds a world lock. Disk writes use temp file + `sync_all` + atomic rename,
//! and reads strictly validate magic bytes, schema version, payload length, and CRC32.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crc32fast::Hasher;
use opendst_sim::{
    compute_legacy_world_digest, compute_world_digest, Day1World, DigestHasher, WorldDigest,
};
use opendst_world::{NetVarKind, NetVarValue, WorldConfig, WorldId, WorldState, WorldTime};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const SNAPSHOT_MAGIC: [u8; 4] = *b"ODSS";
pub const PERSISTENCE_SCHEMA_VERSION: u32 = 2;
pub const LEGACY_PERSISTENCE_SCHEMA_VERSION: u32 = 1;
pub const SNAPSHOT_HEADER_SIZE: usize = 24;
/// Magic bytes for the Day-1 survival save format.
pub const SURVIVAL_MAGIC: [u8; 4] = *b"ODSV";
/// Current Stage 9–11 (`v2.1`–`v2.3` / `full_dst`) survival save schema (`ODSV` v9).
pub const SURVIVAL_PERSISTENCE_SCHEMA_VERSION: u32 = 9;
/// Previous Stage 6 (v1.0) survival save schema (`ODSV` v8).
pub const LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V8: u32 = 8;
/// Previous Stage 5 (v0.9) survival save schema (`ODSV` v7).
pub const LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V7: u32 = 7;
/// Previous Stage 4 (v0.8) survival save schema (`ODSV` v6).
pub const LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V6: u32 = 6;
/// Previous Stage 3 (v0.7) survival save schema (`ODSV` v5).
pub const LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V5: u32 = 5;
/// Previous v0.6 survival save schema (`ODSV` v4).
pub const LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V4: u32 = 4;
/// Legacy pre-v0.6 survival save schema (`ODSV` v3).
pub const LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_VERSION: u32 = 3;
/// `magic + schema + tick + digest + payload length + CRC32`.
pub const SURVIVAL_HEADER_SIZE: usize = 40;
/// Maximum allowed `.odsv` survival save size on disk (16 MiB).
pub const MAX_ODSV_SAVE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum PersistenceError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Codec(String),
    #[error("snapshot truncated: {0} bytes")]
    Truncated(usize),
    #[error("invalid snapshot magic")]
    BadMagic,
    #[error("unsupported snapshot schema version: got {got}, expected {expected}")]
    UnsupportedSchema { got: u32, expected: u32 },
    #[error("snapshot schema mismatch: header={header}, payload={payload}")]
    SchemaMismatch { header: u32, payload: u32 },
    #[error("snapshot payload length mismatch: header={header}, actual={actual}")]
    LengthMismatch { header: usize, actual: usize },
    #[error("snapshot CRC32 mismatch: got={got:#010x}, want={want:#010x}")]
    CrcMismatch { got: u32, want: u32 },
    #[error("restored world digest mismatch: got={got}, expected={expected}")]
    DigestMismatch {
        got: WorldDigest,
        expected: WorldDigest,
    },
    #[error("snapshot writer queue is full")]
    QueueFull,
    #[error("snapshot writer worker stopped")]
    WorkerStopped,
    #[error("snapshot tick mismatch: header={header}, payload={payload}")]
    TickMismatch { header: u64, payload: u64 },
    #[error("survival save digest mismatch")]
    SurvivalDigestMismatch { got: [u8; 16], expected: [u8; 16] },
    #[error("survival save too large: {size} bytes exceeds max {max} bytes")]
    SaveTooLarge { size: u64, max: u64 },
    #[error("invalid survival world state: {0}")]
    InvalidWorldState(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotHeader {
    pub schema_version: u32,
    pub tick: u64,
    pub payload_len: u32,
    pub crc32: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntitySnapshotRecord {
    pub index: u32,
    pub generation: u32,
    pub prefab: String,
    pub pos_x: f32,
    pub pos_z: f32,
    pub vel_x: f32,
    pub vel_z: f32,
    pub dynamic: bool,
    pub native_mask: u64,
    pub health: f32,
    pub resource_charges: u16,
    #[serde(default)]
    pub sleeping: bool,
    #[serde(default)]
    pub wake_tick: u64,
    #[serde(default)]
    pub harvest_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldSnapshot {
    pub schema_version: u32,
    pub world_id: WorldId,
    pub config: WorldConfig,
    pub time: WorldTime,
    pub digest: WorldDigest,
    pub entities: Vec<EntitySnapshotRecord>,
    /// Exact SoA slot and interner image added in schema v2. Older v2 snapshots omit it.
    #[serde(default)]
    pub state: Option<WorldStateImage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldStateImage {
    pub slots: Vec<WorldSlotSnapshot>,
    pub prefab_names: Vec<String>,
    /// Slot reuse order. Snapshots created by this crate store the canonical rebuild order.
    pub free_slots: Vec<u32>,
    #[serde(default)]
    pub netvars: Vec<NetVarSnapshotRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetVarSnapshotRecord {
    pub id: u32,
    pub entity_guid: u32,
    pub name: String,
    pub kind: NetVarKind,
    pub dirty_event: Option<String>,
    pub value: NetVarValue,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldSlotSnapshot {
    pub alive: bool,
    pub dynamic: bool,
    pub generation: u32,
    pub prefab_id: u32,
    pub pos_x: f32,
    pub pos_z: f32,
    pub vel_x: f32,
    pub vel_z: f32,
    pub native_mask: u64,
    pub health: f32,
    pub resource_charges: u16,
    pub sleeping: bool,
    pub wake_tick: u64,
    pub harvest_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MultiShardSnapshot {
    pub schema_version: u32,
    pub shards: Vec<WorldSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ClusterManifest {
    schema_version: u32,
    world_digest: String,
    shards: Vec<ManifestShard>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ManifestShard {
    world_id: u32,
    file: String,
    tick: u64,
    digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryReport {
    pub corrupted_rejected: bool,
    pub last_good_preserved: bool,
    pub pre_corrupt_digest: String,
    pub recovered_digest: String,
}

enum WriterMessage {
    Write(PathBuf, WorldSnapshot),
    Flush(mpsc::SyncSender<Result<(), String>>),
    Stop,
}

/// Serial background snapshot I/O with a bounded pending queue.
pub struct BoundedSnapshotWriter {
    sender: mpsc::SyncSender<WriterMessage>,
    queued_at: Arc<Mutex<VecDeque<Instant>>>,
    queue_depth: Arc<AtomicUsize>,
    completed: Arc<AtomicU64>,
    active_since: Arc<Mutex<Option<Instant>>>,
    worker: Option<JoinHandle<()>>,
}

enum SurvivalWriterMessage {
    Write(PathBuf, Day1World),
    Stop,
}

/// Result of one queued Day-1 save attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveCompletion {
    pub server_tick: u64,
    pub saved_ok: bool,
    pub world_digest: [u8; 16],
    pub error: Option<String>,
}

/// Serial background Day-1 save I/O with a fixed four-job pending queue.
pub struct BoundedSurvivalSaveWriter {
    sender: mpsc::SyncSender<SurvivalWriterMessage>,
    completions: mpsc::Receiver<SaveCompletion>,
    worker: Option<JoinHandle<()>>,
}

/// Capture a consistent in-memory snapshot without performing any disk I/O.
pub fn capture_snapshot(world: &WorldState) -> WorldSnapshot {
    let mut entities = Vec::with_capacity(world.alive_count());
    for slot in 0..world.slot_count() {
        if world.alive[slot] == 0 {
            continue;
        }
        let prefab = world
            .prefab_name(world.prefab_ids[slot])
            .unwrap_or("")
            .to_owned();
        entities.push(EntitySnapshotRecord {
            index: slot as u32,
            generation: world.generations[slot],
            prefab,
            pos_x: world.pos_x[slot],
            pos_z: world.pos_z[slot],
            vel_x: world.vel_x[slot],
            vel_z: world.vel_z[slot],
            dynamic: world.dynamic_flag[slot] != 0,
            native_mask: world.native_masks[slot],
            health: world.health[slot],
            resource_charges: world.resource_charges[slot],
            sleeping: world.sleeping[slot] != 0,
            wake_tick: world.wake_tick[slot],
            harvest_count: world.harvest_count[slot],
        });
    }
    let slots: Vec<WorldSlotSnapshot> = (0..world.slot_count())
        .map(|slot| WorldSlotSnapshot {
            alive: world.alive[slot] != 0,
            dynamic: world.dynamic_flag[slot] != 0,
            generation: world.generations[slot],
            prefab_id: world.prefab_ids[slot],
            pos_x: world.pos_x[slot],
            pos_z: world.pos_z[slot],
            vel_x: world.vel_x[slot],
            vel_z: world.vel_z[slot],
            native_mask: world.native_masks[slot],
            health: world.health[slot],
            resource_charges: world.resource_charges[slot],
            sleeping: world.sleeping[slot] != 0,
            wake_tick: world.wake_tick[slot],
            harvest_count: world.harvest_count[slot],
        })
        .collect();
    let free_slots: Vec<u32> = (0..world.slot_count())
        .rev()
        .filter(|&slot| world.alive[slot] == 0)
        .map(|slot| slot as u32)
        .collect();
    let prefab_names = (0..world.prefab_interner().len())
        .filter_map(|id| world.prefab_name(id as u32).map(str::to_owned))
        .collect();
    let netvars = world
        .netvars()
        .iter_sorted()
        .into_iter()
        .filter_map(|(id, value)| {
            Some(NetVarSnapshotRecord {
                id: id.0,
                entity_guid: world.netvars().get_entity_guid(id)?,
                name: world.netvars().get_name(id)?.to_owned(),
                kind: world.netvars().get_kind(id)?,
                dirty_event: world.netvars().get_dirty_event(id).map(str::to_owned),
                value: value.clone(),
            })
        })
        .collect();
    WorldSnapshot {
        schema_version: PERSISTENCE_SCHEMA_VERSION,
        world_id: world.world_id(),
        config: world.config().clone(),
        time: world.time,
        digest: compute_world_digest(world),
        entities,
        state: Some(WorldStateImage {
            slots,
            prefab_names,
            free_slots,
            netvars,
        }),
    }
}

/// Restore a [`WorldState`] from a snapshot and verify the authoritative digest matches.
pub fn restore_snapshot(snapshot: &WorldSnapshot) -> Result<WorldState, PersistenceError> {
    if snapshot.schema_version != PERSISTENCE_SCHEMA_VERSION
        && snapshot.schema_version != LEGACY_PERSISTENCE_SCHEMA_VERSION
    {
        return Err(PersistenceError::UnsupportedSchema {
            got: snapshot.schema_version,
            expected: PERSISTENCE_SCHEMA_VERSION,
        });
    }
    if snapshot.schema_version == PERSISTENCE_SCHEMA_VERSION {
        if let Some(state) = snapshot.state.as_ref() {
            return restore_snapshot_state(snapshot, state);
        }
    }
    let mut world = WorldState::with_capacity(
        snapshot.world_id,
        snapshot.config.clone(),
        snapshot.entities.len(),
    );
    world.time = snapshot.time;
    for rec in &snapshot.entities {
        world.restore_entity_at(
            rec.index,
            rec.generation,
            &rec.prefab,
            rec.pos_x,
            rec.pos_z,
            rec.vel_x,
            rec.vel_z,
            rec.native_mask,
            rec.dynamic,
            rec.health,
            rec.resource_charges,
            if snapshot.schema_version == LEGACY_PERSISTENCE_SCHEMA_VERSION {
                false
            } else {
                rec.sleeping
            },
            if snapshot.schema_version == LEGACY_PERSISTENCE_SCHEMA_VERSION {
                u64::MAX
            } else {
                rec.wake_tick
            },
            if snapshot.schema_version == LEGACY_PERSISTENCE_SCHEMA_VERSION {
                0
            } else {
                rec.harvest_count
            },
        );
    }
    world.rebuild_free_list();
    world.rebuild_spatial_grid();
    let got = if snapshot.schema_version == LEGACY_PERSISTENCE_SCHEMA_VERSION {
        compute_legacy_world_digest(&world)
    } else {
        compute_world_digest(&world)
    };
    if got != snapshot.digest {
        return Err(PersistenceError::DigestMismatch {
            got,
            expected: snapshot.digest,
        });
    }
    Ok(world)
}

fn restore_netvars(
    world: &mut WorldState,
    records: &[NetVarSnapshotRecord],
) -> Result<(), PersistenceError> {
    let mut sorted: Vec<&NetVarSnapshotRecord> = records.iter().collect();
    sorted.sort_unstable_by_key(|record| record.id);
    if sorted.iter().any(|record| record.id == 0 || record.kind != record.value.kind()) {
        return Err(PersistenceError::Codec("invalid netvar ID or value kind".into()));
    }
    let mut sentinel = u32::MAX;
    while sorted.iter().any(|record| record.entity_guid == sentinel) {
        sentinel = sentinel.wrapping_sub(1);
    }
    let mut expected_id = 1u32;
    for record in sorted {
        let gap = record.id.saturating_sub(expected_id);
        if gap > 1_000_000 {
            return Err(PersistenceError::Codec("netvar ID gap exceeds restore bound".into()));
        }
        for index in 0..gap {
            let name = format!("__opendst_persist_gap_{index}");
            world
                .netvars_mut()
                .register(sentinel, name, NetVarKind::Bool, None);
        }
        let id = world.netvars_mut().register(
            record.entity_guid,
            record.name.clone(),
            record.kind,
            record.dirty_event.clone(),
        );
        if id.0 != record.id || !world.netvars_mut().set_local(id, record.value.clone()) {
            return Err(PersistenceError::Codec("netvar ID restore mismatch".into()));
        }
        expected_id = record.id.saturating_add(1);
    }
    world.netvars_mut().remove_entity(sentinel);
    Ok(())
}

fn restore_snapshot_state(
    snapshot: &WorldSnapshot,
    state: &WorldStateImage,
) -> Result<WorldState, PersistenceError> {
    let mut world = WorldState::with_capacity(
        snapshot.world_id,
        snapshot.config.clone(),
        state.slots.len(),
    );
    world.time = snapshot.time;

    // The world API interns names on restore. Seed every name first so even prefabs
    // whose entities were despawned retain their original interner ID.
    if !state.slots.is_empty() {
        for name in &state.prefab_names {
            world.restore_entity_at(0, 0, name, 0.0, 0.0, 0.0, 0.0, 0, false, 0.0, 0, false, u64::MAX, 0);
        }
    } else if !state.prefab_names.is_empty() {
        return Err(PersistenceError::Codec(
            "snapshot has prefab names but no slots".into(),
        ));
    }

    let mut expected_free: Vec<u32> = (0..state.slots.len())
        .filter(|&slot| !state.slots[slot].alive)
        .map(|slot| slot as u32)
        .collect();
    expected_free.sort_unstable_by(|a, b| b.cmp(a));
    if state.free_slots != expected_free {
        return Err(PersistenceError::Codec(
            "snapshot free-slot order does not match its dead slots".into(),
        ));
    }

    let mut dead_order = state.free_slots.clone();
    dead_order.sort_unstable_by(|a, b| b.cmp(a));
    for index in dead_order {
        let slot = &state.slots[index as usize];
        let prefab = state
            .prefab_names
            .get(slot.prefab_id as usize)
            .ok_or_else(|| PersistenceError::Codec("slot prefab ID out of range".into()))?;
        let staged_generation = slot.generation.wrapping_sub(1);
        world.restore_entity_at(
            index,
            staged_generation,
            prefab,
            slot.pos_x,
            slot.pos_z,
            slot.vel_x,
            slot.vel_z,
            slot.native_mask,
            slot.dynamic,
            slot.health,
            slot.resource_charges,
            slot.sleeping,
            slot.wake_tick,
            slot.harvest_count,
        );
        if !world.despawn_entity(opendst_world::EntityId::new(index, staged_generation)) {
            return Err(PersistenceError::Codec("could not restore dead slot".into()));
        }
    }

    for (index, slot) in state.slots.iter().enumerate().filter(|(_, slot)| slot.alive) {
        let prefab = state
            .prefab_names
            .get(slot.prefab_id as usize)
            .ok_or_else(|| PersistenceError::Codec("slot prefab ID out of range".into()))?;
        world.restore_entity_at(
            index as u32,
            slot.generation,
            prefab,
            slot.pos_x,
            slot.pos_z,
            slot.vel_x,
            slot.vel_z,
            slot.native_mask,
            slot.dynamic,
            slot.health,
            slot.resource_charges,
            slot.sleeping,
            slot.wake_tick,
            slot.harvest_count,
        );
    }
    world.rebuild_spatial_grid();
    restore_netvars(&mut world, &state.netvars)?;
    let got = if snapshot.schema_version == LEGACY_PERSISTENCE_SCHEMA_VERSION {
        compute_legacy_world_digest(&world)
    } else {
        compute_world_digest(&world)
    };
    if got != snapshot.digest {
        return Err(PersistenceError::DigestMismatch {
            got,
            expected: snapshot.digest,
        });
    }
    Ok(world)
}

fn crc32_of(payload: &[u8]) -> u32 {
    let mut hasher = Hasher::new();
    hasher.update(payload);
    hasher.finalize()
}

fn encode_day1_save(world: &Day1World) -> Result<(Vec<u8>, [u8; 16]), PersistenceError> {
    let payload =
        serde_json::to_vec(world).map_err(|error| PersistenceError::Codec(error.to_string()))?;
    let payload_len =
        u32::try_from(payload.len()).map_err(|_| PersistenceError::Codec("payload > 4GiB".into()))?;
    let digest = world.survival_digest();
    let crc32 = crc32_of(&payload);
    let mut bytes = Vec::with_capacity(SURVIVAL_HEADER_SIZE + payload.len());
    bytes.extend_from_slice(&SURVIVAL_MAGIC);
    bytes.extend_from_slice(&SURVIVAL_PERSISTENCE_SCHEMA_VERSION.to_le_bytes());
    bytes.extend_from_slice(&world.tick.to_le_bytes());
    bytes.extend_from_slice(&digest);
    bytes.extend_from_slice(&payload_len.to_le_bytes());
    bytes.extend_from_slice(&crc32.to_le_bytes());
    bytes.extend_from_slice(&payload);
    Ok((bytes, digest))
}

fn read_bounded_odsv(path: &Path) -> Result<Vec<u8>, PersistenceError> {
    let size = fs::metadata(path)?.len();
    if size > MAX_ODSV_SAVE_BYTES {
        return Err(PersistenceError::SaveTooLarge {
            size,
            max: MAX_ODSV_SAVE_BYTES,
        });
    }
    Ok(fs::read(path)?)
}

fn decode_day1_save_verified(bytes: &[u8]) -> Result<(Day1World, [u8; 16]), PersistenceError> {
    if bytes.len() as u64 > MAX_ODSV_SAVE_BYTES {
        return Err(PersistenceError::SaveTooLarge {
            size: bytes.len() as u64,
            max: MAX_ODSV_SAVE_BYTES,
        });
    }
    if bytes.len() < SURVIVAL_HEADER_SIZE {
        return Err(PersistenceError::Truncated(bytes.len()));
    }
    if bytes[..4] != SURVIVAL_MAGIC {
        return Err(PersistenceError::BadMagic);
    }
    let schema_version = u32::from_le_bytes(bytes[4..8].try_into().expect("fixed header range"));
    if schema_version != SURVIVAL_PERSISTENCE_SCHEMA_VERSION
        && schema_version != LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V8
        && schema_version != LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V7
        && schema_version != LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V6
        && schema_version != LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V5
        && schema_version != LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V4
        && schema_version != LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_VERSION
    {
        return Err(PersistenceError::UnsupportedSchema {
            got: schema_version,
            expected: SURVIVAL_PERSISTENCE_SCHEMA_VERSION,
        });
    }
    let header_tick = u64::from_le_bytes(bytes[8..16].try_into().expect("fixed header range"));
    let expected_digest: [u8; 16] = bytes[16..32].try_into().expect("fixed header range");
    let payload_len = u32::from_le_bytes(bytes[32..36].try_into().expect("fixed header range"));
    let expected_crc = u32::from_le_bytes(bytes[36..40].try_into().expect("fixed header range"));
    let payload = &bytes[SURVIVAL_HEADER_SIZE..];
    if payload.len() != payload_len as usize {
        return Err(PersistenceError::LengthMismatch {
            header: payload_len as usize,
            actual: payload.len(),
        });
    }
    let got_crc = crc32_of(payload);
    if got_crc != expected_crc {
        return Err(PersistenceError::CrcMismatch {
            got: got_crc,
            want: expected_crc,
        });
    }
    let world: Day1World = serde_json::from_slice(payload)
        .map_err(|error| PersistenceError::Codec(error.to_string()))?;
    world
        .validate_invariants()
        .map_err(PersistenceError::InvalidWorldState)?;
    let got_digest = if schema_version == LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_VERSION {
        world.survival_digest_v3()
    } else if schema_version == LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V4 {
        world.survival_digest_v4()
    } else if schema_version == LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V5 {
        world.survival_digest_v5()
    } else if schema_version == LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V6 {
        world.survival_digest_v6()
    } else if schema_version == LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V7 {
        world.survival_digest_v7()
    } else {
        world.survival_digest()
    };
    if got_digest != expected_digest {
        return Err(PersistenceError::SurvivalDigestMismatch {
            got: got_digest,
            expected: expected_digest,
        });
    }
    if world.tick != header_tick {
        return Err(PersistenceError::TickMismatch {
            header: header_tick,
            payload: world.tick,
        });
    }
    Ok((world, got_digest))
}

fn survival_backup_path(path: &Path) -> PathBuf {
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("survival.save");
    path.with_file_name(format!("{name}.bak"))
}

/// Persist a complete Day-1 survival world and return its verified payload digest.
pub fn write_day1_save_atomic(
    path: impl AsRef<Path>,
    world: &Day1World,
) -> Result<[u8; 16], PersistenceError> {
    let path = path.as_ref();
    let (bytes, digest) = encode_day1_save(world)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    if path.is_file() {
        if let Ok(existing) = read_bounded_odsv(path) {
            if decode_day1_save_verified(&existing).is_ok() {
                atomic_write_bytes(&survival_backup_path(path), &existing)?;
            }
        }
    }
    atomic_write_bytes(path, &bytes)?;
    Ok(digest)
}

/// Load and verify a Day-1 save, returning `(world, used_backup)` if `.bak` fallback was required.
pub fn load_day1_save_verified_with_status(
    path: impl AsRef<Path>,
) -> Result<(Day1World, bool), PersistenceError> {
    let path = path.as_ref();
    let primary_result = read_bounded_odsv(path)
        .and_then(|bytes| decode_day1_save_verified(&bytes).map(|(world, _)| world));
    match primary_result {
        Ok(world) => Ok((world, false)),
        Err(primary_error) => {
            let backup = survival_backup_path(path);
            match read_bounded_odsv(&backup) {
                Ok(bytes) => match decode_day1_save_verified(&bytes) {
                    Ok((world, _)) => {
                        eprintln!(
                            "opendst-persistence warning: primary Day-1 save {} failed ({primary_error}); recovered from backup {}",
                            path.display(),
                            backup.display()
                        );
                        Ok((world, true))
                    }
                    Err(_) => Err(primary_error),
                },
                Err(_) => Err(primary_error),
            }
        }
    }
}

/// Load and verify a Day-1 save, falling back to its `.bak` copy on any primary error.
pub fn load_day1_save_verified(path: impl AsRef<Path>) -> Result<Day1World, PersistenceError> {
    load_day1_save_verified_with_status(path).map(|(world, _)| world)
}

pub fn encode_snapshot(snapshot: &WorldSnapshot) -> Result<(SnapshotHeader, Vec<u8>), PersistenceError> {
    if snapshot.schema_version != PERSISTENCE_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedSchema {
            got: snapshot.schema_version,
            expected: PERSISTENCE_SCHEMA_VERSION,
        });
    }
    let payload =
        serde_json::to_vec(snapshot).map_err(|e| PersistenceError::Codec(e.to_string()))?;
    let payload_len =
        u32::try_from(payload.len()).map_err(|_| PersistenceError::Codec("payload > 4GiB".into()))?;
    let crc32 = crc32_of(&payload);
    let header = SnapshotHeader {
        schema_version: snapshot.schema_version,
        tick: snapshot.time.tick,
        payload_len,
        crc32,
    };

    let mut out = Vec::with_capacity(SNAPSHOT_HEADER_SIZE + payload.len());
    out.extend_from_slice(&SNAPSHOT_MAGIC);
    out.extend_from_slice(&header.schema_version.to_le_bytes());
    out.extend_from_slice(&header.tick.to_le_bytes());
    out.extend_from_slice(&header.payload_len.to_le_bytes());
    out.extend_from_slice(&header.crc32.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok((header, out))
}

pub fn decode_snapshot_verified(
    bytes: &[u8],
) -> Result<(SnapshotHeader, WorldSnapshot), PersistenceError> {
    if bytes.len() < SNAPSHOT_HEADER_SIZE {
        return Err(PersistenceError::Truncated(bytes.len()));
    }
    if bytes[0..4] != SNAPSHOT_MAGIC {
        return Err(PersistenceError::BadMagic);
    }
    let schema_version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if schema_version != PERSISTENCE_SCHEMA_VERSION
        && schema_version != LEGACY_PERSISTENCE_SCHEMA_VERSION
    {
        return Err(PersistenceError::UnsupportedSchema {
            got: schema_version,
            expected: PERSISTENCE_SCHEMA_VERSION,
        });
    }
    let tick = u64::from_le_bytes([
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15],
    ]);
    let payload_len = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let got_crc = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    let payload = &bytes[SNAPSHOT_HEADER_SIZE..];
    if payload.len() != payload_len as usize {
        return Err(PersistenceError::LengthMismatch {
            header: payload_len as usize,
            actual: payload.len(),
        });
    }
    let want_crc = crc32_of(payload);
    if got_crc != want_crc {
        return Err(PersistenceError::CrcMismatch {
            got: got_crc,
            want: want_crc,
        });
    }
    let snapshot: WorldSnapshot =
        serde_json::from_slice(payload).map_err(|e| PersistenceError::Codec(e.to_string()))?;
    if snapshot.schema_version != PERSISTENCE_SCHEMA_VERSION
        && snapshot.schema_version != LEGACY_PERSISTENCE_SCHEMA_VERSION
    {
        return Err(PersistenceError::UnsupportedSchema {
            got: snapshot.schema_version,
            expected: PERSISTENCE_SCHEMA_VERSION,
        });
    }
    if snapshot.schema_version != schema_version {
        return Err(PersistenceError::SchemaMismatch {
            header: schema_version,
            payload: snapshot.schema_version,
        });
    }
    if tick != snapshot.time.tick {
        return Err(PersistenceError::TickMismatch {
            header: tick,
            payload: snapshot.time.tick,
        });
    }
    Ok((
        SnapshotHeader {
            schema_version,
            tick,
            payload_len,
            crc32: got_crc,
        },
        snapshot,
    ))
}

/// Write a snapshot atomically using a sibling temp file, `sync_all`, and rename.
pub fn write_snapshot_atomic(
    path: &Path,
    snapshot: &WorldSnapshot,
) -> Result<SnapshotHeader, PersistenceError> {
    let (header, bytes) = encode_snapshot(snapshot)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("snapshot.odss");
    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);
    let temp_id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
    let tmp_path = path.with_file_name(format!(
        "{file_name}.tmp.{}.{}",
        std::process::id(),
        temp_id
    ));
    let write_res = (|| -> Result<(), PersistenceError> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res?;
    Ok(header)
}

pub fn load_snapshot_verified(
    path: &Path,
) -> Result<(SnapshotHeader, WorldSnapshot), PersistenceError> {
    let bytes = fs::read(path)?;
    decode_snapshot_verified(&bytes)
}

impl BoundedSnapshotWriter {
    pub fn new(max_pending: usize) -> Self {
        let (sender, receiver) = mpsc::sync_channel(max_pending.max(1));
        let queued_at = Arc::new(Mutex::new(VecDeque::new()));
        let queue_depth = Arc::new(AtomicUsize::new(0));
        let completed = Arc::new(AtomicU64::new(0));
        let last_error = Arc::new(Mutex::new(None));
        let active_since = Arc::new(Mutex::new(None));
        let worker_queued = Arc::clone(&queued_at);
        let worker_depth = Arc::clone(&queue_depth);
        let worker_completed = Arc::clone(&completed);
        let worker_error = Arc::clone(&last_error);
        let worker_active = Arc::clone(&active_since);
        let worker = thread::Builder::new()
            .name("opendst-snapshot-writer".into())
            .spawn(move || {
                while let Ok(message) = receiver.recv() {
                    match message {
                        WriterMessage::Write(path, snapshot) => {
                            worker_queued
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .pop_front();
                            *worker_active
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                Some(Instant::now());
                            match write_snapshot_atomic(&path, &snapshot) {
                                Ok(_) => {
                                    worker_completed.fetch_add(1, Ordering::Relaxed);
                                }
                                Err(error) => {
                                    *worker_error
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                        Some(error.to_string());
                                }
                            }
                            *worker_active
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                            worker_depth.fetch_sub(1, Ordering::AcqRel);
                        }
                        WriterMessage::Flush(reply) => {
                            let error = worker_error
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .take();
                            let _ = reply.send(error.map_or(Ok(()), Err));
                        }
                        WriterMessage::Stop => break,
                    }
                }
            })
            .expect("failed to start bounded snapshot writer thread");
        Self {
            sender,
            queued_at,
            queue_depth,
            completed,
            active_since,
            worker: Some(worker),
        }
    }

    pub fn enqueue(&self, path: impl AsRef<Path>, snapshot: WorldSnapshot) -> Result<(), PersistenceError> {
        let mut queued_at = self
            .queued_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        queued_at.push_back(Instant::now());
        self.queue_depth.fetch_add(1, Ordering::AcqRel);
        match self
            .sender
            .try_send(WriterMessage::Write(path.as_ref().to_owned(), snapshot))
        {
            Ok(()) => {
                Ok(())
            }
            Err(mpsc::TrySendError::Full(_)) => {
                queued_at.pop_back();
                self.queue_depth.fetch_sub(1, Ordering::AcqRel);
                Err(PersistenceError::QueueFull)
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                queued_at.pop_back();
                self.queue_depth.fetch_sub(1, Ordering::AcqRel);
                Err(PersistenceError::WorkerStopped)
            }
        }
    }

    pub fn queue_depth(&self) -> usize {
        self.queue_depth.load(Ordering::Acquire)
    }

    pub fn oldest_wait_us(&self) -> u64 {
        let waiting = self
            .queued_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .front()
            .map(|instant| instant.elapsed().as_micros().min(u64::MAX as u128) as u64)
            .unwrap_or(0);
        let active = self
            .active_since
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .map(|instant| instant.elapsed().as_micros().min(u64::MAX as u128) as u64)
            .unwrap_or(0);
        waiting.max(active)
    }

    pub fn completed_count(&self) -> u64 {
        self.completed.load(Ordering::Relaxed)
    }

    pub fn flush_all(&self) -> Result<(), PersistenceError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.sender
            .send(WriterMessage::Flush(reply_tx))
            .map_err(|_| PersistenceError::WorkerStopped)?;
        reply_rx
            .recv()
            .map_err(|_| PersistenceError::WorkerStopped)?
            .map_err(PersistenceError::Codec)
    }
}

impl BoundedSurvivalSaveWriter {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::sync_channel(4);
        let (completion_sender, completions) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("opendst-survival-save-writer".into())
            .spawn(move || {
                while let Ok(message) = receiver.recv() {
                    match message {
                        SurvivalWriterMessage::Write(path, world) => {
                            let error = match write_day1_save_atomic(&path, &world) {
                                Ok(_) => None,
                                Err(error) => {
                                    eprintln!(
                                        "opendst-persistence: async Day-1 save failed for {} at tick {}: {error}",
                                        path.display(),
                                        world.tick
                                    );
                                    Some(error.to_string())
                                }
                            };
                            let completion = SaveCompletion {
                                server_tick: world.tick,
                                saved_ok: error.is_none(),
                                world_digest: world.survival_digest(),
                                error,
                            };
                            if completion_sender.send(completion).is_err() {
                                break;
                            }
                        }
                        SurvivalWriterMessage::Stop => break,
                    }
                }
            })
            .expect("failed to start bounded survival save writer thread");
        Self {
            sender,
            completions,
            worker: Some(worker),
        }
    }

    /// Queue a cloned world for persistence without waiting for queue capacity.
    pub fn enqueue(
        &self,
        path: impl AsRef<Path>,
        world: &Day1World,
    ) -> Result<(), PersistenceError> {
        match self.sender.try_send(SurvivalWriterMessage::Write(
            path.as_ref().to_owned(),
            world.clone(),
        )) {
            Ok(()) => Ok(()),
            Err(mpsc::TrySendError::Full(_)) => Err(PersistenceError::QueueFull),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(PersistenceError::WorkerStopped),
        }
    }

    /// Return the next completed save, if the worker has one ready.
    pub fn poll_completion(&self) -> Option<SaveCompletion> {
        self.completions.try_recv().ok()
    }

    /// Drain all save completions currently available from the worker.
    pub fn drain_completions(&self) -> Vec<SaveCompletion> {
        self.completions.try_iter().collect()
    }
}

impl Default for BoundedSurvivalSaveWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BoundedSurvivalSaveWriter {
    fn drop(&mut self) {
        let _ = self.sender.send(SurvivalWriterMessage::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for BoundedSnapshotWriter {
    fn drop(&mut self) {
        let _ = self.sender.send(WriterMessage::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn combined_snapshot_digest(snapshot: &MultiShardSnapshot) -> WorldDigest {
    let mut shards: Vec<&WorldSnapshot> = snapshot.shards.iter().collect();
    shards.sort_by_key(|shard| shard.world_id);
    let mut hasher = DigestHasher::new();
    hasher.write_u32(snapshot.schema_version);
    hasher.write_u64(shards.len() as u64);
    for shard in shards {
        hasher.write_u32(shard.world_id.0);
        hasher.write_u64(shard.time.tick);
        hasher.write_u64(shard.digest.lo);
        hasher.write_u64(shard.digest.hi);
    }
    hasher.finish()
}

fn manifest_for(snapshot: &MultiShardSnapshot) -> ClusterManifest {
    let mut shards: Vec<&WorldSnapshot> = snapshot.shards.iter().collect();
    shards.sort_by_key(|shard| shard.world_id);
    ClusterManifest {
        schema_version: snapshot.schema_version,
        world_digest: combined_snapshot_digest(snapshot).to_hex(),
        shards: shards
            .into_iter()
            .map(|shard| ManifestShard {
                world_id: shard.world_id.0,
                file: format!("shard_{}.odss", shard.world_id.0),
                tick: shard.time.tick,
                digest: shard.digest.to_hex(),
            })
            .collect(),
    }
}

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), PersistenceError> {
    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("file");
    let temp_id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_file_name(format!("{name}.tmp.{}.{}", std::process::id(), temp_id));
    let result = (|| -> Result<(), PersistenceError> {
        let mut file = File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn atomic_copy(source: &Path, destination: &Path) -> Result<(), PersistenceError> {
    let bytes = fs::read(source)?;
    atomic_write_bytes(destination, &bytes)
}

fn shard_backup_path(path: &Path) -> PathBuf {
    let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or("snapshot.odss");
    path.with_file_name(format!("{file_name}.bak"))
}

fn shard_next_backup_path(path: &Path) -> PathBuf {
    let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or("snapshot.odss");
    path.with_file_name(format!("{file_name}.bak.next"))
}

/// Commit all shard files before atomically publishing the cluster manifest.
pub fn write_multi_shard_atomic(
    dir: &Path,
    snapshot: &MultiShardSnapshot,
) -> Result<(), PersistenceError> {
    if snapshot.schema_version != PERSISTENCE_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedSchema {
            got: snapshot.schema_version,
            expected: PERSISTENCE_SCHEMA_VERSION,
        });
    }
    if snapshot.shards.is_empty() {
        return Err(PersistenceError::Codec("multi-shard snapshot is empty".into()));
    }
    let mut ids = std::collections::BTreeSet::new();
    for shard in &snapshot.shards {
        if !ids.insert(shard.world_id.0) {
            return Err(PersistenceError::Codec("duplicate world ID in multi-shard snapshot".into()));
        }
        let _ = encode_snapshot(shard)?;
        restore_snapshot(shard)?;
    }
    fs::create_dir_all(dir)?;
    let manifest = manifest_for(snapshot);
    for shard in &snapshot.shards {
        let path = dir.join(format!("shard_{}.odss", shard.world_id.0));
        if path.is_file() {
            atomic_copy(&path, &shard_backup_path(&path))?;
        }
        write_snapshot_atomic(&path, shard)?;
    }
    let manifest_path = dir.join("cluster_manifest.json");
    if manifest_path.is_file() {
        atomic_copy(&manifest_path, &shard_backup_path(&manifest_path))?;
    }
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| PersistenceError::Codec(error.to_string()))?;
    for shard in &snapshot.shards {
        let path = dir.join(format!("shard_{}.odss", shard.world_id.0));
        atomic_copy(&path, &shard_next_backup_path(&path))?;
    }
    atomic_write_bytes(&shard_next_backup_path(&manifest_path), &bytes)?;
    atomic_write_bytes(&manifest_path, &bytes)?;

    // Promote the staged copy after the manifest commit. The `.bak.next` files also
    // remain valid recovery candidates if a crash interrupts this promotion loop.
    for shard in &snapshot.shards {
        let path = dir.join(format!("shard_{}.odss", shard.world_id.0));
        fs::rename(shard_next_backup_path(&path), shard_backup_path(&path))?;
    }
    fs::rename(
        shard_next_backup_path(&manifest_path),
        shard_backup_path(&manifest_path),
    )?;
    Ok(())
}

fn parse_manifest(path: &Path) -> Result<ClusterManifest, PersistenceError> {
    let bytes = fs::read(path)?;
    serde_json::from_slice(&bytes).map_err(|error| PersistenceError::Codec(error.to_string()))
}

fn load_manifest_shard(
    dir: &Path,
    manifest_shard: &ManifestShard,
) -> Result<WorldSnapshot, PersistenceError> {
    let expected_name = format!("shard_{}.odss", manifest_shard.world_id);
    if manifest_shard.file != expected_name {
        return Err(PersistenceError::Codec("unsafe shard path in cluster manifest".into()));
    }
    let primary = dir.join(&manifest_shard.file);
    let backup = shard_backup_path(&primary);
    let next_backup = shard_next_backup_path(&primary);
    let expected_digest = &manifest_shard.digest;
    for path in [&primary, &backup, &next_backup] {
        if let Ok((header, shard)) = load_snapshot_verified(path) {
            if header.tick == manifest_shard.tick
                && shard.world_id.0 == manifest_shard.world_id
                && shard.digest.to_hex() == *expected_digest
                && restore_snapshot(&shard).is_ok()
            {
                return Ok(shard);
            }
        }
    }
    Err(PersistenceError::Codec(format!(
        "no valid committed copy of shard {}",
        manifest_shard.world_id
    )))
}

fn committed_file_matches(path: &Path, expected: &ManifestShard) -> bool {
    load_snapshot_verified(path).is_ok_and(|(header, snapshot)| {
        header.tick == expected.tick
            && snapshot.world_id.0 == expected.world_id
            && snapshot.digest.to_hex() == expected.digest
            && restore_snapshot(&snapshot).is_ok()
    })
}

fn load_manifest_snapshot(
    dir: &Path,
    manifest: &ClusterManifest,
) -> Result<MultiShardSnapshot, PersistenceError> {
    if manifest.schema_version != PERSISTENCE_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedSchema {
            got: manifest.schema_version,
            expected: PERSISTENCE_SCHEMA_VERSION,
        });
    }
    if manifest.shards.is_empty() {
        return Err(PersistenceError::Codec("cluster manifest contains no shards".into()));
    }
    let mut shards = Vec::with_capacity(manifest.shards.len());
    let mut seen = std::collections::BTreeSet::new();
    for item in &manifest.shards {
        if !seen.insert(item.world_id) {
            return Err(PersistenceError::Codec("duplicate world ID in cluster manifest".into()));
        }
        shards.push(load_manifest_shard(dir, item)?);
    }
    let snapshot = MultiShardSnapshot {
        schema_version: manifest.schema_version,
        shards,
    };
    let digest = combined_snapshot_digest(&snapshot).to_hex();
    if digest != manifest.world_digest {
        return Err(PersistenceError::Codec(format!(
            "cluster digest mismatch: got={digest}, expected={}",
            manifest.world_digest
        )));
    }
    Ok(snapshot)
}

pub fn load_multi_shard_verified(dir: &Path) -> Result<MultiShardSnapshot, PersistenceError> {
    let path = dir.join("cluster_manifest.json");
    let backup = shard_backup_path(&path);
    let mut errors = Vec::new();
    for manifest_path in [&path, &backup] {
        match parse_manifest(manifest_path).and_then(|manifest| load_manifest_snapshot(dir, &manifest)) {
            Ok(snapshot) => return Ok(snapshot),
            Err(error) => errors.push(error.to_string()),
        }
    }
    Err(PersistenceError::Codec(format!(
        "no valid committed cluster manifest: {}",
        errors.join("; ")
    )))
}

/// Scan crash leftovers, reject invalid temporary/snapshot files, and load one committed set.
pub fn verify_and_recover_dir(dir: &Path) -> Result<RecoveryReport, PersistenceError> {
    let manifest_path = dir.join("cluster_manifest.json");
    if !manifest_path.is_file() && !shard_backup_path(&manifest_path).is_file() {
        return Err(PersistenceError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "cluster manifest not found",
        )));
    }
    let mut corrupted_rejected = parse_manifest(&manifest_path).is_err();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".tmp") || name.contains(".tmp.") {
            if load_snapshot_verified(&path).is_err() {
                corrupted_rejected = true;
            }
        } else if name.ends_with(".odss") {
            if load_snapshot_verified(&path).is_err() {
                corrupted_rejected = true;
            }
        }
    }
    let recovered = load_multi_shard_verified(dir)?;
    let recovered_digest = combined_snapshot_digest(&recovered).to_hex();
    let current_manifest = parse_manifest(&manifest_path).ok();
    if let Some(manifest) = current_manifest.as_ref() {
        if manifest.world_digest != recovered_digest {
            corrupted_rejected = true;
        }
        for expected in &manifest.shards {
            if expected.file != format!("shard_{}.odss", expected.world_id)
                || !committed_file_matches(&dir.join(&expected.file), expected)
            {
                corrupted_rejected = true;
            }
        }
    }
    let pre_corrupt_digest = current_manifest
        .filter(|manifest| manifest.world_digest == recovered_digest)
        .or_else(|| parse_manifest(&shard_backup_path(&manifest_path)).ok())
        .map(|manifest| manifest.world_digest)
        .unwrap_or_else(|| recovered_digest.clone());
    Ok(RecoveryReport {
        corrupted_rejected,
        last_good_preserved: recovered_digest == pre_corrupt_digest,
        pre_corrupt_digest,
        recovered_digest,
    })
}

pub fn migrate_v1_to_v2(snapshot: &WorldSnapshot) -> Result<WorldSnapshot, PersistenceError> {
    if snapshot.schema_version != LEGACY_PERSISTENCE_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedSchema {
            got: snapshot.schema_version,
            expected: LEGACY_PERSISTENCE_SCHEMA_VERSION,
        });
    }
    let restored = restore_snapshot(snapshot)?;
    Ok(capture_snapshot(&restored))
}

pub fn rollback_v2_to_v1_metadata(snapshot: &WorldSnapshot) -> Result<WorldSnapshot, PersistenceError> {
    if snapshot.schema_version != PERSISTENCE_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedSchema {
            got: snapshot.schema_version,
            expected: PERSISTENCE_SCHEMA_VERSION,
        });
    }
    let restored = restore_snapshot(snapshot)?;
    let mut legacy = capture_snapshot(&restored);
    legacy.schema_version = LEGACY_PERSISTENCE_SCHEMA_VERSION;
    legacy.digest = compute_legacy_world_digest(&restored);
    legacy.state = None;
    for entity in &mut legacy.entities {
        entity.sleeping = false;
        entity.wake_tick = u64::MAX;
        entity.harvest_count = 0;
    }
    Ok(legacy)
}

pub fn load_snapshot_version_checked(
    path: &Path,
    expected_version: u32,
) -> Result<WorldSnapshot, PersistenceError> {
    let (header, snapshot) = load_snapshot_verified(path)?;
    if header.schema_version != expected_version {
        return Err(PersistenceError::UnsupportedSchema {
            got: header.schema_version,
            expected: expected_version,
        });
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_sim::{build_thread_pool, SimEngine, ThreadBudget};
    use opendst_world::{NativeComponentKind, NativeComponentMask, ShardKind};

    fn sample_world() -> WorldState {
        let mut world = WorldState::new(
            WorldId(3),
            WorldConfig {
                shard_kind: ShardKind::Master,
                name: "persist-test".into(),
                seed: 99,
            },
        );
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let a = world.spawn_entity_full("wilson", 1.5, -2.5, 3.0, 1.0, mask, true, 150.0, 2);
        assert!(world.set_sleeping(a, true, 12));
        let a_slot = world.resolve_slot(a).unwrap();
        world.harvest_count[a_slot] = 3;
        let _b = world.spawn_entity_full("evergreen", 10.0, 12.0, 0.0, 0.0, mask, false, 100.0, 0);
        let c = world.spawn_entity_full("rabbit", -4.0, 5.0, -1.0, 2.0, mask, true, 25.0, 0);
        world.despawn_entity(c);
        let _d = world.spawn_entity_full("beefalo", 20.0, -8.0, 0.5, 0.5, mask, true, 500.0, 1);
        let pool = build_thread_pool(ThreadBudget::new(1)).unwrap();
        let engine = SimEngine::new();
        engine.step_tick(&mut world, 1.0 / 30.0, &[], &pool, 10.0, 1);
        assert!(world.is_alive(a));
        world
    }

    fn day1_test_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("opendst-v05-day1-{name}-{}.odsv", std::process::id()))
    }

    fn remove_day1_test_files(path: &Path) {
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(survival_backup_path(path));
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("survival.save");
        let _ = fs::remove_file(path.with_file_name(format!("{name}.tmp")));
    }

    fn encode_legacy_day1_v3(world: &Day1World) -> Vec<u8> {
        let mut payload_value = serde_json::to_value(world).unwrap();
        let root = payload_value.as_object_mut().unwrap();
        root.remove("scenario");
        root.remove("v07");
        let players = payload_value["players"].as_array_mut().unwrap();
        for player in players {
            let obj = player.as_object_mut().unwrap();
            for key in [
                "body_item",
                "body_uses",
                "attack_cooldown_s",
                "kills",
                "prototyped_mask",
                "temperature_c",
                "wetness",
                "head_item",
                "head_uses",
                "backpack_slots",
                "biomes_visited_mask",
                "current_tile_id",
                "prototyped_mask_v07",
            ] {
                obj.remove(key);
            }
            for slot in player["slots"].as_array_mut().unwrap() {
                slot.as_object_mut().unwrap().remove("freshness_permille");
                slot.as_object_mut().unwrap().remove("freshness_remainder");
            }
            player["hands"]
                .as_object_mut()
                .unwrap()
                .remove("freshness_permille");
            player["hands"]
                .as_object_mut()
                .unwrap()
                .remove("freshness_remainder");
        }
        let payload = serde_json::to_vec(&payload_value).unwrap();
        let payload_len = u32::try_from(payload.len()).unwrap();
        let digest = world.survival_digest_v3();
        let mut bytes = Vec::with_capacity(SURVIVAL_HEADER_SIZE + payload.len());
        bytes.extend_from_slice(&SURVIVAL_MAGIC);
        bytes.extend_from_slice(&LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_VERSION.to_le_bytes());
        bytes.extend_from_slice(&world.tick.to_le_bytes());
        bytes.extend_from_slice(&digest);
        bytes.extend_from_slice(&payload_len.to_le_bytes());
        bytes.extend_from_slice(&crc32_of(&payload).to_le_bytes());
        bytes.extend_from_slice(&payload);
        bytes
    }

    fn encode_legacy_day1_v4(world: &Day1World) -> Vec<u8> {
        let mut payload_value = serde_json::to_value(world).unwrap();
        let root = payload_value.as_object_mut().unwrap();
        root.remove("scenario");
        root.remove("v07");
        let players = payload_value["players"].as_array_mut().unwrap();
        for player in players {
            let obj = player.as_object_mut().unwrap();
            for key in [
                "temperature_c",
                "wetness",
                "head_item",
                "head_uses",
                "backpack_slots",
                "biomes_visited_mask",
                "current_tile_id",
                "prototyped_mask_v07",
            ] {
                obj.remove(key);
            }
        }
        if let Some(entities) = payload_value["entities"].as_array_mut() {
            for ent in entities {
                if let Some(kind) = ent.get_mut("kind").and_then(|k| k.as_object_mut()) {
                    for mob_key in ["Spider", "Pigman", "Hound"] {
                        if let Some(mob) = kind.get_mut(mob_key).and_then(|m| m.as_object_mut()) {
                            if let Some(brain) = mob.get_mut("brain").and_then(|b| b.as_object_mut()) {
                                brain.remove("provoked_by_player");
                            }
                        }
                    }
                }
            }
        }
        let payload = serde_json::to_vec(&payload_value).unwrap();
        let payload_len = u32::try_from(payload.len()).unwrap();
        let digest = world.survival_digest_v4();
        let mut bytes = Vec::with_capacity(SURVIVAL_HEADER_SIZE + payload.len());
        bytes.extend_from_slice(&SURVIVAL_MAGIC);
        bytes.extend_from_slice(&LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V4.to_le_bytes());
        bytes.extend_from_slice(&world.tick.to_le_bytes());
        bytes.extend_from_slice(&digest);
        bytes.extend_from_slice(&payload_len.to_le_bytes());
        bytes.extend_from_slice(&crc32_of(&payload).to_le_bytes());
        bytes.extend_from_slice(&payload);
        bytes
    }

    #[test]
    fn day1_save_roundtrip_preserves_world_and_digest() {
        let path = day1_test_path("roundtrip");
        remove_day1_test_files(&path);
        let mut world = Day1World::new_day1_clearing(0x51A7);
        world.tick = 37;
        let expected_digest = world.survival_digest();

        let digest = write_day1_save_atomic(&path, &world).unwrap();
        assert_eq!(digest, expected_digest);
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], &SURVIVAL_MAGIC);
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            SURVIVAL_PERSISTENCE_SCHEMA_VERSION
        );
        assert_eq!(load_day1_save_verified(&path).unwrap(), world);
        remove_day1_test_files(&path);
    }

    #[test]
    fn day1_save_recovers_from_corrupt_primary_using_backup() {
        let path = day1_test_path("fallback");
        remove_day1_test_files(&path);
        let previous = Day1World::new_day1_clearing(101);
        let current = Day1World::new_day1_clearing(202);
        write_day1_save_atomic(&path, &previous).unwrap();
        write_day1_save_atomic(&path, &current).unwrap();
        assert!(survival_backup_path(&path).is_file());
        let temp = path.with_file_name(format!(
            "{}.tmp",
            path.file_name().unwrap().to_string_lossy()
        ));
        fs::write(&temp, b"corrupt temp save").unwrap();

        fs::write(&path, b"corrupt primary save").unwrap();
        let (loaded, used_backup) = load_day1_save_verified_with_status(&path).unwrap();
        assert!(used_backup);
        assert_eq!(loaded, previous);
        remove_day1_test_files(&path);
    }

    #[test]
    fn day1_save_ignores_corrupt_backup_when_primary_is_valid() {
        let path = day1_test_path("bad-backup");
        remove_day1_test_files(&path);
        let current = Day1World::new_day1_clearing(303);
        write_day1_save_atomic(&path, &current).unwrap();
        fs::write(survival_backup_path(&path), b"corrupt backup save").unwrap();

        let (loaded, used_backup) = load_day1_save_verified_with_status(&path).unwrap();
        assert!(!used_backup);
        assert_eq!(loaded, current);
        remove_day1_test_files(&path);
    }

    #[test]
    fn day1_save_loads_real_legacy_v3_file() {
        let path = day1_test_path("legacy-v3");
        remove_day1_test_files(&path);
        let mut legacy_world = Day1World::new_day1_clearing(0x3A11);
        legacy_world.tick = 91;
        let bytes = encode_legacy_day1_v3(&legacy_world);
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_VERSION
        );
        fs::write(&path, bytes).unwrap();

        let loaded = load_day1_save_verified(&path).unwrap();
        assert_eq!(loaded.tick, legacy_world.tick);
        assert_eq!(loaded.seed, legacy_world.seed);
        assert_eq!(loaded.survival_digest_v3(), legacy_world.survival_digest_v3());
        remove_day1_test_files(&path);
    }

    #[test]
    fn day1_save_loads_real_legacy_v4_file() {
        let path = day1_test_path("legacy-v4");
        remove_day1_test_files(&path);
        let mut legacy_world = Day1World::new_v06_clearing(0x4B22);
        legacy_world.tick = 144;
        let bytes = encode_legacy_day1_v4(&legacy_world);
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V4
        );
        fs::write(&path, bytes).unwrap();

        let loaded = load_day1_save_verified(&path).unwrap();
        assert_eq!(loaded.tick, legacy_world.tick);
        assert_eq!(loaded.seed, legacy_world.seed);
        assert_eq!(loaded.survival_digest_v4(), legacy_world.survival_digest_v4());
        remove_day1_test_files(&path);
    }

    #[test]
    fn v07_world_schema_v5_roundtrip_and_corrupt_crc_recovery() {
        use opendst_sim::survival::{CraftRecipe, ItemKind, SurvivalCommand};

        let path = day1_test_path("v07-schema-v5");
        remove_day1_test_files(&path);
        let mut world = Day1World::new_v07_world(1337);
        world.players[0].slots[0] = opendst_sim::survival::InventorySlot {
            item: ItemKind::WinterHat,
            count: 1,
            uses: 4800,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        world.players[0].slots[1] = opendst_sim::survival::InventorySlot {
            item: ItemKind::Backpack,
            count: 1,
            uses: 0,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        world.players[0].slots[2] = opendst_sim::survival::InventorySlot {
            item: ItemKind::Seeds,
            count: 3,
            uses: 0,
            freshness_permille: 1000,
            freshness_remainder: 0.0,
        };
        world.players[0].slots[3] = opendst_sim::survival::InventorySlot {
            item: ItemKind::Poop,
            count: 2,
            uses: 0,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        world.players[0].slots[4] = opendst_sim::survival::InventorySlot {
            item: ItemKind::Carrot,
            count: 2,
            uses: 0,
            freshness_permille: 1000,
            freshness_remainder: 0.0,
        };
        world.step_tick(
            1.0 / 30.0,
            8.0,
            &[
                SurvivalCommand::UseSlot { player_slot: 0, slot: 0 },
                SurvivalCommand::UseSlot { player_slot: 0, slot: 1 },
                SurvivalCommand::ContainerTransfer { player_slot: 0, container_id: 0, slot: 4, to_container: true },
                SurvivalCommand::FarmInteract { player_slot: 0, plot_id: 0, action: 0, item_slot: 2 },
                SurvivalCommand::FarmInteract { player_slot: 0, plot_id: 0, action: 1, item_slot: 0 },
                SurvivalCommand::FarmInteract { player_slot: 0, plot_id: 0, action: 2, item_slot: 3 },
                SurvivalCommand::ScenarioAdvanceClimate { player_slot: 0, season: 1, season_day: 6, rain_rate_u8: 0 },
            ],
        );
        for _ in 0..30 {
            world.step_tick(1.0 / 30.0, 8.0, &[]);
        }
        let _ = CraftRecipe::Backpack;

        let digest1 = write_day1_save_atomic(&path, &world).unwrap();
        assert_eq!(digest1, world.survival_digest());
        let raw = fs::read(&path).unwrap();
        assert_eq!(&raw[..4], &SURVIVAL_MAGIC);
        assert_eq!(
            u32::from_le_bytes(raw[4..8].try_into().unwrap()),
            SURVIVAL_PERSISTENCE_SCHEMA_VERSION
        );

        let loaded = load_day1_save_verified(&path).unwrap();
        assert_eq!(loaded, world);
        assert_eq!(loaded.survival_digest(), digest1);
        let hud_pre = world.v07_hud_fields(0);
        let hud_post = loaded.v07_hud_fields(0);
        assert_eq!(hud_pre, hud_post);
        assert_eq!(hud_post.season, 1);
        assert_eq!(hud_post.head_item, ItemKind::WinterHat as u8);
        assert!(hud_post.chest_item_count >= 2);
        assert!(hud_post.farm_stage >= 1);

        let mut world2 = world.clone();
        world2.step_tick(1.0 / 30.0, 8.0, &[]);
        write_day1_save_atomic(&path, &world2).unwrap();
        let mut corrupted = fs::read(&path).unwrap();
        let last = corrupted.len() - 1;
        corrupted[last] ^= 0x5A;
        fs::write(&path, &corrupted).unwrap();
        assert!(matches!(
            decode_day1_save_verified(&corrupted),
            Err(PersistenceError::CrcMismatch { .. })
        ));
        let (recovered, used_backup) = load_day1_save_verified_with_status(&path).unwrap();
        assert!(used_backup);
        assert_eq!(recovered, world);
        assert_eq!(recovered.survival_digest(), digest1);
        remove_day1_test_files(&path);
    }

    #[test]
    fn day1_save_rejects_truncated_primary_without_backup() {
        let path = day1_test_path("truncated");
        remove_day1_test_files(&path);
        fs::write(&path, &SURVIVAL_MAGIC[..2]).unwrap();
        assert!(matches!(
            load_day1_save_verified(&path),
            Err(PersistenceError::Truncated(2))
        ));
        remove_day1_test_files(&path);
    }

    #[test]
    fn day1_save_verifies_digest_tick_and_schema_header_fields() {
        let world = Day1World::new_day1_clearing(0xD157);
        let (bytes, _) = encode_day1_save(&world).unwrap();

        let mut bad_digest = bytes.clone();
        bad_digest[16] ^= 0x80;
        assert!(matches!(
            decode_day1_save_verified(&bad_digest),
            Err(PersistenceError::SurvivalDigestMismatch { .. })
        ));

        let mut bad_tick = bytes.clone();
        bad_tick[8] ^= 1;
        assert!(matches!(
            decode_day1_save_verified(&bad_tick),
            Err(PersistenceError::TickMismatch { .. })
        ));

        let mut bad_schema = bytes;
        bad_schema[4..8].copy_from_slice(&99u32.to_le_bytes());
        assert!(matches!(
            decode_day1_save_verified(&bad_schema),
            Err(PersistenceError::UnsupportedSchema { .. })
        ));
    }

    #[test]
    fn atomic_snapshot_roundtrip_preserves_exact_digest() {
        let world = sample_world();
        let snap = capture_snapshot(&world);
        let path = std::env::temp_dir().join(format!(
            "opendst-v04-persist-roundtrip-{}.odss",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);

        let header = write_snapshot_atomic(&path, &snap).unwrap();
        assert_eq!(header.schema_version, PERSISTENCE_SCHEMA_VERSION);
        assert_eq!(header.tick, world.tick());

        let (loaded_header, loaded_snap) = load_snapshot_verified(&path).unwrap();
        assert_eq!(loaded_header, header);
        let restored = restore_snapshot(&loaded_snap).unwrap();
        assert_eq!(compute_world_digest(&restored), compute_world_digest(&world));
        assert_eq!(restored.alive_count(), world.alive_count());
        let restored_a = restored.entity_id_at(0).unwrap();
        assert_eq!(restored.is_sleeping(restored_a), Some(true));
        assert_eq!(restored.wake_tick(restored_a), Some(12));
        assert_eq!(restored.harvest_count(restored_a), Some(3));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn schema_one_snapshot_migrates_with_legacy_digest_and_default_columns() {
        let mut world = WorldState::new(
            WorldId(17),
            WorldConfig {
                shard_kind: ShardKind::Master,
                name: "legacy-persist-test".into(),
                seed: 123,
            },
        );
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        world.spawn_entity_full("wilson", 1.0, -2.0, 3.0, 4.0, mask, true, 100.0, 2);
        let mut legacy = capture_snapshot(&world);
        legacy.schema_version = LEGACY_PERSISTENCE_SCHEMA_VERSION;
        legacy.digest = compute_legacy_world_digest(&world);

        let mut payload_value = serde_json::to_value(&legacy).unwrap();
        let entity = payload_value["entities"][0].as_object_mut().unwrap();
        entity.remove("sleeping");
        entity.remove("wake_tick");
        entity.remove("harvest_count");
        let payload = serde_json::to_vec(&payload_value).unwrap();
        let payload_len = u32::try_from(payload.len()).unwrap();
        let crc32 = crc32_of(&payload);
        let mut bytes = Vec::with_capacity(SNAPSHOT_HEADER_SIZE + payload.len());
        bytes.extend_from_slice(&SNAPSHOT_MAGIC);
        bytes.extend_from_slice(&LEGACY_PERSISTENCE_SCHEMA_VERSION.to_le_bytes());
        bytes.extend_from_slice(&legacy.time.tick.to_le_bytes());
        bytes.extend_from_slice(&payload_len.to_le_bytes());
        bytes.extend_from_slice(&crc32.to_le_bytes());
        bytes.extend_from_slice(&payload);

        let (header, decoded) = decode_snapshot_verified(&bytes).unwrap();
        assert_eq!(header.schema_version, LEGACY_PERSISTENCE_SCHEMA_VERSION);
        let restored = restore_snapshot(&decoded).unwrap();
        assert_eq!(compute_legacy_world_digest(&restored), legacy.digest);
        let entity = restored.entity_id_at(0).unwrap();
        assert_eq!(restored.is_sleeping(entity), Some(false));
        assert_eq!(restored.wake_tick(entity), Some(u64::MAX));
        assert_eq!(restored.harvest_count(entity), Some(0));
    }

    #[test]
    fn rejects_truncated_and_corrupted_snapshots() {
        let world = sample_world();
        let snap = capture_snapshot(&world);
        let (_, mut bytes) = encode_snapshot(&snap).unwrap();

        let truncated = &bytes[..bytes.len() - 5];
        assert!(matches!(
            decode_snapshot_verified(truncated),
            Err(PersistenceError::LengthMismatch { .. })
        ));
        assert!(matches!(
            decode_snapshot_verified(&bytes[..8]),
            Err(PersistenceError::Truncated(8))
        ));

        let last = bytes.len() - 1;
        bytes[last] ^= 0xAA;
        assert!(matches!(
            decode_snapshot_verified(&bytes),
            Err(PersistenceError::CrcMismatch { .. })
        ));

        bytes[0] = b'X';
        assert!(matches!(
            decode_snapshot_verified(&bytes),
            Err(PersistenceError::BadMagic)
        ));
    }

    #[test]
    fn failed_atomic_write_preserves_previous_snapshot() {
        let world = sample_world();
        let good = capture_snapshot(&world);
        let path = std::env::temp_dir().join(format!(
            "opendst-v04-persist-keep-{}.odss",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);
        write_snapshot_atomic(&path, &good).unwrap();

        let mut bad = good.clone();
        bad.schema_version = PERSISTENCE_SCHEMA_VERSION + 99;
        assert!(matches!(
            write_snapshot_atomic(&path, &bad),
            Err(PersistenceError::UnsupportedSchema { .. })
        ));

        let (_, loaded) = load_snapshot_verified(&path).unwrap();
        assert_eq!(loaded.digest, good.digest);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn snapshot_restores_slot_columns_interner_and_reuse_order() {
        let world = sample_world();
        let snapshot = capture_snapshot(&world);
        let restored = restore_snapshot(&snapshot).unwrap();
        assert_eq!(restored.time, world.time);
        assert_eq!(restored.pos_x, world.pos_x);
        assert_eq!(restored.pos_z, world.pos_z);
        assert_eq!(restored.vel_x, world.vel_x);
        assert_eq!(restored.vel_z, world.vel_z);
        assert_eq!(restored.alive, world.alive);
        assert_eq!(restored.dynamic_flag, world.dynamic_flag);
        assert_eq!(restored.generations, world.generations);
        assert_eq!(restored.prefab_ids, world.prefab_ids);
        assert_eq!(restored.native_masks, world.native_masks);
        assert_eq!(restored.health, world.health);
        assert_eq!(restored.resource_charges, world.resource_charges);
        assert_eq!(restored.sleeping, world.sleeping);
        assert_eq!(restored.wake_tick, world.wake_tick);
        assert_eq!(restored.harvest_count, world.harvest_count);
        assert_eq!(restored.prefab_interner().len(), world.prefab_interner().len());
        for id in 0..world.prefab_interner().len() {
            assert_eq!(restored.prefab_name(id as u32), world.prefab_name(id as u32));
        }
        assert_eq!(restored.free_slot_count(), world.free_slot_count());
        assert_eq!(compute_world_digest(&restored), compute_world_digest(&world));

        let mut original_next = world;
        let mut restored_next = restored;
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let original_id = original_next.spawn_entity("warg", 1.0, 2.0, mask);
        let restored_id = restored_next.spawn_entity("warg", 1.0, 2.0, mask);
        assert_eq!(restored_id, original_id);
    }

    #[test]
    fn multi_shard_manifest_recovers_corrupt_committed_copy_and_temp() {
        let dir = std::env::temp_dir().join(format!(
            "opendst-v04-multishard-recovery-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let mut second = WorldState::new(
            WorldId(4),
            WorldConfig {
                shard_kind: ShardKind::Caves,
                name: "multi-shard-caves".into(),
                seed: 101,
            },
        );
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        second.spawn_entity_full("bat", 2.0, 3.0, 0.5, -0.25, mask, true, 50.0, 0);
        let pool = build_thread_pool(ThreadBudget::new(1)).unwrap();
        SimEngine::new().step_tick(&mut second, 1.0 / 30.0, &[], &pool, 10.0, 1);
        let snapshot = MultiShardSnapshot {
            schema_version: PERSISTENCE_SCHEMA_VERSION,
            shards: vec![capture_snapshot(&sample_world()), capture_snapshot(&second)],
        };
        write_multi_shard_atomic(&dir, &snapshot).unwrap();
        let expected_digest = combined_snapshot_digest(&snapshot).to_hex();

        fs::write(dir.join("snapshot_latest.tmp"), b"truncated").unwrap();
        fs::write(dir.join("shard_3.odss"), b"bad crc").unwrap();
        let report = verify_and_recover_dir(&dir).unwrap();
        assert!(report.corrupted_rejected);
        assert!(report.last_good_preserved);
        assert_eq!(report.pre_corrupt_digest, expected_digest);
        assert_eq!(report.recovered_digest, expected_digest);
        let restored = load_multi_shard_verified(&dir).unwrap();
        assert_eq!(combined_snapshot_digest(&restored).to_hex(), expected_digest);
        let mut replacement_world = sample_world();
        let entity = replacement_world.entity_id_at(0).unwrap();
        replacement_world.set_position(entity, 999.0, -999.0);
        write_snapshot_atomic(
            &dir.join("shard_3.odss"),
            &capture_snapshot(&replacement_world),
        )
        .unwrap();
        let report = verify_and_recover_dir(&dir).unwrap();
        assert!(report.corrupted_rejected);
        assert!(report.last_good_preserved);
        assert_eq!(report.pre_corrupt_digest, expected_digest);
        assert_eq!(report.recovered_digest, expected_digest);
        fs::write(dir.join("cluster_manifest.json"), b"truncated manifest").unwrap();
        let report = verify_and_recover_dir(&dir).unwrap();
        assert!(report.corrupted_rejected);
        assert!(report.last_good_preserved);
        assert_eq!(report.pre_corrupt_digest, expected_digest);
        assert_eq!(report.recovered_digest, expected_digest);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bounded_writer_flushes_and_reports_async_failures() {
        let path = std::env::temp_dir().join(format!(
            "opendst-v04-writer-{}.odss",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);
        let writer = BoundedSnapshotWriter::new(2);
        let snapshot = capture_snapshot(&sample_world());
        writer.enqueue(&path, snapshot.clone()).unwrap();
        writer.enqueue(&path, snapshot).unwrap();
        writer.flush_all().unwrap();
        assert_eq!(writer.queue_depth(), 0);
        assert_eq!(writer.completed_count(), 2);
        assert!(writer.oldest_wait_us() < u64::MAX);
        assert!(load_snapshot_verified(&path).is_ok());
        let _ = fs::remove_file(&path);

        let parent_file = std::env::temp_dir().join(format!(
            "opendst-v04-writer-blocked-{}",
            std::process::id()
        ));
        fs::write(&parent_file, b"not a directory").unwrap();
        let writer = BoundedSnapshotWriter::new(1);
        writer
            .enqueue(parent_file.join("snapshot.odss"), capture_snapshot(&sample_world()))
            .unwrap();
        assert!(writer.flush_all().is_err());
        let _ = fs::remove_file(parent_file);
    }

    #[test]
    fn bounded_survival_writer_reports_success_and_failure_completions() {
        let path = day1_test_path("async-writer");
        remove_day1_test_files(&path);
        let blocked_parent = day1_test_path("async-writer-parent-file");
        remove_day1_test_files(&blocked_parent);
        fs::write(&blocked_parent, b"not a directory").unwrap();

        let writer = BoundedSurvivalSaveWriter::new();
        let mut world = Day1World::new_day1_clearing(0xB017);
        world.tick = 44;
        let expected_digest = world.survival_digest();
        writer.enqueue(&path, &world).unwrap();
        world.tick = 45;
        writer
            .enqueue(blocked_parent.join("save.odsv"), &world)
            .unwrap();

        let deadline = Instant::now() + std::time::Duration::from_secs(3);
        let mut completions = Vec::new();
        while completions.len() < 2 {
            completions.extend(writer.drain_completions());
            if completions.len() == 2 {
                break;
            }
            assert!(Instant::now() < deadline, "survival writer completions timed out");
            thread::yield_now();
        }
        assert_eq!(
            completions[0],
            SaveCompletion {
                server_tick: 44,
                saved_ok: true,
                world_digest: expected_digest,
                error: None,
            }
        );
        assert_eq!(completions[1].server_tick, 45);
        assert!(!completions[1].saved_ok);
        assert!(completions[1].error.is_some());
        assert_eq!(completions[1].world_digest, world.survival_digest());
        assert_eq!(load_day1_save_verified(&path).unwrap().tick, 44);

        remove_day1_test_files(&path);
        remove_day1_test_files(&blocked_parent);
    }

    #[test]
    fn v1_migration_and_v2_rollback_are_version_checked() {
        let world = sample_world();
        let mut v1 = capture_snapshot(&world);
        v1.schema_version = LEGACY_PERSISTENCE_SCHEMA_VERSION;
        v1.digest = compute_legacy_world_digest(&world);
        v1.state = None;
        let migrated = migrate_v1_to_v2(&v1).unwrap();
        assert_eq!(migrated.schema_version, PERSISTENCE_SCHEMA_VERSION);
        let rolled_back = rollback_v2_to_v1_metadata(&migrated).unwrap();
        assert_eq!(rolled_back.schema_version, LEGACY_PERSISTENCE_SCHEMA_VERSION);
        assert_eq!(
            restore_snapshot(&rolled_back).unwrap().time.tick,
            migrated.time.tick
        );
        assert!(rollback_v2_to_v1_metadata(&v1).is_err());
    }

    #[test]
    fn netvar_values_and_ids_survive_snapshot_restore() {
        let mut world = sample_world();
        let removed = world.netvars_mut().register(10, "gone".into(), NetVarKind::Bool, None);
        let live = world.netvars_mut().register(
            11,
            "status".into(),
            NetVarKind::String,
            Some("status_dirty".into()),
        );
        assert_eq!(world.netvars_mut().set(removed, NetVarValue::Bool(true)), None);
        assert!(world.netvars_mut().set_local(live, NetVarValue::String("ready".into())));
        assert_eq!(world.netvars_mut().remove_entity(10), 1);

        let snapshot = capture_snapshot(&world);
        let restored = restore_snapshot(&snapshot).unwrap();
        assert_eq!(compute_world_digest(&restored), compute_world_digest(&world));
        assert_eq!(restored.netvars().iter_sorted().len(), 1);
        assert_eq!(restored.netvars().get(live), Some(&NetVarValue::String("ready".into())));
        assert_eq!(restored.netvars().get_entity_guid(live), Some(11));
        assert_eq!(restored.netvars().get_name(live), Some("status"));
        assert_eq!(restored.netvars().get_dirty_event(live), Some("status_dirty"));
    }

    #[test]
    fn day1_save_rejects_oversized_file_before_reading() {
        let path = day1_test_path("oversized-odsv");
        remove_day1_test_files(&path);
        let file = File::create(&path).expect("create oversized fixture");
        file.set_len(MAX_ODSV_SAVE_BYTES + 1)
            .expect("set oversized fixture length");
        drop(file);

        let err = load_day1_save_verified_with_status(&path).unwrap_err();
        assert!(
            matches!(
                err,
                PersistenceError::SaveTooLarge { size, max }
                    if size == MAX_ODSV_SAVE_BYTES + 1 && max == MAX_ODSV_SAVE_BYTES
            ),
            "expected SaveTooLarge, got {err:?}"
        );
        remove_day1_test_files(&path);
    }

    #[test]
    fn day1_save_rejects_v07_invariant_violations() {
        // 1. Mismatched tile dimensions (map_width * map_height != tiles.len()).
        let mut bad_dims = Day1World::new_v07_world(1337);
        bad_dims.v07.as_mut().unwrap().tiles.pop();
        let (bytes, _) = encode_day1_save(&bad_dims).unwrap();
        assert!(matches!(
            decode_day1_save_verified(&bytes),
            Err(PersistenceError::InvalidWorldState(_))
        ));

        // 2. Zero map dimensions with empty tiles.
        let mut zero_dims = Day1World::new_v07_world(1337);
        {
            let v07 = zero_dims.v07.as_mut().unwrap();
            v07.map_width = 0;
            v07.map_height = 0;
            v07.tiles.clear();
        }
        let (bytes, _) = encode_day1_save(&zero_dims).unwrap();
        assert!(matches!(
            decode_day1_save_verified(&bytes),
            Err(PersistenceError::InvalidWorldState(_))
        ));

        // 3. Zero or negative tile_scale.
        let mut zero_scale = Day1World::new_v07_world(1337);
        zero_scale.v07.as_mut().unwrap().tile_scale = 0.0;
        let (bytes, _) = encode_day1_save(&zero_scale).unwrap();
        assert!(matches!(
            decode_day1_save_verified(&bytes),
            Err(PersistenceError::InvalidWorldState(_))
        ));

        // 4. Scenario mismatch (V07World without v07 payload, and Day1Survival with v07 payload).
        let mut missing_v07 = Day1World::new_v07_world(1337);
        missing_v07.v07 = None;
        let (bytes, _) = encode_day1_save(&missing_v07).unwrap();
        assert!(matches!(
            decode_day1_save_verified(&bytes),
            Err(PersistenceError::InvalidWorldState(_))
        ));

        let mut stray_v07 = Day1World::new_v07_world(1337);
        stray_v07.scenario = opendst_sim::SurvivalScenario::Day1Survival;
        let (bytes, _) = encode_day1_save(&stray_v07).unwrap();
        assert!(matches!(
            decode_day1_save_verified(&bytes),
            Err(PersistenceError::InvalidWorldState(_))
        ));

        // 5. Non-finite player climate float rejected by validator.
        let mut nan_temp = Day1World::new_v07_world(1337);
        nan_temp.players[0].temperature_c = f32::NAN;
        assert!(nan_temp.validate_invariants().is_err());
        nan_temp.players[0].temperature_c = 35.0;
        nan_temp.players[0].wetness = f32::INFINITY;
        assert!(nan_temp.validate_invariants().is_err());
    }

    fn encode_legacy_day1_v5(world: &Day1World) -> Vec<u8> {
        let mut json = serde_json::to_string(world).unwrap();
        let v6_player_tail = concat!(
            r#","life_state":"Alive""#,
            r#","health_penalty":0.0"#,
            r#","freeze_timer_s":0.0"#,
            r#","sleep_timer_s":0.0"#,
            r#","used_resurrection_stones":[]"#,
            r#","boss_damage_dealt":0.0"#,
        );
        assert!(
            json.contains(v6_player_tail),
            "expected v6 player fields in serialized JSON"
        );
        json = json.replace(v6_player_tail, "");
        assert!(!json.contains("life_state") && !json.contains("\"v08\""));
        let payload = json.into_bytes();
        let payload_len = u32::try_from(payload.len()).unwrap();
        let digest = world.survival_digest_v5();
        let mut bytes = Vec::with_capacity(SURVIVAL_HEADER_SIZE + payload.len());
        bytes.extend_from_slice(&SURVIVAL_MAGIC);
        bytes.extend_from_slice(&LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V5.to_le_bytes());
        bytes.extend_from_slice(&world.tick.to_le_bytes());
        bytes.extend_from_slice(&digest);
        bytes.extend_from_slice(&payload_len.to_le_bytes());
        bytes.extend_from_slice(&crc32_of(&payload).to_le_bytes());
        bytes.extend_from_slice(&payload);
        bytes
    }

    #[test]
    fn day1_save_loads_real_legacy_v5_file() {
        let path = day1_test_path("legacy-v5");
        remove_day1_test_files(&path);
        let mut legacy_world = Day1World::new_v07_world(1337);
        legacy_world.step_tick(1.0 / 30.0, 8.0, &[]);
        let bytes = encode_legacy_day1_v5(&legacy_world);
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V5
        );
        fs::write(&path, bytes).unwrap();

        let loaded = load_day1_save_verified(&path).unwrap();
        assert_eq!(loaded.tick, legacy_world.tick);
        assert_eq!(loaded.seed, legacy_world.seed);
        assert_eq!(loaded.survival_digest_v5(), legacy_world.survival_digest_v5());
        remove_day1_test_files(&path);
    }

    #[test]
    fn v08_raid_coop_schema_v6_roundtrip_and_invariant_validation() {
        use opendst_sim::survival::{ItemKind, SurvivalCommand};

        let path = day1_test_path("v08-schema-v6");
        remove_day1_test_files(&path);
        let mut world = Day1World::new_v08_raid_coop(1337);
        world.ensure_player(1);
        let ver = world.v08.as_ref().unwrap().shared_chest.version;
        world.step_tick(
            1.0 / 30.0,
            8.0,
            &[
                SurvivalCommand::ContainerCasOp {
                    player_slot: 0,
                    target_tick: 1,
                    client_seq: 1,
                    client_op_id: 10,
                    container_id: 1,
                    slot: 0,
                    op_kind: 1,
                    item_kind: ItemKind::Spear as u8,
                    count: 1,
                    expected_version: ver,
                },
                SurvivalCommand::ContainerCasOp {
                    player_slot: 1,
                    target_tick: 1,
                    client_seq: 1,
                    client_op_id: 11,
                    container_id: 1,
                    slot: 0,
                    op_kind: 1,
                    item_kind: ItemKind::Spear as u8,
                    count: 1,
                    expected_version: ver,
                },
                SurvivalCommand::ScenarioRaidTrigger {
                    player_slot: 0,
                    action: 1,
                    target_slot: 0,
                },
            ],
        );
        let expected_digest = world.survival_digest();
        let written_digest = write_day1_save_atomic(&path, &world).unwrap();
        assert_eq!(written_digest, expected_digest);
        let raw = fs::read(&path).unwrap();
        assert_eq!(&raw[..4], b"ODSV");
        assert_eq!(
            u32::from_le_bytes(raw[4..8].try_into().unwrap()),
            SURVIVAL_PERSISTENCE_SCHEMA_VERSION
        );

        let restored = load_day1_save_verified(&path).unwrap();
        assert_eq!(restored, world);
        assert_eq!(restored.survival_digest(), expected_digest);
        assert_eq!(restored.v08.as_ref().unwrap().shared_chest.version, ver + 1);
        assert_eq!(restored.v08.as_ref().unwrap().conflicts_arbitrated, 1);
        assert!(restored.v08.as_ref().unwrap().deerclops.is_some());

        let mut broken = world.clone();
        broken.v08 = None;
        let (bad_bytes, _) = encode_day1_save(&broken).unwrap();
        assert!(matches!(
            decode_day1_save_verified(&bad_bytes),
            Err(PersistenceError::InvalidWorldState(_))
        ));

        let mut bad_dmg = world.clone();
        bad_dmg.players[0].boss_damage_dealt = f64::NAN;
        assert!(bad_dmg.validate_invariants().is_err());

        remove_day1_test_files(&path);
    }

    fn encode_legacy_day1_v6(world: &Day1World) -> Vec<u8> {
        let payload = serde_json::to_vec(world).unwrap();
        let payload_len = u32::try_from(payload.len()).unwrap();
        let digest = world.survival_digest_v6();
        let mut bytes = Vec::with_capacity(SURVIVAL_HEADER_SIZE + payload.len());
        bytes.extend_from_slice(&SURVIVAL_MAGIC);
        bytes.extend_from_slice(&LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V6.to_le_bytes());
        bytes.extend_from_slice(&world.tick.to_le_bytes());
        bytes.extend_from_slice(&digest);
        bytes.extend_from_slice(&payload_len.to_le_bytes());
        bytes.extend_from_slice(&crc32_of(&payload).to_le_bytes());
        bytes.extend_from_slice(&payload);
        bytes
    }

    #[test]
    fn day1_save_loads_real_legacy_v6_file() {
        let path = day1_test_path("legacy-v6");
        remove_day1_test_files(&path);
        let mut legacy_world = Day1World::new_v08_raid_coop(1337);
        legacy_world.step_tick(1.0 / 30.0, 8.0, &[]);
        let bytes = encode_legacy_day1_v6(&legacy_world);
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V6
        );
        fs::write(&path, bytes).unwrap();

        let loaded = load_day1_save_verified(&path).unwrap();
        assert_eq!(loaded.tick, legacy_world.tick);
        assert_eq!(loaded.seed, legacy_world.seed);
        assert_eq!(loaded.survival_digest_v6(), legacy_world.survival_digest_v6());
        remove_day1_test_files(&path);
    }

    #[test]
    fn v09_caves_dual_shard_schema_v7_roundtrip_and_invariant_validation() {
        use opendst_sim::survival::SurvivalCommand;

        let path_m = day1_test_path("v09-master-v7");
        let path_c = day1_test_path("v09-caves-v7");
        remove_day1_test_files(&path_m);
        remove_day1_test_files(&path_c);

        let mut master = Day1World::new_v09_caves_master(1337);
        let mut caves = Day1World::new_v09_caves_under(1337);
        master.step_tick(1.0 / 30.0, 8.0, &[]);
        let payload = master
            .v09_export_player_migration_payload(
                0,
                1,
                opendst_world::ShardKind::Caves,
                101,
                0xABCD_1234,
            )
            .expect("export migration payload");
        master.v09_remove_migrated_player(payload.player_id, 1);
        caves
            .v09_import_player_migration_payload(&payload, 101)
            .expect("import migration payload");
        caves.step_tick(
            1.0 / 30.0,
            8.0,
            &[SurvivalCommand::CaveLightAction {
                player_slot: 0,
                action: 0,
                slot: 0,
            }],
        );

        for (path, world) in [(&path_m, &master), (&path_c, &caves)] {
            let expected = world.survival_digest();
            let written = write_day1_save_atomic(path, world).unwrap();
            assert_eq!(written, expected);
            let raw = fs::read(path).unwrap();
            assert_eq!(&raw[..4], b"ODSV");
            assert_eq!(
                u32::from_le_bytes(raw[4..8].try_into().unwrap()),
                SURVIVAL_PERSISTENCE_SCHEMA_VERSION
            );
            let restored = load_day1_save_verified(path).unwrap();
            assert_eq!(restored, *world);
            assert_eq!(restored.survival_digest(), expected);
            assert_eq!(restored.v09_duplicate_item_uid_count(), 0);
        }

        let mut broken = caves.clone();
        broken.v09 = None;
        let (bad_bytes, _) = encode_day1_save(&broken).unwrap();
        assert!(matches!(
            decode_day1_save_verified(&bad_bytes),
            Err(PersistenceError::InvalidWorldState(_))
        ));

        remove_day1_test_files(&path_m);
        remove_day1_test_files(&path_c);
    }

    #[test]
    fn v09_caves_odsv_v7_float_roundtrip_bit_exact_across_ticks() {
        // Guards against serde_json f64/f32 ULP drift (e.g., sim_time_s at tick 6 & 7).
        let mut world = Day1World::new_v09_caves_under(1337);
        for tick in 1..=20 {
            world.step_tick(1.0 / 30.0, 8.0, &[]);
            let (bytes, digest) = encode_day1_save(&world).unwrap();
            let (restored, got_digest) = decode_day1_save_verified(&bytes)
                .unwrap_or_else(|e| panic!("v09 caves tick {tick} roundtrip failed: {e}"));
            assert_eq!(got_digest, digest, "tick {tick} digest parity");
            assert_eq!(restored, world, "tick {tick} exact state parity");
        }
    }

    fn encode_legacy_day1_v7(world: &Day1World) -> Vec<u8> {
        let payload = serde_json::to_vec(world).unwrap();
        let payload_len = u32::try_from(payload.len()).unwrap();
        let digest = world.survival_digest_v7();
        let mut bytes = Vec::with_capacity(SURVIVAL_HEADER_SIZE + payload.len());
        bytes.extend_from_slice(&SURVIVAL_MAGIC);
        bytes.extend_from_slice(&LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V7.to_le_bytes());
        bytes.extend_from_slice(&world.tick.to_le_bytes());
        bytes.extend_from_slice(&digest);
        bytes.extend_from_slice(&payload_len.to_le_bytes());
        bytes.extend_from_slice(&crc32_of(&payload).to_le_bytes());
        bytes.extend_from_slice(&payload);
        bytes
    }

    #[test]
    fn day1_save_loads_real_legacy_v7_file() {
        let path = day1_test_path("legacy-v7");
        remove_day1_test_files(&path);
        let mut legacy_world = Day1World::new_v09_caves_master(1337);
        legacy_world.step_tick(1.0 / 30.0, 8.0, &[]);
        let bytes = encode_legacy_day1_v7(&legacy_world);
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V7
        );
        fs::write(&path, bytes).unwrap();

        let loaded = load_day1_save_verified(&path).unwrap();
        assert_eq!(loaded.tick, legacy_world.tick);
        assert_eq!(loaded.seed, legacy_world.seed);
        assert_eq!(loaded.survival_digest_v7(), legacy_world.survival_digest_v7());
        remove_day1_test_files(&path);
    }

    #[test]
    fn v10_parity_schema_v8_roundtrip_and_invariant_validation() {
        use opendst_sim::survival::SurvivalCommand;

        let path = day1_test_path("v10-parity-v8");
        remove_day1_test_files(&path);

        let mut world = Day1World::new_v10_parity(1337);
        world.step_tick(
            1.0 / 30.0,
            8.0,
            &[
                SurvivalCommand::SelectCharacter {
                    player_slot: 0,
                    character_id: 3, // Wendy
                },
                SurvivalCommand::UseCharacterPerk {
                    player_slot: 0,
                    action: 0,
                    param: 0, // Summon Abigail
                },
            ],
        );
        let expected = world.survival_digest();
        let written = write_day1_save_atomic(&path, &world).unwrap();
        assert_eq!(written, expected);
        let raw = fs::read(&path).unwrap();
        assert_eq!(&raw[..4], b"ODSV");
        assert_eq!(
            u32::from_le_bytes(raw[4..8].try_into().unwrap()),
            SURVIVAL_PERSISTENCE_SCHEMA_VERSION
        );
        let restored = load_day1_save_verified(&path).unwrap();
        assert_eq!(restored, world);
        assert_eq!(restored.survival_digest(), expected);
        let hud = restored.v10_hud_fields(0).expect("v10 hud fields");
        assert_eq!(hud.character_id, 3);
        assert!(hud.abigail_active);
        assert!(hud.revealed_chunks_count > 0);

        let mut broken = world.clone();
        broken.v10 = None;
        let (bad_bytes, _) = encode_day1_save(&broken).unwrap();
        assert!(matches!(
            decode_day1_save_verified(&bad_bytes),
            Err(PersistenceError::InvalidWorldState(_))
        ));

        // Verify ODSV v8 backward-compatible loading with identical digest.
        let payload = serde_json::to_vec(&world).unwrap();
        let digest = world.survival_digest();
        let mut v8_bytes = Vec::with_capacity(SURVIVAL_HEADER_SIZE + payload.len());
        v8_bytes.extend_from_slice(&SURVIVAL_MAGIC);
        v8_bytes.extend_from_slice(&LEGACY_SURVIVAL_PERSISTENCE_SCHEMA_V8.to_le_bytes());
        v8_bytes.extend_from_slice(&world.tick.to_le_bytes());
        v8_bytes.extend_from_slice(&digest);
        v8_bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        v8_bytes.extend_from_slice(&crc32_of(&payload).to_le_bytes());
        v8_bytes.extend_from_slice(&payload);
        let (v8_restored, v8_digest) = decode_day1_save_verified(&v8_bytes).unwrap();
        assert_eq!(v8_restored, world);
        assert_eq!(v8_digest, digest);

        remove_day1_test_files(&path);
    }

    #[test]
    fn phase2_schema_v9_roundtrip_and_invariant_validation() {
        use opendst_sim::survival::SurvivalCommand;

        let cases = [
            ("phase2-v21", Day1World::new_v21_roster_bosses(2101)),
            ("phase2-v22", Day1World::new_v22_eco_ruins(2202)),
            ("phase2-v23", Day1World::new_v23_ocean_lunar(2303)),
            ("phase2-full", Day1World::new_full_dst(2404)),
        ];
        for (tag, mut world) in cases {
            let path = day1_test_path(tag);
            remove_day1_test_files(&path);
            let meat_idx = opendst_sim::cooking_full::INGREDIENTS
                .iter()
                .position(|i| i.name == "meat")
                .unwrap() as u8;
            let berry_idx = opendst_sim::cooking_full::INGREDIENTS
                .iter()
                .position(|i| i.name == "berries")
                .unwrap() as u8;
            world.players[0].slots[0] = opendst_sim::survival::InventorySlot {
                item: opendst_sim::survival::ItemKind::Meat,
                count: 1,
                uses: 0,
                freshness_permille: 0,
                freshness_remainder: 0.0,
            };
            world.players[0].slots[1] = opendst_sim::survival::InventorySlot {
                item: opendst_sim::survival::ItemKind::Berries,
                count: 3,
                uses: 0,
                freshness_permille: 0,
                freshness_remainder: 0.0,
            };
            world.step_tick(
                1.0 / 30.0,
                1.0,
                &[
                    SurvivalCommand::SelectFullCharacter {
                        player_slot: 0,
                        character_id: opendst_sim::characters_ext::FullRosterId::Warly as u8,
                    },
                    SurvivalCommand::CookFullPot {
                        player_slot: 0,
                        ing0: meat_idx,
                        ing1: berry_idx,
                        ing2: berry_idx,
                        ing3: berry_idx,
                        portable: true,
                    },
                    SurvivalCommand::SelectFullCharacter {
                        player_slot: 0,
                        character_id: 17, // Wanda
                    },
                    SurvivalCommand::FarmingRuinsAction {
                        player_slot: 0,
                        action: 0,
                        x_q: 0,
                        z_q: 0,
                        param: 0,
                    },
                    SurvivalCommand::FarmingRuinsAction {
                        player_slot: 0,
                        action: 2,
                        x_q: 0,
                        z_q: 0,
                        param: 0,
                    },
                ],
            );
            let expected = world.survival_digest();
            let written = write_day1_save_atomic(&path, &world).unwrap();
            assert_eq!(written, expected);
            let raw = fs::read(&path).unwrap();
            assert_eq!(
                u32::from_le_bytes(raw[4..8].try_into().unwrap()),
                SURVIVAL_PERSISTENCE_SCHEMA_VERSION
            );
            let restored = load_day1_save_verified(&path).unwrap();
            assert_eq!(restored, world);
            assert_eq!(restored.survival_digest(), expected);
            let hud = restored.phase2_hud_fields(0).expect("phase2 hud fields");
            assert_eq!(hud.full_character_id, 17);
            assert_eq!(hud.cooked_dishes_count, 1);

            let mut broken = world.clone();
            broken.phase2 = None;
            let (bad_bytes, _) = encode_day1_save(&broken).unwrap();
            assert!(matches!(
                decode_day1_save_verified(&bad_bytes),
                Err(PersistenceError::InvalidWorldState(_))
            ));
            remove_day1_test_files(&path);
        }
    }
}
