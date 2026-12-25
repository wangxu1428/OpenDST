//! Relevance filtering and acknowledged-baseline AOI delta snapshots.

use crate::protocol::{
    NetError, QuantizedEntityNetState, HEADER_SIZE, MAX_AOI_ENTITIES_PER_SNAPSHOT,
    MAX_UDP_PACKET,
};
use std::collections::{BTreeMap, HashMap};

const FRAME_HEADER_SIZE: usize = 33;
const MAX_FRAME_PAYLOAD: usize = MAX_UDP_PACKET - HEADER_SIZE;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AoiConfig {
    pub radius: f32,
    pub max_entities_per_packet: usize,
    pub full_resync_interval_ticks: u32,
}

impl Default for AoiConfig {
    fn default() -> Self {
        Self {
            radius: 40.0,
            max_entities_per_packet: MAX_AOI_ENTITIES_PER_SNAPSHOT,
            full_resync_interval_ticks: 600,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntityNetSnapshot {
    pub entity_id: u32,
    pub x_q16: i16,
    pub z_q16: i16,
    pub prefab_id: u16,
    pub sg_and_facing: u8,
    pub hp_pct: u8,
}

impl From<EntityNetSnapshot> for QuantizedEntityNetState {
    fn from(value: EntityNetSnapshot) -> Self {
        Self {
            entity_id: value.entity_id,
            x_q16: value.x_q16,
            z_q16: value.z_q16,
            prefab_id: value.prefab_id,
            sg_and_facing: value.sg_and_facing,
            hp_pct: value.hp_pct,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AoiSelfState {
    pub x_q16: i16,
    pub z_q16: i16,
    pub hp_pct: u8,
    pub hunger_pct: u8,
    pub sanity_pct: u8,
    pub temp_c_i8: i8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AoiDeltaFrame {
    pub server_tick: u32,
    pub baseline_tick: u32,
    pub last_acked_seq: u32,
    pub self_x_q16: i16,
    pub self_z_q16: i16,
    pub hp_pct: u8,
    pub hunger_pct: u8,
    pub sanity_pct: u8,
    pub temp_c_i8: i8,
    pub is_full_resync: bool,
    pub chunk_index: u32,
    pub chunk_count: u32,
    pub upserts: Vec<QuantizedEntityNetState>,
    pub removes: Vec<u32>,
}

impl AoiDeltaFrame {
    /// Encodes the first MTU-sized chunk. Use `encode_chunks` when a delta has more records.
    pub fn encode(&self) -> Vec<u8> {
        if self.chunk_count > 1 {
            return self.encode_record_chunk(
                &self.upserts,
                &self.removes,
                self.chunk_index,
                self.chunk_count,
            );
        }
        self.encode_chunks().into_iter().next().unwrap_or_default()
    }

    pub fn encode_chunks(&self) -> Vec<Vec<u8>> {
        self.encode_chunks_with_limit(MAX_AOI_ENTITIES_PER_SNAPSHOT)
    }

    fn encode_chunks_with_limit(&self, max_upserts: usize) -> Vec<Vec<u8>> {
        if self.chunk_count > 1 {
            return vec![self.encode()];
        }
        let mut records = Vec::new();
        let mut upsert_index = 0;
        let mut remove_index = 0;
        loop {
            if upsert_index >= self.upserts.len() && remove_index >= self.removes.len() {
                break;
            }
            let mut upserts = Vec::new();
            let upsert_limit = self
                .upserts
                .len()
                .saturating_sub(upsert_index)
                .min(max_upserts.max(1))
                .min(MAX_AOI_ENTITIES_PER_SNAPSHOT);
            let byte_limit_for_upserts = MAX_FRAME_PAYLOAD.saturating_sub(FRAME_HEADER_SIZE) / 12;
            let upsert_count = upsert_limit.min(byte_limit_for_upserts);
            upserts.extend_from_slice(&self.upserts[upsert_index..upsert_index + upsert_count]);
            upsert_index += upsert_count;
            let remaining = MAX_FRAME_PAYLOAD
                .saturating_sub(FRAME_HEADER_SIZE + upserts.len() * 12);
            let remove_count = (remaining / 4).min(self.removes.len().saturating_sub(remove_index));
            let removes = &self.removes[remove_index..remove_index + remove_count];
            remove_index += remove_count;
            records.push((upserts, removes.to_vec()));
        }
        if records.is_empty() {
            records.push((Vec::new(), Vec::new()));
        }
        let chunk_count = u32::try_from(records.len()).unwrap_or(u32::MAX);
        records
            .iter()
            .enumerate()
            .map(|(index, (upserts, removes))| {
                self.encode_record_chunk(upserts, removes, index as u32, chunk_count)
            })
            .collect()
    }

    fn encode_record_chunk(
        &self,
        upserts: &[QuantizedEntityNetState],
        removes: &[u32],
        chunk_index: u32,
        chunk_count: u32,
    ) -> Vec<u8> {
        let mut out = Vec::with_capacity(FRAME_HEADER_SIZE + upserts.len() * 12 + removes.len() * 4);
        out.extend_from_slice(&self.server_tick.to_le_bytes());
        out.extend_from_slice(&self.baseline_tick.to_le_bytes());
        out.extend_from_slice(&self.last_acked_seq.to_le_bytes());
        out.extend_from_slice(&self.self_x_q16.to_le_bytes());
        out.extend_from_slice(&self.self_z_q16.to_le_bytes());
        out.push(self.hp_pct);
        out.push(self.hunger_pct);
        out.push(self.sanity_pct);
        out.push(self.temp_c_i8 as u8);
        out.push(u8::from(self.is_full_resync));
        out.extend_from_slice(&(upserts.len() as u16).to_le_bytes());
        out.extend_from_slice(&(removes.len() as u16).to_le_bytes());
        out.extend_from_slice(&chunk_index.to_le_bytes());
        out.extend_from_slice(&chunk_count.to_le_bytes());
        for entity in upserts {
            entity.encode(&mut out);
        }
        for entity_id in removes {
            out.extend_from_slice(&entity_id.to_le_bytes());
        }
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, NetError> {
        if data.len() < FRAME_HEADER_SIZE {
            return Err(NetError::BadPayload("truncated AoiDeltaFrame".into()));
        }
        if data.len() > MAX_FRAME_PAYLOAD || data[20] > 1 {
            return Err(NetError::BadPayload("invalid AoiDeltaFrame header".into()));
        }
        let upsert_count = u16::from_le_bytes([data[21], data[22]]) as usize;
        let remove_count = u16::from_le_bytes([data[23], data[24]]) as usize;
        let chunk_index = u32::from_le_bytes(data[25..29].try_into().unwrap());
        let chunk_count = u32::from_le_bytes(data[29..33].try_into().unwrap());
        if chunk_count == 0 || chunk_index >= chunk_count {
            return Err(NetError::BadPayload("invalid AoiDeltaFrame chunk metadata".into()));
        }
        let expected = FRAME_HEADER_SIZE
            .checked_add(upsert_count.checked_mul(12).ok_or_else(|| {
                NetError::BadPayload("AoiDeltaFrame size overflow".into())
            })?)
            .and_then(|size| size.checked_add(remove_count.checked_mul(4)?))
            .ok_or_else(|| NetError::BadPayload("AoiDeltaFrame size overflow".into()))?;
        if expected != data.len() || upsert_count > MAX_AOI_ENTITIES_PER_SNAPSHOT {
            return Err(NetError::BadPayload("invalid AoiDeltaFrame record counts".into()));
        }
        let mut upserts = Vec::with_capacity(upsert_count);
        let mut offset = FRAME_HEADER_SIZE;
        for _ in 0..upsert_count {
            upserts.push(QuantizedEntityNetState::decode(&data[offset..offset + 12])?);
            offset += 12;
        }
        let mut removes = Vec::with_capacity(remove_count);
        for _ in 0..remove_count {
            removes.push(u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()));
            offset += 4;
        }
        Ok(Self {
            server_tick: u32::from_le_bytes(data[0..4].try_into().unwrap()),
            baseline_tick: u32::from_le_bytes(data[4..8].try_into().unwrap()),
            last_acked_seq: u32::from_le_bytes(data[8..12].try_into().unwrap()),
            self_x_q16: i16::from_le_bytes(data[12..14].try_into().unwrap()),
            self_z_q16: i16::from_le_bytes(data[14..16].try_into().unwrap()),
            hp_pct: data[16],
            hunger_pct: data[17],
            sanity_pct: data[18],
            temp_c_i8: data[19] as i8,
            is_full_resync: data[20] == 1,
            chunk_index,
            chunk_count,
            upserts,
            removes,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AoiMetrics {
    pub delta_bytes: u64,
    pub full_equivalent_bytes: u64,
    pub compression_ratio: f32,
}

#[derive(Debug, Clone)]
pub struct ClientAoiTracker {
    config: AoiConfig,
    baseline_tick: Option<u32>,
    acknowledged: HashMap<u32, QuantizedEntityNetState>,
    pending: BTreeMap<u32, PendingAoiSnapshot>,
    metrics: AoiMetrics,
}

#[derive(Debug, Clone)]
struct PendingAoiSnapshot {
    entities: HashMap<u32, QuantizedEntityNetState>,
    acknowledged_chunks: Vec<bool>,
}

impl ClientAoiTracker {
    pub fn new(config: AoiConfig) -> Self {
        Self {
            config: AoiConfig {
                radius: if config.radius.is_finite() { config.radius.max(0.0) } else { 0.0 },
                max_entities_per_packet: config.max_entities_per_packet.max(1),
                full_resync_interval_ticks: config.full_resync_interval_ticks,
            },
            baseline_tick: None,
            acknowledged: HashMap::new(),
            pending: BTreeMap::new(),
            metrics: AoiMetrics::default(),
        }
    }

    pub fn metrics(&self) -> AoiMetrics {
        self.metrics
    }

    pub fn invalidate_baseline(&mut self) {
        self.baseline_tick = None;
        self.acknowledged.clear();
        self.pending.clear();
    }

    pub fn build_delta_chunks(
        &mut self,
        server_tick: u32,
        last_acked_seq: u32,
        viewer_x: f32,
        viewer_z: f32,
        self_state: AoiSelfState,
        candidates: &[EntityNetSnapshot],
    ) -> Vec<AoiDeltaFrame> {
        let radius_sq = self.config.radius * self.config.radius;
        let mut relevant: Vec<(f32, QuantizedEntityNetState)> = candidates
            .iter()
            .copied()
            .map(QuantizedEntityNetState::from)
            .filter_map(|entity| {
                let dx = entity.x_q16 as f32 / 16.0 - viewer_x;
                let dz = entity.z_q16 as f32 / 16.0 - viewer_z;
                let distance_sq = dx * dx + dz * dz;
                (distance_sq <= radius_sq).then_some((distance_sq, entity))
            })
            .collect();
        relevant.sort_by(|(da, ea), (db, eb)| da.total_cmp(db).then(ea.entity_id.cmp(&eb.entity_id)));
        let ordered_ids: Vec<u32> = relevant.iter().map(|(_, entity)| entity.entity_id).collect();
        let current: HashMap<u32, QuantizedEntityNetState> = relevant
            .into_iter()
            .map(|(_, entity)| (entity.entity_id, entity))
            .collect();
        let full = self.baseline_tick.is_none()
            || self.config.full_resync_interval_ticks > 0
                && server_tick.wrapping_sub(self.baseline_tick.unwrap_or(server_tick))
                    >= self.config.full_resync_interval_ticks;
        let upserts: Vec<_> = ordered_ids
            .iter()
            .filter_map(|id| {
                let entity = current.get(id)?;
                (full || self.acknowledged.get(id) != Some(entity)).then_some(*entity)
            })
            .collect();
        let removes: Vec<_> = if full {
            Vec::new()
        } else {
            self.acknowledged
                .keys()
                .filter(|id| !current.contains_key(id))
                .copied()
                .collect()
        };
        let upserts = upserts;
        let mut removes = removes;
        removes.sort_unstable();
        let frame = AoiDeltaFrame {
            server_tick,
            baseline_tick: self.baseline_tick.unwrap_or(server_tick),
            last_acked_seq,
            self_x_q16: self_state.x_q16,
            self_z_q16: self_state.z_q16,
            hp_pct: self_state.hp_pct,
            hunger_pct: self_state.hunger_pct,
            sanity_pct: self_state.sanity_pct,
            temp_c_i8: self_state.temp_c_i8,
            is_full_resync: full,
            chunk_index: 0,
            chunk_count: 1,
            upserts,
            removes,
        };
        let chunks: Vec<_> = frame
            .encode_chunks_with_limit(self.config.max_entities_per_packet)
            .iter()
            .map(|encoded| Self::decode_frame_chunk(encoded).expect("locally encoded AOI frame"))
            .collect();
        let delta_bytes = chunks
            .iter()
            .map(|chunk| (chunk.encode().len() + HEADER_SIZE) as u64)
            .sum();
        let full_packet_capacity = self
            .config
            .max_entities_per_packet
            .max(1)
            .min(MAX_AOI_ENTITIES_PER_SNAPSHOT)
            .min(MAX_FRAME_PAYLOAD.saturating_sub(FRAME_HEADER_SIZE) / 12);
        let full_packet_count = current.len().max(1).div_ceil(full_packet_capacity);
        let full_equivalent_bytes =
            (full_packet_count * (HEADER_SIZE + FRAME_HEADER_SIZE) + current.len() * 12) as u64;
        self.metrics = AoiMetrics {
            delta_bytes,
            full_equivalent_bytes,
            compression_ratio: if full_equivalent_bytes == 0 {
                1.0
            } else {
                delta_bytes as f32 / full_equivalent_bytes as f32
            },
        };
        let chunk_count = chunks.first().map_or(1, |chunk| chunk.chunk_count as usize);
        self.pending.insert(
            server_tick,
            PendingAoiSnapshot {
                entities: current,
                acknowledged_chunks: vec![false; chunk_count],
            },
        );
        while self.pending.len() > 128 {
            if let Some(first) = self.pending.keys().next().copied() {
                self.pending.remove(&first);
            }
        }
        chunks
    }

    fn decode_frame_chunk(data: &[u8]) -> Result<AoiDeltaFrame, NetError> {
        AoiDeltaFrame::decode(data)
    }

    pub fn acknowledge(&mut self, server_tick: u32) -> bool {
        let Some(pending) = self.pending.get(&server_tick) else {
            if self.baseline_tick != Some(server_tick) {
                self.invalidate_baseline();
            }
            return false;
        };
        if pending.acknowledged_chunks.len() != 1 {
            return false;
        }
        let pending = self.pending.remove(&server_tick).expect("pending AOI snapshot exists");
        self.commit_baseline(server_tick, pending.entities);
        true
    }

    /// Marks one chunk received and advances the baseline only after every chunk is acknowledged.
    pub fn acknowledge_chunk(&mut self, server_tick: u32, chunk_index: u32) -> bool {
        let Some(pending) = self.pending.get_mut(&server_tick) else {
            if self.baseline_tick != Some(server_tick) {
                self.invalidate_baseline();
            }
            return false;
        };
        let Some(acknowledged) = pending.acknowledged_chunks.get_mut(chunk_index as usize) else {
            return false;
        };
        if *acknowledged {
            return false;
        }
        *acknowledged = true;
        if !pending.acknowledged_chunks.iter().all(|received| *received) {
            return false;
        }
        let pending = self.pending.remove(&server_tick).expect("pending AOI snapshot exists");
        self.commit_baseline(server_tick, pending.entities);
        true
    }

    /// Commits a pending multi-chunk snapshot once the client confirms every chunk arrived.
    pub fn acknowledge_all_chunks(&mut self, server_tick: u32) -> bool {
        let Some(pending) = self.pending.remove(&server_tick) else {
            if self.baseline_tick != Some(server_tick) {
                self.invalidate_baseline();
            }
            return false;
        };
        self.commit_baseline(server_tick, pending.entities);
        true
    }

    fn commit_baseline(
        &mut self,
        server_tick: u32,
        snapshot: HashMap<u32, QuantizedEntityNetState>,
    ) {
        self.acknowledged = snapshot;
        self.baseline_tick = Some(server_tick);
        self.pending.retain(|tick, _| *tick > server_tick);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity(entity_id: u32, x: i16) -> EntityNetSnapshot {
        EntityNetSnapshot {
            entity_id,
            x_q16: x,
            z_q16: 0,
            prefab_id: 1,
            sg_and_facing: 0,
            hp_pct: 100,
        }
    }

    fn self_state() -> AoiSelfState {
        AoiSelfState {
            x_q16: 0,
            z_q16: 0,
            hp_pct: 100,
            hunger_pct: 90,
            sanity_pct: 80,
            temp_c_i8: 20,
        }
    }

    #[test]
    fn aoi_delta_filtering_and_bandwidth_reduction() {
        let candidates: Vec<_> = (0..500).map(|id| entity(id, id as i16 * 8)).collect();
        let mut tracker = ClientAoiTracker::new(AoiConfig {
            radius: 20.0,
            max_entities_per_packet: 96,
            full_resync_interval_ticks: 0,
        });
        let first_chunks = tracker.build_delta_chunks(1, 0, 0.0, 0.0, self_state(), &candidates);
        assert_eq!(first_chunks.len(), 1);
        let first = &first_chunks[0];
        assert!(first.is_full_resync);
        assert!(first.upserts.iter().all(|item| item.x_q16 as f32 / 16.0 <= 20.0));
        assert_eq!(first.upserts.first().map(|item| item.entity_id), Some(0));
        let mut client_entities: HashMap<u32, QuantizedEntityNetState> = first
            .upserts
            .iter()
            .map(|entity| (entity.entity_id, *entity))
            .collect();
        assert!(tracker.acknowledge(1));
        let unchanged_chunks =
            tracker.build_delta_chunks(2, 0, 0.0, 0.0, self_state(), &candidates);
        assert_eq!(unchanged_chunks.len(), 1);
        let unchanged = &unchanged_chunks[0];
        assert!(unchanged.upserts.is_empty());
        assert!(unchanged.removes.is_empty());
        assert!(tracker.metrics().delta_bytes < tracker.metrics().full_equivalent_bytes);
        assert_eq!(tracker.metrics().delta_bytes, (FRAME_HEADER_SIZE + HEADER_SIZE) as u64);
        assert!((tracker.metrics().compression_ratio - 49.0 / 541.0).abs() < 0.001);
        let moved_chunks = tracker.build_delta_chunks(
            3,
            0,
            0.0,
            0.0,
            self_state(),
            &[entity(0, 16), entity(1, 1600), entity(600, 160)],
        );
        assert!(!moved_chunks.is_empty());
        for moved in &moved_chunks {
            for id in &moved.removes {
                client_entities.remove(id);
            }
            for item in &moved.upserts {
                client_entities.insert(item.entity_id, *item);
            }
        }
        assert_eq!(client_entities.len(), 2);
        assert!(client_entities.contains_key(&0) && client_entities.contains_key(&600));
        assert!(moved_chunks
            .iter()
            .all(|moved| moved.encode().len() <= MAX_UDP_PACKET));
    }

    #[test]
    fn frame_roundtrip_rejects_truncation_and_chunks_large_frames() {
        let frame = AoiDeltaFrame {
            server_tick: 10,
            baseline_tick: 8,
            last_acked_seq: 99,
            self_x_q16: 1,
            self_z_q16: -2,
            hp_pct: 100,
            hunger_pct: 80,
            sanity_pct: 70,
            temp_c_i8: 20,
            is_full_resync: false,
            chunk_index: 0,
            chunk_count: 1,
            upserts: (0..200)
                .map(|id| QuantizedEntityNetState {
                    entity_id: id,
                    ..QuantizedEntityNetState::default()
                })
                .collect(),
            removes: (300..700).collect(),
        };
        let chunks = frame.encode_chunks();
        assert!(chunks.len() > 1);
        assert!(chunks
            .iter()
            .all(|chunk| chunk.len() + HEADER_SIZE <= MAX_UDP_PACKET));
        for (index, chunk) in chunks.iter().enumerate() {
            let decoded = AoiDeltaFrame::decode(chunk).unwrap();
            assert_eq!(decoded.chunk_index, index as u32);
            assert_eq!(decoded.chunk_count, chunks.len() as u32);
        }
        for size in 0..FRAME_HEADER_SIZE {
            assert!(AoiDeltaFrame::decode(&vec![0; size]).is_err());
        }
    }

    #[test]
    fn multi_chunk_baseline_waits_for_every_acknowledgement() {
        let mut tracker = ClientAoiTracker::new(AoiConfig {
            radius: 100.0,
            max_entities_per_packet: 1,
            full_resync_interval_ticks: 0,
        });
        let candidates = [entity(1, 0), entity(2, 16)];
        let chunks = tracker.build_delta_chunks(1, 0, 0.0, 0.0, self_state(), &candidates);
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|chunk| chunk.chunk_count == 2));
        assert!(!tracker.acknowledge(1));
        assert!(!tracker.acknowledge_chunk(1, 1));
        assert!(tracker.acknowledge_chunk(1, 0));

        let stationary = tracker.build_delta_chunks(2, 0, 0.0, 0.0, self_state(), &candidates);
        assert_eq!(stationary.len(), 1);
        assert!(stationary.iter().all(|chunk| !chunk.is_full_resync));
        assert!(stationary.iter().all(|chunk| chunk.upserts.is_empty()));
    }
}
