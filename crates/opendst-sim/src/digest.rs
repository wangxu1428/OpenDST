//! Deterministic, SipHash-free 128-bit digest (dual FNV-1a) for authoritative world state.
//!
//! Excludes memory addresses, heap iteration order, and wall-clock timestamps so
//! single-threaded and multi-threaded runs produce bit-for-bit identical digests.

use opendst_world::{NetVarValue, ShardKind, WorldState};
use serde::{Deserialize, Serialize};
use std::fmt;

const FNV1A_64_OFFSET_LO: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_64_PRIME_LO: u64 = 0x0000_0100_0000_01b3;
const FNV1A_64_OFFSET_HI: u64 = 0x8422_2325_cbf2_9ce4;
const FNV1A_64_PRIME_HI: u64 = 0x0000_01b3_0000_0101;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct WorldDigest {
    pub lo: u64,
    pub hi: u64,
}

impl WorldDigest {
    pub fn to_hex(self) -> String {
        format!("{:016x}{:016x}", self.hi, self.lo)
    }

    pub fn as_u64(self) -> u64 {
        self.lo
    }
}

impl fmt::Display for WorldDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}{:016x}", self.hi, self.lo)
    }
}

pub struct DigestHasher {
    lo: u64,
    hi: u64,
}

impl Default for DigestHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl DigestHasher {
    pub const fn new() -> Self {
        Self {
            lo: FNV1A_64_OFFSET_LO,
            hi: FNV1A_64_OFFSET_HI,
        }
    }

    #[inline]
    pub fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.lo ^= b as u64;
            self.lo = self.lo.wrapping_mul(FNV1A_64_PRIME_LO);
            self.hi ^= (b as u64).rotate_left(3);
            self.hi = self.hi.wrapping_mul(FNV1A_64_PRIME_HI);
        }
    }

    #[inline]
    pub fn write_u8(&mut self, v: u8) {
        self.write_bytes(&[v]);
    }

    #[inline]
    pub fn write_u16(&mut self, v: u16) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    pub fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    pub fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    pub fn write_f32(&mut self, v: f32) {
        let norm = if v == 0.0 { 0.0f32 } else { v };
        self.write_u32(norm.to_bits());
    }

    #[inline]
    pub fn write_f64(&mut self, v: f64) {
        let norm = if v == 0.0 { 0.0f64 } else { v };
        self.write_u64(norm.to_bits());
    }

    #[inline]
    pub fn write_str(&mut self, s: &str) {
        self.write_u32(s.len() as u32);
        self.write_bytes(s.as_bytes());
    }

    #[inline]
    pub const fn finish(self) -> WorldDigest {
        WorldDigest {
            lo: self.lo,
            hi: self.hi,
        }
    }
}

/// Compute a canonical 128-bit digest of authoritative world state.
pub fn compute_world_digest(world: &WorldState) -> WorldDigest {
    compute_world_digest_version(world, true)
}

/// Compute the v0.4 N0 digest used to verify schema v1 snapshots.
pub fn compute_legacy_world_digest(world: &WorldState) -> WorldDigest {
    compute_world_digest_version(world, false)
}

fn compute_world_digest_version(world: &WorldState, include_n1_fields: bool) -> WorldDigest {
    let mut h = DigestHasher::new();
    h.write_u32(world.world_id().0);
    h.write_u8(match world.shard_kind() {
        ShardKind::Master => 1,
        ShardKind::Caves => 2,
    });
    h.write_u64(world.config().seed);
    h.write_u64(world.time.tick);
    h.write_f64(world.time.sim_time_sec);
    h.write_u64(world.alive_count() as u64);

    let slot_count = world.slot_count();
    for slot in 0..slot_count {
        if world.alive[slot] == 0 {
            continue;
        }
        h.write_u32(slot as u32);
        h.write_u32(world.generations[slot]);
        let prefab = world.prefab_name(world.prefab_ids[slot]).unwrap_or("");
        h.write_str(prefab);
        h.write_f32(world.pos_x[slot]);
        h.write_f32(world.pos_z[slot]);
        h.write_f32(world.vel_x[slot]);
        h.write_f32(world.vel_z[slot]);
        h.write_u8(world.dynamic_flag[slot]);
        h.write_u64(world.native_masks[slot]);
        h.write_f32(world.health[slot]);
        h.write_u16(world.resource_charges[slot]);
        if include_n1_fields {
            h.write_u8(world.sleeping[slot]);
            h.write_u64(world.wake_tick[slot]);
            h.write_u32(world.harvest_count[slot]);
        }
    }

    // Include netvars in canonical ascending ID order if present.
    if !world.netvars().is_empty() {
        h.write_u32(world.netvars().len() as u32);
        for (id, val) in world.netvars().iter_sorted() {
            h.write_u32(id.0);
            match val {
                NetVarValue::Bool(b) => {
                    h.write_u8(1);
                    h.write_u8(u8::from(*b));
                }
                NetVarValue::TinyByte(v) => {
                    h.write_u8(2);
                    h.write_u8(*v);
                }
                NetVarValue::SmallByte(v) => {
                    h.write_u8(3);
                    h.write_u8(*v);
                }
                NetVarValue::Byte(v) => {
                    h.write_u8(4);
                    h.write_u8(*v);
                }
                NetVarValue::ShortInt(v) => {
                    h.write_u8(5);
                    h.write_u16(*v as u16);
                }
                NetVarValue::UShortInt(v) => {
                    h.write_u8(6);
                    h.write_u16(*v);
                }
                NetVarValue::Int(v) => {
                    h.write_u8(7);
                    h.write_u32(*v as u32);
                }
                NetVarValue::UInt(v) => {
                    h.write_u8(8);
                    h.write_u32(*v);
                }
                NetVarValue::Float(v) => {
                    h.write_u8(9);
                    h.write_f32(*v);
                }
                NetVarValue::Hash(v) => {
                    h.write_u8(10);
                    h.write_u32(*v);
                }
                NetVarValue::String(s) => {
                    h.write_u8(11);
                    h.write_str(s);
                }
                NetVarValue::Entity(opt) => {
                    h.write_u8(12);
                    match opt {
                        Some(eid) => {
                            h.write_u8(1);
                            h.write_u32(*eid);
                        }
                        None => h.write_u8(0),
                    }
                }
                NetVarValue::ByteArray(bytes) => {
                    h.write_u8(13);
                    h.write_u32(bytes.len() as u32);
                    h.write_bytes(bytes);
                }
                NetVarValue::SmallByteArray(bytes) => {
                    h.write_u8(14);
                    h.write_u32(bytes.len() as u32);
                    h.write_bytes(bytes);
                }
                NetVarValue::UShortArray(vals) => {
                    h.write_u8(15);
                    h.write_u32(vals.len() as u32);
                    for v in vals {
                        h.write_u16(*v);
                    }
                }
                NetVarValue::Event(v) => {
                    h.write_u8(16);
                    h.write_u32(*v);
                }
            }
        }
    }

    h.finish()
}
