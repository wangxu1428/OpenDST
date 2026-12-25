//! ODSTSNAP v1 snapshot serialization.
//!
//! A snapshot is encoded as an eight-byte magic, a little-endian `u32` version,
//! a little-endian `u32` JSON payload length, and the UTF-8 JSON payload itself.

use crate::FormatError;
use serde::{Deserialize, Serialize};

/// ODSTSNAP file magic.
pub const MAGIC: &[u8; 8] = b"ODSTSNAP";
/// Current ODSTSNAP wire version.
pub const VERSION: u32 = 1;
const HEADER_LEN: usize = MAGIC.len() + std::mem::size_of::<u32>() * 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotEntity {
    pub id: u32,
    pub prefab: String,
    pub x: f32,
    pub z: f32,
    pub hp: f32,
    pub hunger: f32,
    pub sanity: f32,
    pub temp: f32,
    pub perish_rem: f32,
    pub grow_stage: u8,
    pub fuel_rem: f32,
    pub stack_count: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotItem {
    pub prefab: String,
    pub count: u16,
    pub perish_pct: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotPlayer {
    pub name: String,
    pub entity_id: u32,
    pub hand: Option<SnapshotItem>,
    pub body: Option<SnapshotItem>,
    pub head: Option<SnapshotItem>,
    pub slots: Vec<Option<SnapshotItem>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenDstSnapshot {
    pub version: u32,
    pub seed: u64,
    pub tick: u64,
    pub day: u32,
    pub season: String,
    pub phase: String,
    pub clock_pct: f32,
    pub width: u32,
    pub height: u32,
    pub tile_scale: f32,
    pub tiles: Vec<u16>,
    pub entities: Vec<SnapshotEntity>,
    pub players: Vec<SnapshotPlayer>,
}

impl OpenDstSnapshot {
    /// Serialize this snapshot to an ODSTSNAP v1 byte stream.
    pub fn to_bytes(&self) -> Result<Vec<u8>, FormatError> {
        if self.version != VERSION {
            return Err(FormatError::Unsupported(format!(
                "unsupported ODSTSNAP version {}",
                self.version
            )));
        }
        let payload = serde_json::to_vec(self)?;
        let payload_len = u32::try_from(payload.len())
            .map_err(|_| FormatError::Invalid("ODSTSNAP JSON payload exceeds u32 length".into()))?;
        let total_len = HEADER_LEN
            .checked_add(payload.len())
            .ok_or_else(|| FormatError::Invalid("ODSTSNAP payload length overflow".into()))?;

        let mut bytes = Vec::with_capacity(total_len);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&payload_len.to_le_bytes());
        bytes.extend_from_slice(&payload);
        Ok(bytes)
    }

    /// Deserialize and validate an ODSTSNAP v1 byte stream.
    pub fn from_bytes(data: &[u8]) -> Result<Self, FormatError> {
        if data.len() < HEADER_LEN {
            return Err(FormatError::UnexpectedEof("ODSTSNAP header"));
        }
        if &data[..MAGIC.len()] != MAGIC.as_slice() {
            return Err(FormatError::Invalid("invalid ODSTSNAP magic".into()));
        }

        let version_offset = MAGIC.len();
        let version_end = version_offset + std::mem::size_of::<u32>();
        let version = u32::from_le_bytes(
            data[version_offset..version_end]
                .try_into()
                .expect("ODSTSNAP version width checked by header length"),
        );
        if version != VERSION {
            return Err(FormatError::Unsupported(format!(
                "unsupported ODSTSNAP version {version}"
            )));
        }

        let payload_len_offset = version_end;
        let payload_len_end = payload_len_offset + std::mem::size_of::<u32>();
        let payload_len = u32::from_le_bytes(
            data[payload_len_offset..payload_len_end]
                .try_into()
                .expect("ODSTSNAP payload length width checked by header length"),
        ) as usize;
        let payload = data
            .get(HEADER_LEN..HEADER_LEN.checked_add(payload_len).ok_or_else(|| {
                FormatError::Invalid("ODSTSNAP payload length overflow".into())
            })?)
            .ok_or(FormatError::UnexpectedEof("ODSTSNAP JSON payload"))?;
        if payload.len() != payload_len {
            return Err(FormatError::UnexpectedEof("ODSTSNAP JSON payload"));
        }
        if data.len() != HEADER_LEN + payload_len {
            return Err(FormatError::Invalid(
                "ODSTSNAP payload length does not match input".into(),
            ));
        }

        let snapshot: Self = serde_json::from_slice(payload)?;
        if snapshot.version != VERSION {
            return Err(FormatError::Unsupported(format!(
                "unsupported ODSTSNAP payload version {}",
                snapshot.version
            )));
        }
        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn sample_snapshot(entity_count: usize) -> OpenDstSnapshot {
        OpenDstSnapshot {
            version: VERSION,
            seed: 0x0123_4567_89ab_cdef,
            tick: 1234,
            day: 7,
            season: "autumn".into(),
            phase: "day".into(),
            clock_pct: 0.5,
            width: 2,
            height: 2,
            tile_scale: 4.0,
            tiles: vec![1, 2, 3, 4],
            entities: (0..entity_count)
                .map(|id| SnapshotEntity {
                    id: id as u32,
                    prefab: "rabbit".into(),
                    x: id as f32,
                    z: -(id as f32),
                    hp: 100.0,
                    hunger: 75.0,
                    sanity: 50.0,
                    temp: 20.0,
                    perish_rem: 0.0,
                    grow_stage: 1,
                    fuel_rem: 0.0,
                    stack_count: 1,
                })
                .collect(),
            players: vec![SnapshotPlayer {
                name: "Wilson".into(),
                entity_id: 1,
                hand: Some(SnapshotItem {
                    prefab: "axe".into(),
                    count: 1,
                    perish_pct: 100,
                }),
                body: None,
                head: None,
                slots: vec![None, Some(SnapshotItem {
                    prefab: "berry".into(),
                    count: 4,
                    perish_pct: 80,
                })],
            }],
        }
    }

    #[test]
    fn roundtrip() {
        let snapshot = sample_snapshot(2);
        let bytes = snapshot.to_bytes().expect("serialize snapshot");
        assert_eq!(&bytes[..MAGIC.len()], MAGIC.as_slice());
        assert_eq!(OpenDstSnapshot::from_bytes(&bytes).expect("deserialize snapshot"), snapshot);
    }

    #[test]
    fn rejects_bad_magic() {
        let snapshot = sample_snapshot(0);
        let mut bytes = snapshot.to_bytes().expect("serialize snapshot");
        bytes[0] ^= 0xff;
        assert!(OpenDstSnapshot::from_bytes(&bytes).is_err());
    }

    #[test]
    fn rejects_bad_version() {
        let snapshot = sample_snapshot(0);
        let mut bytes = snapshot.to_bytes().expect("serialize snapshot");
        bytes[MAGIC.len()..MAGIC.len() + 4].copy_from_slice(&2u32.to_le_bytes());
        assert!(OpenDstSnapshot::from_bytes(&bytes).is_err());
    }

    #[test]
    fn rejects_truncated_or_mismatched_payload() {
        let snapshot = sample_snapshot(0);
        let bytes = snapshot.to_bytes().expect("serialize snapshot");
        assert!(OpenDstSnapshot::from_bytes(&bytes[..bytes.len() - 1]).is_err());

        let mut mismatched = bytes.clone();
        let payload_len_offset = MAGIC.len() + std::mem::size_of::<u32>();
        mismatched[payload_len_offset..payload_len_offset + 4]
            .copy_from_slice(&0u32.to_le_bytes());
        assert!(OpenDstSnapshot::from_bytes(&mismatched).is_err());
    }

    #[test]
    fn serialize_deserialize_20k_entities_benchmark() {
        let snapshot = sample_snapshot(20_000);
        let started = Instant::now();
        let bytes = snapshot.to_bytes().expect("serialize benchmark snapshot");
        let serialize_elapsed = started.elapsed();
        let started = Instant::now();
        let decoded = OpenDstSnapshot::from_bytes(&bytes).expect("deserialize benchmark snapshot");
        let deserialize_elapsed = started.elapsed();
        assert_eq!(decoded, snapshot);
        println!(
            "ODSTSNAP 20k entities: {} bytes, serialize {:?}, deserialize {:?}",
            bytes.len(),
            serialize_elapsed,
            deserialize_elapsed
        );
    }
}
