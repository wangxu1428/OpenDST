//! Pure-Rust crash-safe snapshot persistence for OpenDST v0.4.
//!
//! Snapshots are captured in-memory from a consistent tick boundary so slow disk I/O
//! never holds a world lock. Disk writes use temp file + `sync_all` + atomic rename,
//! and reads strictly validate magic bytes, schema version, payload length, and CRC32.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use crc32fast::Hasher;
use opendst_sim::{compute_world_digest, WorldDigest};
use opendst_world::{WorldConfig, WorldId, WorldState, WorldTime};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const SNAPSHOT_MAGIC: [u8; 4] = *b"ODSS";
pub const PERSISTENCE_SCHEMA_VERSION: u32 = 1;
pub const SNAPSHOT_HEADER_SIZE: usize = 24;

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
    #[error("snapshot payload length mismatch: header={header}, actual={actual}")]
    LengthMismatch { header: usize, actual: usize },
    #[error("snapshot CRC32 mismatch: got={got:#010x}, want={want:#010x}")]
    CrcMismatch { got: u32, want: u32 },
    #[error("restored world digest mismatch: got={got}, expected={expected}")]
    DigestMismatch {
        got: WorldDigest,
        expected: WorldDigest,
    },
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldSnapshot {
    pub schema_version: u32,
    pub world_id: WorldId,
    pub config: WorldConfig,
    pub time: WorldTime,
    pub digest: WorldDigest,
    pub entities: Vec<EntitySnapshotRecord>,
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
        });
    }
    WorldSnapshot {
        schema_version: PERSISTENCE_SCHEMA_VERSION,
        world_id: world.world_id(),
        config: world.config().clone(),
        time: world.time,
        digest: compute_world_digest(world),
        entities,
    }
}

/// Restore a [`WorldState`] from a snapshot and verify the authoritative digest matches.
pub fn restore_snapshot(snapshot: &WorldSnapshot) -> Result<WorldState, PersistenceError> {
    if snapshot.schema_version != PERSISTENCE_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedSchema {
            got: snapshot.schema_version,
            expected: PERSISTENCE_SCHEMA_VERSION,
        });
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
        );
    }
    world.rebuild_free_list();
    world.rebuild_spatial_grid();
    let got = compute_world_digest(&world);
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
    if schema_version != PERSISTENCE_SCHEMA_VERSION {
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
    if snapshot.schema_version != PERSISTENCE_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedSchema {
            got: snapshot.schema_version,
            expected: PERSISTENCE_SCHEMA_VERSION,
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
    let tmp_path = path.with_file_name(format!("{file_name}.tmp.{}", std::process::id()));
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
        let _ = fs::remove_file(&path);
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
}
