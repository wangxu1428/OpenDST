// License: LicenseRef-Freeware-Non-Commercial
//! Stage M4.5 Phase A: Multi-client `TheNet`/`TheShard` non-blocking loopback
//! synchronization, strict 2PC seamless Forest <-> Caves shard migration with
//! lost-Prepare/Commit-ACK reconciliation, `MigratedAway` cluster ownership
//! fencing, fixed-point Lua+native cleanup, transaction-scoped roster undo,
//! recursive `irreplaceable` container handling, and real O(1) vs O(N) spatial
//! benchmark.
//!
//! Strictly per-world / per-cluster isolated (zero process-global statics).
//! All wire frames are length-prefixed UTF-8 JSON capped at [`MAX_FRAME_BYTES`]
//! (4 MiB) with explicit deadlines and bounded per-client queues.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hint::black_box;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use mlua::{Lua, Table, Value};
use opendst_vfs::VirtualFs;
use opendst_world::world::ShardKind;
use serde::{Deserialize, Serialize};

use crate::entity_store::{extract_guid, lock_entities, normalize_tag, EntityStore};
use crate::server_env::{ConnectedClient, DedicatedServerConfig};
use crate::sim_host::OfficialSimHost;
use crate::snapshot::{
    compute_day_phase_01, export_hybrid_frame_from_store, HybridSimFrame, HybridSoundEvent,
    MAX_SNAPSHOT_ENTITIES,
};
use crate::worldgen_env::WorldGenConfig;
use crate::LuaError;

/// Maximum length-prefixed TCP payload size (4 MiB).
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Default accept/read/write timeout on loopback sockets and shard links.
pub const DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(15);

/// Maximum nesting depth when encoding/decoding lossless Lua save records.
const MAX_LUA_VALUE_DEPTH: usize = 32;

/// Maximum recursion depth when traversing nested carried containers.
const MAX_CONTAINER_DEPTH: usize = 16;

/// Maximum total nodes allowed in a single serialized Lua save record.
const MAX_LUA_VALUE_NODES: usize = 65_536;

/// Maximum queued outbound wire frames per non-blocking client connection.
const MAX_CLIENT_OUTBOUND_QUEUE: usize = 16;

/// Maximum queued ordinary control/error frames per client (redirect has its own slot).
const MAX_CLIENT_CTRL_QUEUE: usize = 8;

/// Maximum fixed-point passes when cleaning up entities spawned in `OnRemove`.
const MAX_CLEANUP_FIXPOINT_PASSES: usize = 8;

/// Maximum allowed player movement delta per single client Move RPC (world units).
const MAX_MOVE_STEP: f32 = 4.0;

/// Per-tick I/O budget when exporting/flushing non-blocking client broadcasts.
const MAX_TICK_IO_BUDGET: Duration = Duration::from_millis(50);

/// Default spatial query radius used for cross-client `HybridSimFrame` broadcasts.
pub const DEFAULT_MP_CULL_RADIUS: f32 = 64.0;

/// Strongly-typed lossless JSON representation of pure DST Lua data values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TypedLuaValue {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    Table(Vec<(TypedLuaValue, TypedLuaValue)>),
}

/// Lossless Lua slot key used in canonical recursive inventory snapshots.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TypedSlotKey {
    Int(i64),
    Str(String),
    Bytes(Vec<u8>),
}

impl TypedSlotKey {
    fn to_lua_value(&self, lua: &Lua) -> Result<Value, LuaError> {
        Ok(match self {
            TypedSlotKey::Int(i) => Value::Integer(*i),
            TypedSlotKey::Str(s) => Value::String(lua.create_string(s.as_bytes())?),
            TypedSlotKey::Bytes(b) => Value::String(lua.create_string(b.as_slice())?),
        })
    }

    fn from_lua_value(val: &Value) -> Result<Self, LuaError> {
        match val {
            Value::Integer(i) => Ok(TypedSlotKey::Int(*i)),
            Value::Number(n)
                if n.is_finite()
                    && n.fract() == 0.0
                    && *n >= (i64::MIN as f64)
                    && *n < (i64::MAX as f64) =>
            {
                Ok(TypedSlotKey::Int(*n as i64))
            }
            Value::String(s) => {
                let raw = s.as_bytes();
                match std::str::from_utf8(&raw) {
                    Ok(utf8) => Ok(TypedSlotKey::Str(utf8.to_string())),
                    Err(_) => Ok(TypedSlotKey::Bytes(raw.to_vec())),
                }
            }
            other => Err(LuaError::Runtime(format!(
                "unsupported inventory slot key type: {}",
                other.type_name()
            ))),
        }
    }
}

/// Deterministic 128-bit digest (dual independent FNV-1a lanes + length mix).
pub fn compute_payload_hash_hex(bytes: &[u8]) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for (idx, &b) in bytes.iter().enumerate() {
        h1 ^= b as u64;
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        h2 ^= (b as u64) ^ ((idx as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56);
        h2 = h2.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let len = bytes.len() as u64;
    h1 ^= len;
    h1 = h1.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h2 ^= len.rotate_left(17);
    h2 = h2.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    format!("{h1:016x}{h2:016x}")
}

/// Computes the canonical 128-bit `payload_hash` for a [`MigratePreparePacket`]
/// identically on both source and destination shards.
#[allow(clippy::too_many_arguments)]
pub fn compute_prepare_payload_hash(
    from_shard_id: &str,
    to_shard_id: &str,
    target_portal_id: u32,
    transfer_id: u64,
    ownership_generation: u64,
    userid: &str,
    display_name: &str,
    prefab: &str,
    expected_inventory: &[InventoryParityEntry],
    save_record: &TypedLuaValue,
    expected_health: f64,
    expected_hunger: f64,
    expected_sanity: f64,
) -> Result<String, LuaError> {
    let mut hash_input = serde_json::to_vec(&(
        from_shard_id,
        to_shard_id,
        target_portal_id,
        transfer_id,
        ownership_generation,
        userid,
        display_name,
        prefab,
        expected_inventory,
        save_record,
    ))
    .map_err(|e| LuaError::Runtime(format!("payload hash serialize error: {e}")))?;
    hash_input.extend_from_slice(&expected_health.to_le_bytes());
    hash_input.extend_from_slice(&expected_hunger.to_le_bytes());
    hash_input.extend_from_slice(&expected_sanity.to_le_bytes());
    Ok(compute_payload_hash_hex(&hash_input))
}

/// Encodes a Lua value losslessly into [`TypedLuaValue`].
pub fn encode_lua_value(
    val: Value,
    depth: usize,
    nodes: &mut usize,
    active_tables: &mut HashSet<usize>,
) -> Result<TypedLuaValue, LuaError> {
    *nodes = nodes.saturating_add(1);
    if *nodes > MAX_LUA_VALUE_NODES {
        return Err(LuaError::Runtime(format!(
            "save record exceeded {MAX_LUA_VALUE_NODES} nodes"
        )));
    }
    if depth > MAX_LUA_VALUE_DEPTH {
        return Err(LuaError::Runtime(format!(
            "save record exceeded max nesting depth {MAX_LUA_VALUE_DEPTH}"
        )));
    }
    match val {
        Value::Nil => Ok(TypedLuaValue::Nil),
        Value::Boolean(b) => Ok(TypedLuaValue::Bool(b)),
        Value::Integer(i) => Ok(TypedLuaValue::Int(i)),
        Value::Number(n) => {
            if !n.is_finite() {
                return Err(LuaError::Runtime(format!(
                    "non-finite float in save record: {n}"
                )));
            }
            if n.fract() == 0.0 && n >= (i64::MIN as f64) && n < (i64::MAX as f64) {
                Ok(TypedLuaValue::Int(n as i64))
            } else {
                Ok(TypedLuaValue::Float(n))
            }
        }
        Value::String(s) => {
            let raw = s.as_bytes();
            match std::str::from_utf8(&raw) {
                Ok(utf8) => Ok(TypedLuaValue::Str(utf8.to_string())),
                Err(_) => Ok(TypedLuaValue::Bytes(raw.to_vec())),
            }
        }
        Value::Table(tbl) => {
            let ptr = tbl.to_pointer() as usize;
            if !active_tables.insert(ptr) {
                return Err(LuaError::Runtime(
                    "cyclic Lua table detected in GetSaveRecord()".to_string(),
                ));
            }
            let mut entries = Vec::new();
            for pair in tbl.pairs::<Value, Value>() {
                let (k, v) = pair?;
                let ek = match k {
                    Value::Boolean(_)
                    | Value::Integer(_)
                    | Value::Number(_)
                    | Value::String(_) => encode_lua_value(k, depth + 1, nodes, active_tables)?,
                    other => {
                        active_tables.remove(&ptr);
                        return Err(LuaError::Runtime(format!(
                            "unsupported table key type in save record: {}",
                            other.type_name()
                        )));
                    }
                };
                match v {
                    Value::Nil => continue,
                    Value::Boolean(_)
                    | Value::Integer(_)
                    | Value::Number(_)
                    | Value::String(_)
                    | Value::Table(_) => {
                        let ev = encode_lua_value(v, depth + 1, nodes, active_tables)?;
                        entries.push((ek, ev));
                    }
                    other => {
                        active_tables.remove(&ptr);
                        return Err(LuaError::Runtime(format!(
                            "unsupported table value type in save record: {}",
                            other.type_name()
                        )));
                    }
                }
            }
            active_tables.remove(&ptr);
            Ok(TypedLuaValue::Table(entries))
        }
        other => Err(LuaError::Runtime(format!(
            "unsupported value type in save record: {}",
            other.type_name()
        ))),
    }
}

/// Decodes a [`TypedLuaValue`] back into a live Lua value on `lua`.
pub fn decode_lua_value(
    lua: &Lua,
    tv: &TypedLuaValue,
    depth: usize,
    nodes: &mut usize,
) -> Result<Value, LuaError> {
    *nodes = nodes.saturating_add(1);
    if *nodes > MAX_LUA_VALUE_NODES {
        return Err(LuaError::Runtime(format!(
            "incoming save record exceeded {MAX_LUA_VALUE_NODES} nodes"
        )));
    }
    if depth > MAX_LUA_VALUE_DEPTH {
        return Err(LuaError::Runtime(format!(
            "incoming save record exceeded max depth {MAX_LUA_VALUE_DEPTH}"
        )));
    }
    Ok(match tv {
        TypedLuaValue::Nil => Value::Nil,
        TypedLuaValue::Bool(b) => Value::Boolean(*b),
        TypedLuaValue::Int(i) => Value::Integer(*i),
        TypedLuaValue::Float(f) => {
            if !f.is_finite() {
                return Err(LuaError::Runtime(format!(
                    "non-finite float in incoming save record: {f}"
                )));
            }
            Value::Number(*f)
        }
        TypedLuaValue::Str(s) => Value::String(lua.create_string(s.as_bytes())?),
        TypedLuaValue::Bytes(b) => Value::String(lua.create_string(b.as_slice())?),
        TypedLuaValue::Table(entries) => {
            let tbl = lua.create_table()?;
            for (k, v) in entries {
                let lk = decode_lua_value(lua, k, depth + 1, nodes)?;
                let lv = decode_lua_value(lua, v, depth + 1, nodes)?;
                if matches!(lk, Value::Nil) {
                    return Err(LuaError::Runtime(
                        "nil table key rejected in incoming save record".to_string(),
                    ));
                }
                tbl.raw_set(lk, lv)?;
            }
            Value::Table(tbl)
        }
    })
}

fn encode_frame_bytes<T: Serialize>(msg: &T) -> Result<Vec<u8>, LuaError> {
    let payload = serde_json::to_vec(msg)
        .map_err(|e| LuaError::Runtime(format!("wire serialize error: {e}")))?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(LuaError::Runtime(format!(
            "wire frame {} bytes exceeds cap {MAX_FRAME_BYTES}",
            payload.len()
        )));
    }
    let mut framed = Vec::with_capacity(4 + payload.len());
    framed.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    framed.extend_from_slice(&payload);
    Ok(framed)
}

fn remaining_timeout(deadline: Instant, op: &str) -> Result<Duration, LuaError> {
    let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
        return Err(LuaError::Runtime(format!(
            "wire {op} deadline exceeded (TimedOut)"
        )));
    };
    if rem.is_zero() {
        return Err(LuaError::Runtime(format!(
            "wire {op} deadline exceeded (TimedOut)"
        )));
    }
    Ok(rem)
}

fn write_all_deadline_progress(
    stream: &mut TcpStream,
    buf: &[u8],
    deadline: Instant,
) -> (usize, Result<(), LuaError>) {
    let mut written = 0usize;
    while written < buf.len() {
        let rem = match remaining_timeout(deadline, "write") {
            Ok(r) => r,
            Err(e) => return (written, Err(e)),
        };
        if let Err(e) = stream.set_write_timeout(Some(rem)) {
            return (
                written,
                Err(LuaError::Runtime(format!("set_write_timeout failed: {e}"))),
            );
        }
        let end = buf.len().min(written + 64 * 1024);
        match stream.write(&buf[written..end]) {
            Ok(0) => {
                return (
                    written,
                    Err(LuaError::Runtime("wire write closed (0 bytes)".to_string())),
                );
            }
            Ok(n) => written += n,
            Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return (
                    written,
                    Err(LuaError::Runtime(format!(
                        "wire write error ({:?}): {e}",
                        e.kind()
                    ))),
                );
            }
        }
    }
    (written, Ok(()))
}

/// Writes a length-prefixed JSON wire frame bounded by an absolute `Instant`
/// deadline, returning `(bytes_written, total_bytes, result)` for diagnostics.
pub fn write_wire_frame_deadline_progress<T: Serialize>(
    stream: &mut TcpStream,
    msg: &T,
    deadline: Instant,
) -> Result<(usize, usize, Result<(), LuaError>), LuaError> {
    let framed = encode_frame_bytes(msg)?;
    let total = framed.len();
    let (written, res) = write_all_deadline_progress(stream, &framed, deadline);
    if res.is_err() {
        return Ok((written, total, res));
    }
    let rem = match remaining_timeout(deadline, "flush") {
        Ok(r) => r,
        Err(e) => return Ok((written, total, Err(e))),
    };
    if let Err(e) = stream.set_write_timeout(Some(rem)) {
        return Ok((
            written,
            total,
            Err(LuaError::Runtime(format!("set_write_timeout failed: {e}"))),
        ));
    }
    if let Err(e) = stream.flush() {
        return Ok((
            written,
            total,
            Err(LuaError::Runtime(format!("wire flush error: {e}"))),
        ));
    }
    Ok((written, total, Ok(())))
}

fn write_all_deadline(
    stream: &mut TcpStream,
    buf: &[u8],
    deadline: Instant,
) -> Result<(), LuaError> {
    write_all_deadline_progress(stream, buf, deadline).1
}

fn read_exact_deadline(
    stream: &mut TcpStream,
    mut buf: &mut [u8],
    deadline: Instant,
    label: &str,
) -> Result<(), LuaError> {
    while !buf.is_empty() {
        let rem = remaining_timeout(deadline, "read")?;
        stream
            .set_read_timeout(Some(rem))
            .map_err(|e| LuaError::Runtime(format!("set_read_timeout failed: {e}")))?;
        match stream.read(buf) {
            Ok(0) => {
                return Err(LuaError::Runtime(format!("wire read {label} EOF")));
            }
            Ok(n) => buf = &mut buf[n..],
            Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(LuaError::Runtime(format!(
                    "wire read {label} error ({:?}): {e}",
                    e.kind()
                )));
            }
        }
    }
    Ok(())
}

/// Writes a length-prefixed JSON wire frame bounded by an absolute `Instant` deadline.
pub fn write_wire_frame_deadline<T: Serialize>(
    stream: &mut TcpStream,
    msg: &T,
    deadline: Instant,
) -> Result<(), LuaError> {
    let framed = encode_frame_bytes(msg)?;
    write_all_deadline(stream, &framed, deadline)?;
    let rem = remaining_timeout(deadline, "flush")?;
    stream
        .set_write_timeout(Some(rem))
        .map_err(|e| LuaError::Runtime(format!("set_write_timeout failed: {e}")))?;
    stream
        .flush()
        .map_err(|e| LuaError::Runtime(format!("wire flush error: {e}")))?;
    Ok(())
}

/// Writes a length-prefixed JSON wire frame with strict `MAX_FRAME_BYTES` cap.
pub fn write_wire_frame<T: Serialize>(stream: &mut TcpStream, msg: &T) -> Result<(), LuaError> {
    write_wire_frame_deadline(stream, msg, Instant::now() + DEFAULT_IO_TIMEOUT)
}

/// Reads a length-prefixed JSON wire frame bounded by an absolute `Instant` deadline.
pub fn read_wire_frame_deadline<T: for<'de> Deserialize<'de>>(
    stream: &mut TcpStream,
    deadline: Instant,
) -> Result<T, LuaError> {
    let mut len_bytes = [0u8; 4];
    read_exact_deadline(stream, &mut len_bytes, deadline, "len")?;
    let len = u32::from_le_bytes(len_bytes) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(LuaError::Runtime(format!(
            "invalid wire frame length {len} (max {MAX_FRAME_BYTES})"
        )));
    }
    let mut buf = vec![0u8; len];
    read_exact_deadline(stream, &mut buf, deadline, "body")?;
    serde_json::from_slice(&buf)
        .map_err(|e| LuaError::Runtime(format!("wire deserialize error: {e}")))
}

/// Reads a length-prefixed JSON wire frame with strict `MAX_FRAME_BYTES` cap.
pub fn read_wire_frame<T: for<'de> Deserialize<'de>>(
    stream: &mut TcpStream,
) -> Result<T, LuaError> {
    read_wire_frame_deadline(stream, Instant::now() + DEFAULT_IO_TIMEOUT)
}

fn configure_blocking_stream(stream: &TcpStream) -> Result<(), LuaError> {
    stream
        .set_nonblocking(false)
        .map_err(|e| LuaError::Runtime(format!("set_nonblocking(false) failed: {e}")))?;
    stream
        .set_nodelay(true)
        .map_err(|e| LuaError::Runtime(format!("set_nodelay failed: {e}")))?;
    stream
        .set_read_timeout(Some(DEFAULT_IO_TIMEOUT))
        .map_err(|e| LuaError::Runtime(format!("set_read_timeout failed: {e}")))?;
    stream
        .set_write_timeout(Some(DEFAULT_IO_TIMEOUT))
        .map_err(|e| LuaError::Runtime(format!("set_write_timeout failed: {e}")))?;
    Ok(())
}

fn configure_nonblocking_stream(stream: &TcpStream) -> Result<(), LuaError> {
    stream
        .set_nodelay(true)
        .map_err(|e| LuaError::Runtime(format!("set_nodelay failed: {e}")))?;
    stream
        .set_nonblocking(true)
        .map_err(|e| LuaError::Runtime(format!("set_nonblocking(true) failed: {e}")))?;
    Ok(())
}

/// Accepts one TCP stream within `timeout` using non-blocking polling.
pub fn accept_with_timeout(
    listener: &TcpListener,
    timeout: Duration,
) -> Result<(TcpStream, SocketAddr), LuaError> {
    listener
        .set_nonblocking(true)
        .map_err(|e| LuaError::Runtime(format!("listener set_nonblocking failed: {e}")))?;
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, addr)) => {
                configure_blocking_stream(&stream)?;
                return Ok((stream, addr));
            }
            Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(LuaError::Runtime(format!(
                        "listener accept timed out after {:?}",
                        timeout
                    )));
                }
                thread::sleep(Duration::from_millis(2));
            }
            Err(e) => {
                return Err(LuaError::Runtime(format!("listener accept failed: {e}")));
            }
        }
    }
}

/// Canonical cross-shard inventory parity entry preserving recursive container
/// path, exact typed slot keys, prefab name, and stack count.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct InventoryParityEntry {
    pub path: Vec<TypedSlotKey>,
    pub container_kind: String,
    pub prefab: String,
    pub stack_size: u32,
}

/// Source-side inventory item snapshot including live GUID & `irreplaceable` flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventorySnapshotItem {
    pub parity: InventoryParityEntry,
    pub owner_guid: u32,
    pub slot_key: TypedSlotKey,
    pub guid: u32,
    pub irreplaceable: bool,
}

/// Authoritative per-player state broadcast to every connected client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerNetState {
    pub client_id: u32,
    pub userid: String,
    pub display_name: String,
    pub prefab: String,
    pub guid: u32,
    pub pos: [f32; 3],
    pub health: f64,
    pub hunger: f64,
    pub sanity: f64,
}

/// Wire message sent by a client to an authoritative [`HybridShardNode`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClientWireMessage {
    Join {
        userid: String,
        display_name: String,
        prefab: String,
    },
    AttachMigrated {
        userid: String,
        display_name: String,
        expected_guid: u32,
        generation: u64,
        reservation_token: u64,
    },
    ResumeSession {
        userid: String,
        display_name: String,
        expected_guid: u32,
        generation: u64,
        resume_token: u64,
    },
    Move {
        client_id: u32,
        seq: u64,
        dx: f32,
        dz: f32,
    },
    Leave {
        client_id: u32,
    },
}

/// Wire message broadcast from an authoritative [`HybridShardNode`] to clients.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ServerWireMessage {
    Welcome {
        client_id: u32,
        shard_id: String,
        player_guid: u32,
        generation: u64,
        resume_token: u64,
        sim_tick: u64,
        initial_pos: [f32; 3],
    },
    RedirectToShard {
        to_shard_id: String,
        target_addr: String,
        transfer_id: u64,
        new_guid: u32,
        generation: u64,
        reservation_token: u64,
    },
    FrameBroadcast {
        shard_id: String,
        sim_tick: u64,
        frame: HybridSimFrame,
        players: Vec<PlayerNetState>,
    },
    Error {
        message: String,
    },
}

/// Terminal / in-progress state of a 2PC inbound migration transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferState {
    PendingIn,
    PromotingUncertain,
    PromotionFailedCleanupPending,
    Committed,
    RetiredOwner,
    OwnerUnavailable,
    TerminalAborted,
    TerminalRejected,
    CleanupPending,
    ProtocolError,
    NotFound,
}

/// Phase-1 2PC migration prepare packet carrying save record + expected parity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MigratePreparePacket {
    pub transfer_id: u64,
    pub ownership_generation: u64,
    pub from_shard_id: String,
    pub to_shard_id: String,
    pub target_portal_id: u32,
    pub userid: String,
    pub display_name: String,
    pub prefab: String,
    pub payload_hash: String,
    pub expected_health: f64,
    pub expected_hunger: f64,
    pub expected_sanity: f64,
    pub expected_inventory: Vec<InventoryParityEntry>,
    pub save_record: TypedLuaValue,
}

/// Response returned for `Prepare`, `Commit`, `Abort`, and `Status` RPCs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MigrateAck {
    pub responder_shard_id: String,
    pub transfer_id: u64,
    pub userid: String,
    pub payload_hash: String,
    pub ownership_generation: u64,
    pub state: TransferState,
    pub owner_live: bool,
    pub new_guid: u32,
    pub reservation_token: Option<u64>,
    pub prefab: String,
    pub health: f64,
    pub hunger: f64,
    pub sanity: f64,
    pub has_axe: bool,
    pub inventory: Vec<InventoryParityEntry>,
    pub placed_at_portal_id: Option<u32>,
    pub error: Option<String>,
}

/// Wire envelope for the 2PC inter-shard loopback TCP link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ShardLinkMessage {
    Prepare(MigratePreparePacket),
    Commit {
        from_shard_id: String,
        to_shard_id: String,
        transfer_id: u64,
        userid: String,
        payload_hash: String,
        ownership_generation: u64,
    },
    Abort {
        from_shard_id: String,
        to_shard_id: String,
        transfer_id: u64,
        userid: String,
        payload_hash: String,
        ownership_generation: u64,
    },
    Status {
        from_shard_id: String,
        to_shard_id: String,
        transfer_id: u64,
        userid: String,
        payload_hash: String,
        ownership_generation: u64,
    },
    Ack(MigrateAck),
}

/// Outcome returned by [`HybridShardNode::reconcile_outbound_migration`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileOutcome {
    Committed {
        new_guid: u32,
        reservation_token: u64,
    },
    RolledBack,
    StillUncertain(String),
}

/// Live snapshot of a player's state extracted directly from official Lua.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerVitalSnapshot {
    pub guid: u32,
    pub prefab: String,
    pub userid: String,
    pub display_name: String,
    pub pos: [f32; 3],
    pub health: f64,
    pub hunger: f64,
    pub sanity: f64,
    pub has_axe: bool,
    pub items: Vec<InventorySnapshotItem>,
}

impl PlayerVitalSnapshot {
    pub fn parity_inventory(&self) -> Vec<InventoryParityEntry> {
        let mut out: Vec<InventoryParityEntry> =
            self.items.iter().map(|i| i.parity.clone()).collect();
        out.sort();
        out
    }
}

/// Ownership lifecycle state enforcing cluster-wide single active ownership.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnershipPhase {
    Joining,
    Active,
    PendingIn,
    PendingOut,
    Retiring,
    MigratedAway {
        target_shard_id: String,
        transfer_id: u64,
        generation: u64,
    },
    Retired,
}

#[derive(Debug, Clone)]
struct OwnershipRecord {
    guid: u32,
    generation: u64,
    phase: OwnershipPhase,
    reservation_token: Option<u64>,
    resume_token: Option<u64>,
    resume_allowed: bool,
    pending_in_transfer_id: Option<u64>,
    known_tree_guids: BTreeSet<u32>,
}

/// Recoverable redirect claim surviving client disconnect during `PendingOut`
/// or failed redirect socket writes so clients recover via `ResumeSession`.
#[derive(Debug, Clone)]
struct RedirectClaim {
    resume_token: u64,
    src_guid: u32,
    to_shard_id: String,
    target_addr: Option<SocketAddr>,
    transfer_id: u64,
    new_guid: u32,
    generation: u64,
    reservation_token: u64,
    consumed: bool,
}

/// Transaction-scoped roster delta so aborting/rolling back one transaction
/// never overwrites concurrent joins/disconnects of unrelated players.
#[derive(Debug, Clone)]
struct RosterDelta {
    userid: String,
    prior_entry: Option<ConnectedClient>,
}

/// Invocation state persisted BEFORE entering Lua `OnDropped`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropCallbackState {
    NotStarted,
    InvokedUncertain,
    Completed,
}

#[derive(Debug, Clone)]
struct DetachedIrreplaceable {
    owner_guid: u32,
    container_kind: String,
    slot_key: TypedSlotKey,
    guid: u32,
    detached: bool,
    restored: bool,
}

#[derive(Debug, Clone)]
struct ItemDropOp {
    guid: u32,
    removed_from_parent: bool,
    returned_to_scene: bool,
    positioned: bool,
    drop_state: DropCallbackState,
    dropped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboundJournalState {
    PreparedLocal,
    PrepareDispatched,
    PrepareUncertain,
    PreparedRemote,
    CommitDispatched,
    CommitUncertain,
    Committing,
    AbortedRemote,
    RollingBack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteDecisionProof {
    Aborted {
        responder_shard_id: String,
        transfer_id: u64,
        userid: String,
        payload_hash: String,
        generation: u64,
    },
    Committed {
        responder_shard_id: String,
        transfer_id: u64,
        userid: String,
        payload_hash: String,
        generation: u64,
        new_guid: u32,
        reservation_token: u64,
    },
}

#[derive(Debug, Clone)]
struct AllocInterval {
    pre_lua: HashSet<u32>,
    pre_rust: HashSet<u32>,
    upper_bound: Option<u32>,
    incomplete: bool,
}

struct PendingOutboundJournal {
    to_shard_id: String,
    userid: String,
    guid: u32,
    generation: u64,
    payload_hash: String,
    detached_items: Vec<DetachedIrreplaceable>,
    drop_ops: Vec<ItemDropOp>,
    // P1-04: transferable item GUIDs captured during prepare so absent-root
    // commit/retry still retires destination-committed items without touching
    // dropped irreplaceables!
    transferable_removal_guids: BTreeMap<u32, bool>,
    removal_guids: BTreeMap<u32, bool>,
    despawn_started: bool,
    remote_dispatched: bool,
    state: OutboundJournalState,
    remote_proof: Option<RemoteDecisionProof>,
    disconnected_during_pending_out: bool,
    despawned: bool,
}

struct InboundTransferRecord {
    userid: String,
    display_name: String,
    prefab: String,
    payload_hash: String,
    generation: u64,
    owned_guids: BTreeSet<u32>,
    // P0-01 + P1-02: separate disjoint staging & promotion allocation intervals;
    // set to None on terminal Committed/TerminalAborted/TerminalRejected to drop
    // 100% of world-sized HashSet heap capacity immediately!
    staging_interval: Option<AllocInterval>,
    promotion_interval: Option<AllocInterval>,
    prior_ownership: Option<OwnershipRecord>,
    roster_delta: Option<RosterDelta>,
    pre_all_players_guids: HashSet<u32>,
    state: TransferState,
    ack: MigrateAck,
}

#[derive(Debug, Clone)]
struct PendingRetireRecord {
    guid: u32,
    generation: u64,
    retiring_guids: BTreeMap<u32, bool>,
    last_error: String,
}

/// Pending client handoff record preserved until flush & destination attach.
#[derive(Debug)]
pub struct PendingRedirectRecord {
    pub client_id: u32,
    pub userid: String,
    pub transfer_id: u64,
    pub to_shard_id: String,
    pub target_addr: Option<SocketAddr>,
    pub new_guid: u32,
    pub generation: u64,
    pub reservation_token: u64,
    pub redirect_enqueued: bool,
    pub flushed: bool,
    stream: Option<TcpStream>,
    io: Option<NonBlockingFrameState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutFrameKind {
    Redirect,
    Ctrl,
    Data,
}

#[derive(Debug)]
struct NonBlockingFrameState {
    in_len_buf: [u8; 4],
    in_len_pos: usize,
    in_body_buf: Vec<u8>,
    in_body_pos: usize,
    pending_redirect_frame: Option<Vec<u8>>,
    ctrl_queue: VecDeque<Vec<u8>>,
    out_queue: VecDeque<Vec<u8>>,
    active_out: Option<(Vec<u8>, usize, OutFrameKind)>,
}

impl NonBlockingFrameState {
    fn new() -> Self {
        Self {
            in_len_buf: [0u8; 4],
            in_len_pos: 0,
            in_body_buf: Vec::new(),
            in_body_pos: 0,
            pending_redirect_frame: None,
            ctrl_queue: VecDeque::new(),
            out_queue: VecDeque::new(),
            active_out: None,
        }
    }

    fn enqueue_frame(&mut self, framed: Vec<u8>) -> Result<(), LuaError> {
        if self.out_queue.len() >= MAX_CLIENT_OUTBOUND_QUEUE {
            return Err(LuaError::Runtime(
                "client outbound queue overflow (slow consumer)".to_string(),
            ));
        }
        self.out_queue.push_back(framed);
        Ok(())
    }

    fn enqueue_control_frame(&mut self, framed: Vec<u8>) {
        // Coalesce duplicate trailing error frames and cap ordinary ctrl queue!
        if self.ctrl_queue.back().is_some_and(|last| last == &framed) {
            return;
        }
        if self.ctrl_queue.len() >= MAX_CLIENT_CTRL_QUEUE {
            self.ctrl_queue.pop_front();
        }
        self.ctrl_queue.push_back(framed);
    }

    fn set_redirect_frame(&mut self, framed: Vec<u8>) {
        self.pending_redirect_frame = Some(framed);
    }

    fn redirect_frame_flushed(&self) -> bool {
        self.pending_redirect_frame.is_none()
            && !matches!(self.active_out, Some((_, _, OutFrameKind::Redirect)))
    }

    fn flush(&mut self, stream: &mut TcpStream, deadline: Instant) -> Result<bool, LuaError> {
        loop {
            // P2-01: allow pending_redirect_frame to preempt an ordinary frame
            // whose write_offset == 0 (preserving any partially written frame
            // with write_offset > 0 for TCP stream integrity!).
            if self.pending_redirect_frame.is_some() {
                if let Some((_, 0, kind)) = self.active_out {
                    if kind != OutFrameKind::Redirect {
                        let (frame, _, k) = self.active_out.take().unwrap();
                        match k {
                            OutFrameKind::Ctrl => self.ctrl_queue.push_front(frame),
                            OutFrameKind::Data => self.out_queue.push_front(frame),
                            OutFrameKind::Redirect => unreachable!(),
                        }
                    }
                }
            }
            if self.active_out.is_none() {
                if let Some(redir) = self.pending_redirect_frame.take() {
                    self.active_out = Some((redir, 0, OutFrameKind::Redirect));
                } else if let Some(ctrl) = self.ctrl_queue.pop_front() {
                    self.active_out = Some((ctrl, 0, OutFrameKind::Ctrl));
                } else if let Some(data) = self.out_queue.pop_front() {
                    self.active_out = Some((data, 0, OutFrameKind::Data));
                } else {
                    return Ok(true);
                }
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            let Some((ref front, ref mut pos, _kind)) = self.active_out else {
                unreachable!();
            };
            match stream.write(&front[*pos..]) {
                Ok(0) => {
                    return Err(LuaError::Runtime("client socket closed on write".to_string()));
                }
                Ok(n) => {
                    *pos += n;
                    if *pos >= front.len() {
                        self.active_out = None;
                    }
                }
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                    return Ok(false);
                }
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(LuaError::Runtime(format!("client write error: {e}")));
                }
            }
        }
    }

    fn try_read<T: for<'de> Deserialize<'de>>(
        &mut self,
        stream: &mut TcpStream,
    ) -> Result<Option<T>, LuaError> {
        loop {
            if self.in_len_pos < 4 {
                match stream.read(&mut self.in_len_buf[self.in_len_pos..]) {
                    Ok(0) => return Err(LuaError::Runtime("client socket EOF".to_string())),
                    Ok(n) => {
                        self.in_len_pos += n;
                        if self.in_len_pos < 4 {
                            return Ok(None);
                        }
                        let len = u32::from_le_bytes(self.in_len_buf) as usize;
                        if len == 0 || len > MAX_FRAME_BYTES {
                            return Err(LuaError::Runtime(format!(
                                "invalid wire frame length {len}"
                            )));
                        }
                        self.in_body_buf = vec![0u8; len];
                        self.in_body_pos = 0;
                    }
                    Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                    Err(e) => {
                        return Err(LuaError::Runtime(format!("client read len error: {e}")));
                    }
                }
            }
            if self.in_body_pos < self.in_body_buf.len() {
                match stream.read(&mut self.in_body_buf[self.in_body_pos..]) {
                    Ok(0) => {
                        return Err(LuaError::Runtime("client socket EOF in body".to_string()));
                    }
                    Ok(n) => {
                        self.in_body_pos += n;
                        if self.in_body_pos < self.in_body_buf.len() {
                            return Ok(None);
                        }
                    }
                    Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                    Err(e) => {
                        return Err(LuaError::Runtime(format!("client read body error: {e}")));
                    }
                }
            }
            let msg: T = serde_json::from_slice(&self.in_body_buf)
                .map_err(|e| LuaError::Runtime(format!("client deserialize error: {e}")))?;
            self.in_len_pos = 0;
            self.in_body_buf.clear();
            self.in_body_pos = 0;
            return Ok(Some(msg));
        }
    }
}

struct ConnectedClientConn {
    userid: String,
    display_name: String,
    player_guid: u32,
    generation: u64,
    stream: TcpStream,
    io: NonBlockingFrameState,
}

/// Authoritative shard node wrapping one isolated [`OfficialSimHost`],
/// non-blocking client TCP listener, 2PC shard-link listener, ownership
/// registry, and recoverable transaction journals.
pub struct HybridShardNode {
    pub host: OfficialSimHost,
    pub shard_id: String,
    pub is_master: bool,
    client_listener: TcpListener,
    shard_listener: TcpListener,
    next_client_id: u32,
    next_generation: u64,
    next_reservation_token: u64,
    rpc_rr_cursor: usize,
    broadcast_rr_cursor: usize,
    clients: HashMap<u32, ConnectedClientConn>,
    ownership: HashMap<String, OwnershipRecord>,
    inbound_transfers: HashMap<(String, u64), InboundTransferRecord>,
    pending_outbound: HashMap<u64, PendingOutboundJournal>,
    pending_redirects: HashMap<u32, PendingRedirectRecord>,
    redirect_claims: HashMap<String, RedirectClaim>,
    pending_retires: HashMap<String, PendingRetireRecord>,
    // Deterministic fault-injection hooks for tests.
    simulate_lost_prepare_ack: bool,
    simulate_lost_commit_ack: bool,
    inject_dst_post_spawn_error: bool,
    inject_detach_fail_on_index: Option<usize>,
    inject_commit_fail_after_first_drop: bool,
    inject_outbound_after_detach_error: bool,
    inject_join_after_spawn_error: bool,
    inject_inbound_abort_cleanup_error: bool,
    inject_disconnect_remove_error: bool,
    inject_prepare_post_fail_snapshot_error: bool,
    spoof_responder_shard_id: Option<String>,
}

impl HybridShardNode {
    pub fn boot_from_worldgen(
        vfs: Arc<VirtualFs>,
        worldgen_cfg: &WorldGenConfig,
        server_cfg: &DedicatedServerConfig,
    ) -> Result<Self, LuaError> {
        let host = OfficialSimHost::boot_from_worldgen(vfs, worldgen_cfg, server_cfg)?;
        Self::from_host(host, server_cfg)
    }

    pub fn boot_from_save_lua(
        vfs: Arc<VirtualFs>,
        world_save_lua: &str,
        server_cfg: &DedicatedServerConfig,
    ) -> Result<Self, LuaError> {
        let host = OfficialSimHost::boot_from_save_lua(vfs, world_save_lua, server_cfg)?;
        Self::from_host(host, server_cfg)
    }

    fn from_host(
        host: OfficialSimHost,
        server_cfg: &DedicatedServerConfig,
    ) -> Result<Self, LuaError> {
        let client_listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| LuaError::Runtime(format!("bind client listener failed: {e}")))?;
        let shard_listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| LuaError::Runtime(format!("bind shard listener failed: {e}")))?;
        Ok(Self {
            host,
            shard_id: server_cfg.shard_id.clone(),
            is_master: server_cfg.is_master(),
            client_listener,
            shard_listener,
            next_client_id: 1,
            next_generation: 1,
            next_reservation_token: 1001,
            rpc_rr_cursor: 0,
            broadcast_rr_cursor: 0,
            clients: HashMap::new(),
            ownership: HashMap::new(),
            inbound_transfers: HashMap::new(),
            pending_outbound: HashMap::new(),
            pending_redirects: HashMap::new(),
            redirect_claims: HashMap::new(),
            pending_retires: HashMap::new(),
            simulate_lost_prepare_ack: false,
            simulate_lost_commit_ack: false,
            inject_dst_post_spawn_error: false,
            inject_detach_fail_on_index: None,
            inject_commit_fail_after_first_drop: false,
            inject_outbound_after_detach_error: false,
            inject_join_after_spawn_error: false,
            inject_inbound_abort_cleanup_error: false,
            inject_disconnect_remove_error: false,
            inject_prepare_post_fail_snapshot_error: false,
            spoof_responder_shard_id: None,
        })
    }

    pub fn set_inject_prepare_post_fail_snapshot_error(&mut self, enable: bool) {
        self.inject_prepare_post_fail_snapshot_error = enable;
    }

    pub fn set_redirect_claim_addr(
        &mut self,
        userid: &str,
        target_addr: SocketAddr,
    ) -> Result<(), LuaError> {
        let Some(claim) = self.redirect_claims.get_mut(userid) else {
            return Err(LuaError::Runtime(format!(
                "no redirect claim recorded for userid '{userid}'"
            )));
        };
        claim.target_addr = Some(target_addr);
        Ok(())
    }

    pub fn refresh_owner_tree_guids(&mut self, userid: &str, guid: u32) -> Result<(), LuaError> {
        let map = self.collect_player_tree_guids(guid)?;
        if let Some(rec) = self.ownership.get_mut(userid) {
            if rec.guid == guid {
                // P1-05: REPLACE (never monotonically accumulate) known_tree_guids!
                rec.known_tree_guids = map.into_keys().collect();
            }
        }
        Ok(())
    }

    pub fn set_simulate_lost_prepare_ack(&mut self, enable: bool) {
        self.simulate_lost_prepare_ack = enable;
    }

    pub fn set_simulate_lost_commit_ack(&mut self, enable: bool) {
        self.simulate_lost_commit_ack = enable;
    }

    pub fn set_inject_dst_post_spawn_error(&mut self, enable: bool) {
        self.inject_dst_post_spawn_error = enable;
    }

    pub fn set_inject_detach_fail_on_index(&mut self, idx: Option<usize>) {
        self.inject_detach_fail_on_index = idx;
    }

    pub fn set_inject_commit_fail_after_first_drop(&mut self, enable: bool) {
        self.inject_commit_fail_after_first_drop = enable;
    }

    pub fn set_inject_outbound_after_detach_error(&mut self, enable: bool) {
        self.inject_outbound_after_detach_error = enable;
    }

    pub fn set_inject_join_after_spawn_error(&mut self, enable: bool) {
        self.inject_join_after_spawn_error = enable;
    }

    pub fn set_inject_inbound_abort_cleanup_error(&mut self, enable: bool) {
        self.inject_inbound_abort_cleanup_error = enable;
    }

    pub fn set_inject_disconnect_remove_error(&mut self, enable: bool) {
        self.inject_disconnect_remove_error = enable;
    }

    pub fn set_spoof_responder_shard_id(&mut self, shard_id: Option<String>) {
        self.spoof_responder_shard_id = shard_id;
    }

    fn alloc_generation(&mut self) -> u64 {
        let g = self.next_generation;
        self.next_generation = self.next_generation.saturating_add(1);
        g
    }

    fn alloc_reservation_token(&mut self) -> u64 {
        let t = self.next_reservation_token;
        self.next_reservation_token = self.next_reservation_token.saturating_add(1);
        t
    }

    pub fn client_addr(&self) -> io::Result<SocketAddr> {
        self.client_listener.local_addr()
    }

    pub fn shard_link_addr(&self) -> io::Result<SocketAddr> {
        self.shard_listener.local_addr()
    }

    pub fn connected_client_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.clients.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    pub fn pending_redirect_count(&self) -> usize {
        self.pending_redirects.len()
    }

    pub fn pending_redirect_flushed(&self, client_id: u32) -> Option<bool> {
        self.pending_redirects.get(&client_id).map(|r| r.flushed)
    }

    pub fn is_client_attached_for_owner(&self, userid: &str, guid: u32, generation: u64) -> bool {
        let attached = self.clients.values().any(|c| {
            c.userid == userid && c.player_guid == guid && c.generation == generation
        });
        let token_consumed = self.ownership.get(userid).is_some_and(|r| {
            r.phase == OwnershipPhase::Active
                && r.guid == guid
                && r.generation == generation
                && r.reservation_token.is_none()
        });
        attached && token_consumed
    }

    pub fn saturate_client_outbound_queue(&mut self, client_id: u32, count: usize) -> Result<usize, LuaError> {
        let Some(conn) = self.clients.get_mut(&client_id) else {
            return Err(LuaError::Runtime(format!("client {client_id} not connected")));
        };
        let mut pushed = 0usize;
        for i in 0..count {
            let framed = encode_frame_bytes(&ServerWireMessage::Error {
                message: format!("queue_fill_{i}"),
            })?;
            conn.io.enqueue_frame(framed)?;
            pushed += 1;
        }
        Ok(pushed)
    }

    pub fn has_pending_outbound(&self, transfer_id: u64) -> bool {
        self.pending_outbound.contains_key(&transfer_id)
    }

    pub fn pending_outbound_state(&self, transfer_id: u64) -> Option<OutboundJournalState> {
        self.pending_outbound.get(&transfer_id).map(|j| j.state)
    }

    pub fn outbound_item_drop_states(&self, transfer_id: u64) -> Option<Vec<(u32, DropCallbackState)>> {
        self.pending_outbound
            .get(&transfer_id)
            .map(|j| j.drop_ops.iter().map(|d| (d.guid, d.drop_state)).collect())
    }

    pub fn outbound_removal_guids(&self, transfer_id: u64) -> Option<BTreeMap<u32, bool>> {
        self.pending_outbound
            .get(&transfer_id)
            .map(|j| j.removal_guids.clone())
    }

    pub fn inbound_state(&self, from_shard_id: &str, transfer_id: u64) -> Option<TransferState> {
        self.inbound_transfers
            .get(&(from_shard_id.to_string(), transfer_id))
            .map(|r| r.state)
    }

    pub fn inbound_owned_guids(&self, from_shard_id: &str, transfer_id: u64) -> Option<BTreeSet<u32>> {
        self.inbound_transfers
            .get(&(from_shard_id.to_string(), transfer_id))
            .map(|r| r.owned_guids.clone())
    }

    pub fn ownership_phase(&self, userid: &str) -> Option<OwnershipPhase> {
        self.ownership.get(userid).map(|r| r.phase.clone())
    }

    pub fn ownership_reservation_token(&self, userid: &str) -> Option<u64> {
        self.ownership
            .get(userid)
            .and_then(|r| r.reservation_token)
    }

    pub fn ownership_resume_token(&self, userid: &str) -> Option<u64> {
        self.ownership.get(userid).and_then(|r| r.resume_token)
    }

    pub fn mark_outbound_prepare_uncertain(&mut self, transfer_id: u64) -> Result<(), LuaError> {
        let Some(j) = self.pending_outbound.get_mut(&transfer_id) else {
            return Err(LuaError::Runtime(format!("unknown transfer_id {transfer_id}")));
        };
        // P1-04: require PrepareDispatched (or already PrepareUncertain) so
        // remote_dispatched and uncertainty state never diverge!
        if !matches!(
            j.state,
            OutboundJournalState::PrepareDispatched | OutboundJournalState::PrepareUncertain
        ) {
            return Err(LuaError::Runtime(format!(
                "cannot enter PrepareUncertain from {:?}; dispatch Prepare first",
                j.state
            )));
        }
        j.state = OutboundJournalState::PrepareUncertain;
        j.remote_dispatched = true;
        Ok(())
    }

    pub fn mark_outbound_commit_uncertain(&mut self, transfer_id: u64) -> Result<(), LuaError> {
        let Some(j) = self.pending_outbound.get_mut(&transfer_id) else {
            return Err(LuaError::Runtime(format!("unknown transfer_id {transfer_id}")));
        };
        if !matches!(
            j.state,
            OutboundJournalState::PreparedRemote
                | OutboundJournalState::CommitDispatched
                | OutboundJournalState::CommitUncertain
        ) {
            return Err(LuaError::Runtime(format!(
                "cannot enter CommitUncertain from {:?}",
                j.state
            )));
        }
        j.state = OutboundJournalState::CommitUncertain;
        Ok(())
    }

    pub fn mark_outbound_prepare_dispatched(&mut self, transfer_id: u64) -> Result<(), LuaError> {
        let Some(j) = self.pending_outbound.get_mut(&transfer_id) else {
            return Err(LuaError::Runtime(format!("unknown transfer_id {transfer_id}")));
        };
        if j.state != OutboundJournalState::PreparedLocal {
            return Err(LuaError::Runtime(format!(
                "cannot enter PrepareDispatched from {:?}",
                j.state
            )));
        }
        j.state = OutboundJournalState::PrepareDispatched;
        j.remote_dispatched = true;
        Ok(())
    }

    pub fn mark_outbound_prepared_remote(&mut self, transfer_id: u64, ack: &MigrateAck) -> Result<(), LuaError> {
        let Some(j) = self.pending_outbound.get_mut(&transfer_id) else {
            return Err(LuaError::Runtime(format!("unknown transfer_id {transfer_id}")));
        };
        if !matches!(
            j.state,
            OutboundJournalState::PrepareDispatched | OutboundJournalState::PrepareUncertain
        ) {
            return Err(LuaError::Runtime(format!(
                "cannot enter PreparedRemote from {:?}",
                j.state
            )));
        }
        Self::verify_ack_identity(
            ack,
            &j.to_shard_id,
            transfer_id,
            &j.userid,
            &j.payload_hash,
            j.generation,
        )?;
        if ack.state != TransferState::PendingIn {
            return Err(LuaError::Runtime(format!(
                "PreparedRemote requires PendingIn ack, got {:?}",
                ack.state
            )));
        }
        j.state = OutboundJournalState::PreparedRemote;
        Ok(())
    }

    pub fn mark_outbound_commit_dispatched(&mut self, transfer_id: u64) -> Result<(), LuaError> {
        let Some(j) = self.pending_outbound.get_mut(&transfer_id) else {
            return Err(LuaError::Runtime(format!("unknown transfer_id {transfer_id}")));
        };
        if j.state != OutboundJournalState::PreparedRemote {
            return Err(LuaError::Runtime(format!(
                "cannot enter CommitDispatched from {:?}",
                j.state
            )));
        }
        j.state = OutboundJournalState::CommitDispatched;
        Ok(())
    }

    fn verify_ack_identity(
        ack: &MigrateAck,
        expected_shard_id: &str,
        transfer_id: u64,
        userid: &str,
        payload_hash: &str,
        generation: u64,
    ) -> Result<(), LuaError> {
        if ack.responder_shard_id != expected_shard_id
            || ack.transfer_id != transfer_id
            || ack.userid != userid
            || ack.payload_hash != payload_hash
            || ack.ownership_generation != generation
        {
            return Err(LuaError::Runtime(format!(
                "ack identity mismatch: expected shard='{expected_shard_id}' tid={transfer_id} uid='{userid}' gen={generation}, got shard='{}' tid={} uid='{}' gen={}",
                ack.responder_shard_id, ack.transfer_id, ack.userid, ack.ownership_generation
            )));
        }
        Ok(())
    }

    pub fn record_outbound_committed_proof_from_ack(
        &mut self,
        transfer_id: u64,
        ack: &MigrateAck,
    ) -> Result<(), LuaError> {
        let Some(j) = self.pending_outbound.get_mut(&transfer_id) else {
            return Err(LuaError::Runtime(format!("unknown transfer_id {transfer_id}")));
        };
        Self::verify_ack_identity(
            ack,
            &j.to_shard_id,
            transfer_id,
            &j.userid,
            &j.payload_hash,
            j.generation,
        )?;
        if !matches!(
            j.state,
            OutboundJournalState::PreparedRemote
                | OutboundJournalState::CommitDispatched
                | OutboundJournalState::CommitUncertain
                | OutboundJournalState::Committing
        ) {
            return Err(LuaError::Runtime(format!(
                "cannot record Committed proof in outbound state {:?}",
                j.state
            )));
        }
        if ack.state != TransferState::Committed {
            return Err(LuaError::Runtime(format!(
                "cannot record Committed proof from ack state {:?}",
                ack.state
            )));
        }
        let reservation_token = ack.reservation_token.ok_or_else(|| {
            LuaError::Runtime("Committed proof requires unconsumed reservation_token".to_string())
        })?;
        let new_proof = RemoteDecisionProof::Committed {
            responder_shard_id: ack.responder_shard_id.clone(),
            transfer_id: ack.transfer_id,
            userid: ack.userid.clone(),
            payload_hash: ack.payload_hash.clone(),
            generation: ack.ownership_generation,
            new_guid: ack.new_guid,
            reservation_token,
        };
        if let Some(ref existing) = j.remote_proof {
            if existing != &new_proof {
                return Err(LuaError::Runtime(
                    "immutable remote decision proof conflict: cannot overwrite existing proof with Committed"
                        .to_string(),
                ));
            }
            return Ok(());
        }
        j.remote_proof = Some(new_proof);
        Ok(())
    }

    pub fn record_outbound_aborted_proof_from_ack(
        &mut self,
        transfer_id: u64,
        ack: &MigrateAck,
    ) -> Result<(), LuaError> {
        let Some(j) = self.pending_outbound.get_mut(&transfer_id) else {
            return Err(LuaError::Runtime(format!("unknown transfer_id {transfer_id}")));
        };
        Self::verify_ack_identity(
            ack,
            &j.to_shard_id,
            transfer_id,
            &j.userid,
            &j.payload_hash,
            j.generation,
        )?;
        if !matches!(
            j.state,
            OutboundJournalState::PrepareDispatched
                | OutboundJournalState::PrepareUncertain
                | OutboundJournalState::PreparedRemote
                | OutboundJournalState::CommitDispatched
                | OutboundJournalState::CommitUncertain
                | OutboundJournalState::AbortedRemote
        ) {
            return Err(LuaError::Runtime(format!(
                "cannot record Aborted proof in outbound state {:?}",
                j.state
            )));
        }
        if !matches!(
            ack.state,
            TransferState::TerminalAborted | TransferState::TerminalRejected
        ) {
            return Err(LuaError::Runtime(format!(
                "cannot record Aborted proof from non-terminal ack state {:?}",
                ack.state
            )));
        }
        let new_proof = RemoteDecisionProof::Aborted {
            responder_shard_id: ack.responder_shard_id.clone(),
            transfer_id: ack.transfer_id,
            userid: ack.userid.clone(),
            payload_hash: ack.payload_hash.clone(),
            generation: ack.ownership_generation,
        };
        if let Some(ref existing) = j.remote_proof {
            if existing != &new_proof {
                return Err(LuaError::Runtime(
                    "immutable remote decision proof conflict: cannot overwrite Committed proof with Aborted"
                        .to_string(),
                ));
            }
            j.state = OutboundJournalState::AbortedRemote;
            return Ok(());
        }
        j.remote_proof = Some(new_proof);
        j.state = OutboundJournalState::AbortedRemote;
        Ok(())
    }

    /// Explicitly releases a `MigratedAway` fence (e.g. cluster-wide disconnect).
    pub fn release_migrated_away(&mut self, userid: &str) -> bool {
        if let Some(rec) = self.ownership.get_mut(userid) {
            if matches!(rec.phase, OwnershipPhase::MigratedAway { .. }) {
                rec.phase = OwnershipPhase::Retired;
                rec.reservation_token = None;
                rec.resume_token = None;
                rec.resume_allowed = false;
                rec.pending_in_transfer_id = None;
                rec.known_tree_guids.clear();
                self.redirect_claims.remove(userid);
                return true;
            }
        }
        false
    }

    pub fn register_active_owner(&mut self, userid: &str, guid: u32) -> Result<u64, LuaError> {
        if userid.trim().is_empty() {
            return Err(LuaError::Runtime(
                "register_active_owner rejected empty/whitespace userid".to_string(),
            ));
        }
        if let Some(rec) = self.ownership.get(userid) {
            if rec.phase != OwnershipPhase::Retired {
                return Err(LuaError::Runtime(format!(
                    "userid '{userid}' already has ownership ({:?})",
                    rec.phase
                )));
            }
        }
        let gen = self.alloc_generation();
        let mut known_tree_guids = BTreeSet::new();
        known_tree_guids.insert(guid);
        if let Ok(m) = self.collect_player_tree_guids(guid) {
            for g in m.into_keys() {
                known_tree_guids.insert(g);
            }
        }
        self.ownership.insert(
            userid.to_string(),
            OwnershipRecord {
                guid,
                generation: gen,
                phase: OwnershipPhase::Active,
                reservation_token: None,
                resume_token: None,
                resume_allowed: false,
                pending_in_transfer_id: None,
                known_tree_guids,
            },
        );
        Ok(gen)
    }

    fn snapshot_ent_guids(&self) -> Result<HashSet<u32>, LuaError> {
        let tbl: Table = self
            .host
            .runtime()
            .lua()
            .load(
                r#"
                local out = {}
                if type(rawget(_G, "Ents")) == "table" then
                    local i = 1
                    for g, _ in pairs(Ents) do
                        out[i] = g
                        i = i + 1
                    end
                end
                return out
                "#,
            )
            .eval()?;
        let mut set = HashSet::new();
        for g in tbl.sequence_values::<i64>() {
            set.insert(g? as u32);
        }
        Ok(set)
    }

    fn snapshot_native_guids(&self) -> Result<HashSet<u32>, LuaError> {
        let store = lock_entities(&self.host.bridge().entities)?;
        Ok(store.iter_live().map(|r| r.guid).collect())
    }

    fn snapshot_all_players_guids(&self) -> Result<HashSet<u32>, LuaError> {
        let tbl: Table = self
            .host
            .runtime()
            .lua()
            .load(
                r#"
                local out = {}
                if type(rawget(_G, "AllPlayers")) == "table" then
                    for i, p in ipairs(AllPlayers) do
                        if p ~= nil and p.GUID ~= nil then
                            out[i] = p.GUID
                        end
                    end
                end
                return out
                "#,
            )
            .eval()?;
        let mut set = HashSet::new();
        for g in tbl.sequence_values::<i64>() {
            set.insert(g? as u32);
        }
        Ok(set)
    }

    /// Transaction-scoped roster delta capture for a single `userid`.
    fn apply_roster_upsert(&self, client: ConnectedClient) -> Result<RosterDelta, LuaError> {
        let mut st = self
            .host
            .bridge()
            .state
            .lock()
            .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
        let prior_entry = st
            .connected_clients
            .iter()
            .position(|c| c.userid == client.userid)
            .map(|idx| st.connected_clients.remove(idx));
        let userid = client.userid.clone();
        st.connected_clients.push(client);
        st.client_in_world = !st.connected_clients.is_empty();
        Ok(RosterDelta {
            userid,
            prior_entry,
        })
    }

    /// Reverts ONLY this transaction's `userid` roster entry without touching
    /// concurrent joins/disconnects of unrelated players.
    fn undo_roster_delta(&self, delta: RosterDelta) -> Result<(), LuaError> {
        let mut st = self
            .host
            .bridge()
            .state
            .lock()
            .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
        st.connected_clients.retain(|c| c.userid != delta.userid);
        if let Some(prev) = delta.prior_entry {
            st.connected_clients.push(prev);
        }
        st.client_in_world = !st.connected_clients.is_empty();
        Ok(())
    }

    fn purge_sound_events_for_guids(&self, guids: &BTreeSet<u32>) -> Result<(), LuaError> {
        if guids.is_empty() {
            return Ok(());
        }
        let mut store = lock_entities(&self.host.bridge().entities)?;
        store.sound_events.retain(|ev| !guids.contains(&ev.guid));
        Ok(())
    }

    /// Bounded fixed-point cleanup retiring ALL transaction-owned Lua `Ents`
    /// AND native `EntityStore` entities, purging their buffered sound events,
    /// and persisting any newly discovered descendants spawned inside `OnRemove`
    /// into `owned_guids` across retries.
    fn cleanup_owned_guids_fixed_point(
        &mut self,
        owned_guids: &mut BTreeSet<u32>,
        pre_all_players_guids: &HashSet<u32>,
        roster_delta: Option<RosterDelta>,
    ) -> Result<(), LuaError> {
        let mut remove_errors: Vec<String> = Vec::new();
        for _pass in 0..MAX_CLEANUP_FIXPOINT_PASSES {
            // P1-01: ALWAYS purge AllPlayers for ALL owned_guids (even roots
            // already removed from Ents / native EntityStore!) BEFORE checking
            // whether any live entity removals remain.
            {
                let lua = self.host.runtime().lua();
                let owned_tbl = lua.create_table()?;
                for (i, g) in owned_guids.iter().enumerate() {
                    owned_tbl.raw_set(i + 1, *g as i64)?;
                }
                let keep_ap_tbl = lua.create_table()?;
                for (i, g) in pre_all_players_guids.iter().enumerate() {
                    keep_ap_tbl.raw_set(i + 1, *g as i64)?;
                }
                lua.load(
                    r#"
                    local owned_list, keep_ap = ...
                    local keep = {}
                    for _, g in ipairs(keep_ap) do keep[g] = true end
                    local remove_set = {}
                    for _, g in ipairs(owned_list) do remove_set[g] = true end
                    if type(rawget(_G, "AllPlayers")) == "table" then
                        for i = #AllPlayers, 1, -1 do
                            local p = AllPlayers[i]
                            if p == nil or (remove_set[p.GUID] and not keep[p.GUID]) then
                                table.remove(AllPlayers, i)
                            end
                        end
                    end
                    "#,
                )
                .call::<()>((owned_tbl, keep_ap_tbl))?;
            }
            let before_lua = self.snapshot_ent_guids()?;
            let before_rust = self.snapshot_native_guids()?;
            let mut sorted: Vec<u32> = owned_guids
                .iter()
                .copied()
                .filter(|g| before_lua.contains(g) || before_rust.contains(g))
                .collect();
            sorted.sort_unstable();
            if sorted.is_empty() {
                self.purge_sound_events_for_guids(owned_guids)?;
                if let Some(delta) = roster_delta {
                    self.undo_roster_delta(delta)?;
                }
                if !remove_errors.is_empty() {
                    return Err(LuaError::Runtime(format!(
                        "entity cleanup encountered errors: {}",
                        remove_errors.join("; ")
                    )));
                }
                return Ok(());
            }

            let lua = self.host.runtime().lua();
            let new_tbl = lua.create_table()?;
            for (i, g) in sorted.iter().enumerate() {
                new_tbl.raw_set(i + 1, *g as i64)?;
            }
            let keep_ap_tbl = lua.create_table()?;
            for (i, g) in pre_all_players_guids.iter().enumerate() {
                keep_ap_tbl.raw_set(i + 1, *g as i64)?;
            }

            let errs_tbl: Table = lua
                .load(
                    r#"
                    local new_guids, keep_ap = ...
                    local errs = {}
                    local keep = {}
                    for _, g in ipairs(keep_ap) do keep[g] = true end
                    local remove_set = {}
                    for _, g in ipairs(new_guids) do remove_set[g] = true end
                    if type(rawget(_G, "AllPlayers")) == "table" then
                        for i = #AllPlayers, 1, -1 do
                            local p = AllPlayers[i]
                            if p == nil or (remove_set[p.GUID] and not keep[p.GUID]) then
                                table.remove(AllPlayers, i)
                            end
                        end
                    end
                    for _, g in ipairs(new_guids) do
                        local e = Ents[g]
                        if e ~= nil then
                            if e.components ~= nil and e.components.inventory ~= nil then
                                e.components.inventory.itemslots = {}
                                e.components.inventory.equipslots = {}
                                e.components.inventory.activeitem = nil
                            end
                            if type(e.IsValid) == "function" and e:IsValid() and type(e.Remove) == "function" then
                                local ok, err = pcall(e.Remove, e)
                                if not ok then
                                    table.insert(errs, "guid=" .. tostring(g) .. ":" .. tostring(err))
                                end
                            end
                            Ents[g] = nil
                        end
                    end
                    return errs
                    "#,
                )
                .call((new_tbl, keep_ap_tbl))?;

            for e in errs_tbl.sequence_values::<String>() {
                remove_errors.push(e?);
            }
            // Capture ANY newly spawned descendants created during Remove() into owned_guids!
            let after_lua = self.snapshot_ent_guids()?;
            let after_rust = self.snapshot_native_guids()?;
            for g in after_lua.difference(&before_lua) {
                owned_guids.insert(*g);
            }
            for g in after_rust.difference(&before_rust) {
                owned_guids.insert(*g);
            }
            // Explicitly retire any lingering native EntityStore record even if Lua Remove() failed.
            {
                let mut store = lock_entities(&self.host.bridge().entities)?;
                for g in &sorted {
                    if store.is_valid(*g) {
                        store.retire(*g);
                    }
                }
            }
        }
        Err(LuaError::Runtime(format!(
            "fixed-point cleanup did not converge after {MAX_CLEANUP_FIXPOINT_PASSES} passes; errors={}",
            remove_errors.join("; ")
        )))
    }

    fn rollback_new_entities_fixed_point(
        &mut self,
        pre_lua_guids: &HashSet<u32>,
        pre_rust_guids: &HashSet<u32>,
        pre_all_players_guids: &HashSet<u32>,
        roster_delta: Option<RosterDelta>,
    ) -> Result<(), LuaError> {
        let cur_lua = self.snapshot_ent_guids()?;
        let cur_rust = self.snapshot_native_guids()?;
        let mut owned: BTreeSet<u32> = cur_lua.difference(pre_lua_guids).copied().collect();
        for g in cur_rust.difference(pre_rust_guids) {
            owned.insert(*g);
        }
        self.cleanup_owned_guids_fixed_point(&mut owned, pre_all_players_guids, roster_delta)
    }

    /// Accepts one client TCP connection (`Join`, `AttachMigrated`, or
    /// `ResumeSession`), enforcing empty-userid rejection, `MigratedAway`
    /// fencing, unique active ownership, single-use credentials, and
    /// fixed-point rollback on failure.
    pub fn accept_and_join_client(&mut self) -> Result<(u32, u32), LuaError> {
        let deadline = Instant::now() + DEFAULT_IO_TIMEOUT;
        let (mut stream, _peer) = accept_with_timeout(&self.client_listener, DEFAULT_IO_TIMEOUT)?;
        let msg: ClientWireMessage = read_wire_frame_deadline(&mut stream, deadline)?;
        match msg {
            ClientWireMessage::Join {
                userid,
                display_name,
                prefab,
            } => {
                if userid.trim().is_empty() {
                    let err_msg = "empty or whitespace userid rejected on Join".to_string();
                    let _ = write_wire_frame_deadline(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                        deadline,
                    );
                    return Err(LuaError::Runtime(err_msg));
                }
                if let Some(rec) = self.ownership.get(&userid) {
                    if rec.phase != OwnershipPhase::Retired {
                        let err_msg = format!(
                            "duplicate or fenced userid '{userid}' rejected on Join (phase={:?})",
                            rec.phase
                        );
                        let _ = write_wire_frame_deadline(
                            &mut stream,
                            &ServerWireMessage::Error {
                                message: err_msg.clone(),
                            },
                            deadline,
                        );
                        return Err(LuaError::Runtime(err_msg));
                    }
                }
                let pre_lua = self.snapshot_ent_guids()?;
                let pre_rust = self.snapshot_native_guids()?;
                let pre_ap = self.snapshot_all_players_guids()?;
                let prior_roster = {
                    let st = self.host.bridge().state.lock().map_err(|_| {
                        LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string())
                    })?;
                    st.connected_clients
                        .iter()
                        .find(|c| c.userid == userid)
                        .cloned()
                };
                let gen = self.alloc_generation();
                let resume_token = self.alloc_reservation_token();
                self.ownership.insert(
                    userid.clone(),
                    OwnershipRecord {
                        guid: 0,
                        generation: gen,
                        phase: OwnershipPhase::Joining,
                        reservation_token: None,
                        resume_token: None,
                        resume_allowed: false,
                        pending_in_transfer_id: None,
                        known_tree_guids: BTreeSet::new(),
                    },
                );

                let join_res = (|| -> Result<(u32, u32), LuaError> {
                    let player_guid = self.host.spawn_player(&prefab, &userid, &display_name)?;
                    if self.inject_join_after_spawn_error {
                        return Err(LuaError::Runtime(
                            "injected provisional join error after spawn".to_string(),
                        ));
                    }
                    let snap = self.read_player_vitals(player_guid)?;
                    if snap.userid != userid {
                        return Err(LuaError::Runtime(
                            "spawned player userid mismatch during join".to_string(),
                        ));
                    }
                    let sim_tick = self.current_tick()?;
                    let client_id = self.next_client_id;
                    self.next_client_id = self.next_client_id.saturating_add(1);
                    write_wire_frame_deadline(
                        &mut stream,
                        &ServerWireMessage::Welcome {
                            client_id,
                            shard_id: self.shard_id.clone(),
                            player_guid,
                            generation: gen,
                            resume_token,
                            sim_tick,
                            initial_pos: snap.pos,
                        },
                        deadline,
                    )?;
                    configure_nonblocking_stream(&stream)?;
                    Ok((client_id, player_guid))
                })();

                let (client_id, player_guid) = match join_res {
                    Ok(v) => v,
                    Err(err) => {
                        let delta = RosterDelta {
                            userid: userid.clone(),
                            prior_entry: prior_roster,
                        };
                        let cleanup_res = self.rollback_new_entities_fixed_point(
                            &pre_lua,
                            &pre_rust,
                            &pre_ap,
                            Some(delta),
                        );
                        self.ownership.remove(&userid);
                        let _ = write_wire_frame_deadline(
                            &mut stream,
                            &ServerWireMessage::Error {
                                message: err.to_string(),
                            },
                            deadline,
                        );
                        if let Err(ce) = cleanup_res {
                            return Err(LuaError::Runtime(format!("{err}; cleanup failed: {ce}")));
                        }
                        return Err(err);
                    }
                };

                let mut known_tree_guids = BTreeSet::new();
                known_tree_guids.insert(player_guid);
                if let Ok(m) = self.collect_player_tree_guids(player_guid) {
                    for g in m.into_keys() {
                        known_tree_guids.insert(g);
                    }
                }
                self.ownership.insert(
                    userid.clone(),
                    OwnershipRecord {
                        guid: player_guid,
                        generation: gen,
                        phase: OwnershipPhase::Active,
                        reservation_token: None,
                        resume_token: Some(resume_token),
                        resume_allowed: false,
                        pending_in_transfer_id: None,
                        known_tree_guids,
                    },
                );
                self.clients.insert(
                    client_id,
                    ConnectedClientConn {
                        userid,
                        display_name,
                        player_guid,
                        generation: gen,
                        stream,
                        io: NonBlockingFrameState::new(),
                    },
                );
                Ok((client_id, player_guid))
            }
            ClientWireMessage::AttachMigrated {
                userid,
                display_name,
                expected_guid,
                generation,
                reservation_token,
            } => {
                if userid.trim().is_empty() {
                    let err_msg = "empty or whitespace userid rejected on AttachMigrated".to_string();
                    let _ = write_wire_frame_deadline(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                        deadline,
                    );
                    return Err(LuaError::Runtime(err_msg));
                }
                let Some(own) = self.ownership.get(&userid).cloned() else {
                    let err_msg = format!("no active owner for userid '{userid}'");
                    let _ = write_wire_frame_deadline(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                        deadline,
                    );
                    return Err(LuaError::Runtime(err_msg));
                };
                if own.phase != OwnershipPhase::Active
                    || own.guid != expected_guid
                    || own.generation != generation
                    || own.reservation_token != Some(reservation_token)
                {
                    let err_msg = format!("invalid or consumed attach reservation for '{userid}'");
                    let _ = write_wire_frame_deadline(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                        deadline,
                    );
                    return Err(LuaError::Runtime(err_msg));
                }
                let snap = self.read_player_vitals(expected_guid)?;
                if snap.userid != userid {
                    let err_msg = format!("AttachMigrated userid mismatch for {expected_guid}");
                    let _ = write_wire_frame_deadline(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                        deadline,
                    );
                    return Err(LuaError::Runtime(err_msg));
                }
                let sim_tick = self.current_tick()?;
                let client_id = self.next_client_id;
                self.next_client_id = self.next_client_id.saturating_add(1);
                let new_resume_token = self.alloc_reservation_token();
                write_wire_frame_deadline(
                    &mut stream,
                    &ServerWireMessage::Welcome {
                        client_id,
                        shard_id: self.shard_id.clone(),
                        player_guid: expected_guid,
                        generation,
                        resume_token: new_resume_token,
                        sim_tick,
                        initial_pos: snap.pos,
                    },
                    deadline,
                )?;
                configure_nonblocking_stream(&stream)?;
                if let Some(rec) = self.ownership.get_mut(&userid) {
                    rec.reservation_token = None;
                    rec.resume_token = Some(new_resume_token);
                    rec.resume_allowed = false;
                }
                self.clients.insert(
                    client_id,
                    ConnectedClientConn {
                        userid,
                        display_name,
                        player_guid: expected_guid,
                        generation,
                        stream,
                        io: NonBlockingFrameState::new(),
                    },
                );
                Ok((client_id, expected_guid))
            }
            ClientWireMessage::ResumeSession {
                userid,
                display_name,
                expected_guid,
                generation,
                resume_token,
            } => {
                if userid.trim().is_empty() {
                    let err_msg = "empty or whitespace userid rejected on ResumeSession".to_string();
                    let _ = write_wire_frame_deadline(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                        deadline,
                    );
                    return Err(LuaError::Runtime(err_msg));
                }
                // P1-08 + P2-02: validate src_guid, generation, and resume_token
                // on RedirectClaim recovery over TCP!
                if let Some(claim) = self.redirect_claims.get_mut(&userid) {
                    if !claim.consumed
                        && claim.resume_token == resume_token
                        && claim.generation == generation
                        && claim.src_guid == expected_guid
                    {
                        if let Some(target_addr) = claim.target_addr {
                            let redir = ServerWireMessage::RedirectToShard {
                                to_shard_id: claim.to_shard_id.clone(),
                                target_addr: target_addr.to_string(),
                                transfer_id: claim.transfer_id,
                                new_guid: claim.new_guid,
                                generation: claim.generation,
                                reservation_token: claim.reservation_token,
                            };
                            write_wire_frame_deadline(&mut stream, &redir, deadline)?;
                            claim.consumed = true;
                            let new_guid = claim.new_guid;
                            if let Some(rec) = self
                                .pending_redirects
                                .values_mut()
                                .find(|r| r.userid == userid && r.transfer_id == claim.transfer_id)
                            {
                                rec.flushed = true;
                                rec.stream = None;
                                rec.io = None;
                            }
                            return Ok((0, new_guid));
                        }
                        let err_msg = format!(
                            "redirect claim for '{userid}' target address not yet configured"
                        );
                        let _ = write_wire_frame_deadline(
                            &mut stream,
                            &ServerWireMessage::Error {
                                message: err_msg.clone(),
                            },
                            deadline,
                        );
                        return Err(LuaError::Runtime(err_msg));
                    }
                }
                let Some(own) = self.ownership.get(&userid).cloned() else {
                    let err_msg = format!("no active owner to resume for userid '{userid}'");
                    let _ = write_wire_frame_deadline(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                        deadline,
                    );
                    return Err(LuaError::Runtime(err_msg));
                };
                if own.phase != OwnershipPhase::Active
                    || !own.resume_allowed
                    || own.guid != expected_guid
                    || own.generation != generation
                    || own.resume_token != Some(resume_token)
                    || self.clients.values().any(|c| c.userid == userid)
                {
                    let err_msg = format!("invalid, disabled, or consumed resume_token for '{userid}'");
                    let _ = write_wire_frame_deadline(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                        deadline,
                    );
                    return Err(LuaError::Runtime(err_msg));
                }
                let snap = self.read_player_vitals(expected_guid)?;
                if snap.userid != userid {
                    let err_msg = format!("ResumeSession userid mismatch for {expected_guid}");
                    let _ = write_wire_frame_deadline(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                        deadline,
                    );
                    return Err(LuaError::Runtime(err_msg));
                }
                let sim_tick = self.current_tick()?;
                let client_id = self.next_client_id;
                self.next_client_id = self.next_client_id.saturating_add(1);
                let next_resume_token = self.alloc_reservation_token();
                write_wire_frame_deadline(
                    &mut stream,
                    &ServerWireMessage::Welcome {
                        client_id,
                        shard_id: self.shard_id.clone(),
                        player_guid: expected_guid,
                        generation,
                        resume_token: next_resume_token,
                        sim_tick,
                        initial_pos: snap.pos,
                    },
                    deadline,
                )?;
                configure_nonblocking_stream(&stream)?;
                if let Some(rec) = self.ownership.get_mut(&userid) {
                    rec.resume_token = Some(next_resume_token);
                    rec.resume_allowed = false;
                }
                self.clients.insert(
                    client_id,
                    ConnectedClientConn {
                        userid,
                        display_name,
                        player_guid: expected_guid,
                        generation,
                        stream,
                        io: NonBlockingFrameState::new(),
                    },
                );
                Ok((client_id, expected_guid))
            }
            _ => {
                let err_msg = "expected Join, AttachMigrated, or ResumeSession as first frame".to_string();
                let _ = write_wire_frame_deadline(
                    &mut stream,
                    &ServerWireMessage::Error {
                        message: err_msg.clone(),
                    },
                    deadline,
                );
                Err(LuaError::Runtime(err_msg))
            }
        }
    }

    fn rotated_ids_from(mut ids: Vec<u32>, cursor: usize) -> Vec<u32> {
        ids.sort_unstable();
        if !ids.is_empty() {
            let rot = cursor % ids.len();
            ids.rotate_left(rot);
        }
        ids
    }

    /// Reads one RPC from requested clients using round-robin order and a hard
    /// deadline so one stalled client cannot starve or block healthy peers.
    pub fn process_client_rpcs(&mut self, client_ids: &[u32]) -> Result<usize, LuaError> {
        self.process_client_rpcs_with_budget(client_ids, Duration::from_millis(250))
    }

    pub fn process_client_rpcs_with_budget(
        &mut self,
        client_ids: &[u32],
        wait_budget: Duration,
    ) -> Result<usize, LuaError> {
        let mut applied = 0usize;
        let mut retire_ids = Vec::new();
        let allowed: HashSet<u32> = client_ids.iter().copied().collect();
        let filtered_ids: Vec<u32> = self
            .clients
            .keys()
            .copied()
            .filter(|id| allowed.contains(id))
            .collect();
        let total_candidates = filtered_ids.len();
        let mut pending = Self::rotated_ids_from(filtered_ids, self.rpc_rr_cursor);
        let mut serviced_ids: HashSet<u32> = HashSet::new();
        let deadline = Instant::now() + wait_budget;

        while !pending.is_empty() && Instant::now() < deadline {
            let mut progressed = false;
            let mut next_pending = Vec::with_capacity(pending.len());
            for cid in pending {
                if Instant::now() >= deadline {
                    next_pending.push(cid);
                    continue;
                }
                let read_res = {
                    let Some(conn) = self.clients.get_mut(&cid) else {
                        continue;
                    };
                    conn.io.try_read::<ClientWireMessage>(&mut conn.stream)
                };
                match read_res {
                    Ok(None) => next_pending.push(cid),
                    Err(err) => {
                        eprintln!("[m45-mp] isolating disconnected client {cid}: {err}");
                        retire_ids.push(cid);
                        serviced_ids.insert(cid);
                        progressed = true;
                    }
                    Ok(Some(msg)) => {
                        progressed = true;
                        serviced_ids.insert(cid);
                        let (guid, gen, userid) = {
                            let c = &self.clients[&cid];
                            (c.player_guid, c.generation, c.userid.clone())
                        };
                        let phase = self.ownership.get(&userid).map(|r| r.phase.clone());
                        let is_active = matches!(phase, Some(OwnershipPhase::Active));
                        let is_pending_out = matches!(phase, Some(OwnershipPhase::PendingOut));
                        match msg {
                            ClientWireMessage::Move {
                                client_id,
                                seq: _,
                                dx,
                                dz,
                            } if client_id == cid => {
                                if !is_active {
                                    if let Some(conn) = self.clients.get_mut(&cid) {
                                        if let Ok(b) = encode_frame_bytes(&ServerWireMessage::Error {
                                            message: format!(
                                                "movement blocked in ownership phase {phase:?}"
                                            ),
                                        }) {
                                            conn.io.enqueue_control_frame(b);
                                            let _ = conn.io.flush(&mut conn.stream, deadline);
                                        }
                                    }
                                    continue;
                                }
                                if !dx.is_finite() || !dz.is_finite() {
                                    retire_ids.push(cid);
                                    continue;
                                }
                                let cdx = dx.clamp(-MAX_MOVE_STEP, MAX_MOVE_STEP);
                                let cdz = dz.clamp(-MAX_MOVE_STEP, MAX_MOVE_STEP);
                                let move_res = self
                                    .host
                                    .runtime()
                                    .lua()
                                    .load(
                                        r#"
                                        local guid, userid, dx, dz = ...
                                        local p = Ents[guid]
                                        assert(p ~= nil and p:IsValid() and p.userid == userid, "player missing/mismatched on Move RPC")
                                        local x, y, z = p.Transform:GetWorldPosition()
                                        p.Transform:SetPosition(x + dx, y, z + dz)
                                        "#,
                                    )
                                    .call::<()>((guid as i64, userid.as_str(), cdx as f64, cdz as f64));
                                if let Err(err) = move_res {
                                    eprintln!(
                                        "[m45-mp] retiring client {cid} (gen={gen}) after Move error: {err}"
                                    );
                                    retire_ids.push(cid);
                                    continue;
                                }
                                applied += 1;
                            }
                            ClientWireMessage::Leave { client_id } if client_id == cid => {
                                if is_pending_out {
                                    self.mark_disconnected_during_pending_out(&userid, gen);
                                    self.clients.remove(&cid);
                                } else {
                                    retire_ids.push(cid);
                                }
                            }
                            other => {
                                eprintln!(
                                    "[m45-mp] retiring client {cid} on unexpected RPC: {other:?}"
                                );
                                retire_ids.push(cid);
                            }
                        }
                    }
                }
            }
            pending = next_pending;
            if !progressed && !pending.is_empty() {
                thread::sleep(Duration::from_millis(1));
            }
        }

        if total_candidates > 0 {
            let advance = if serviced_ids.is_empty() {
                1
            } else {
                serviced_ids.len()
            };
            self.rpc_rr_cursor = self.rpc_rr_cursor.wrapping_add(advance);
        }

        for cid in retire_ids {
            self.retire_disconnected_client(cid);
        }
        Ok(applied)
    }

    fn retire_disconnected_client(&mut self, cid: u32) {
        let Some(conn) = self.clients.remove(&cid) else {
            return;
        };
        let is_pending_out = self.ownership.get(&conn.userid).is_some_and(|r| {
            r.phase == OwnershipPhase::PendingOut && r.generation == conn.generation
        });
        if is_pending_out {
            self.mark_disconnected_during_pending_out(&conn.userid, conn.generation);
            return;
        }
        let is_migrated_away = self.ownership.get(&conn.userid).is_some_and(|r| {
            matches!(r.phase, OwnershipPhase::MigratedAway { .. })
        });
        if is_migrated_away {
            // Ordinary disconnect MUST NEVER clear MigratedAway!
            return;
        }
        let expected = [
            OwnershipPhase::Active,
            OwnershipPhase::Joining,
            OwnershipPhase::Retiring,
        ];
        // P1-01: build retirement from current live tree whenever root is alive;
        // fall back to known_tree_guids ONLY when root is missing, and filter
        // out items currently owned by other live players!
        let player_live = self.is_entity_valid(conn.player_guid).unwrap_or(false);
        let mut guids = if player_live {
            self.collect_player_tree_guids(conn.player_guid).unwrap_or_else(|_| {
                let mut m = BTreeMap::new();
                m.insert(conn.player_guid, false);
                m
            })
        } else {
            let other_owned = self
                .collect_other_live_players_item_guids(&conn.userid)
                .unwrap_or_default();
            let mut m = BTreeMap::new();
            if let Some(r) = self.ownership.get(&conn.userid) {
                for &g in &r.known_tree_guids {
                    if !other_owned.contains(&g) {
                        m.insert(g, false);
                    }
                }
            }
            m.entry(conn.player_guid).or_insert(false);
            m
        };
        if let Err(err) = self.despawn_player_scoped(
            conn.player_guid,
            &conn.userid,
            conn.generation,
            &expected,
            false,
            false,
            None,
            Some(&mut guids),
        ) {
            eprintln!(
                "[m45-mp] disconnect cleanup failed for '{}' (marking Retiring): {err}",
                conn.userid
            );
            if let Some(rec) = self.ownership.get_mut(&conn.userid) {
                if rec.generation == conn.generation
                    && !matches!(rec.phase, OwnershipPhase::MigratedAway { .. })
                {
                    rec.phase = OwnershipPhase::Retiring;
                    rec.reservation_token = None;
                    rec.resume_allowed = false;
                }
            }
            self.pending_retires.insert(
                conn.userid,
                PendingRetireRecord {
                    guid: conn.player_guid,
                    generation: conn.generation,
                    retiring_guids: guids,
                    last_error: err.to_string(),
                },
            );
        }
    }

    pub fn retry_pending_retire(&mut self, userid: &str) -> Result<(), LuaError> {
        let Some(mut pending) = self.pending_retires.remove(userid) else {
            return Ok(());
        };
        let expected = [OwnershipPhase::Retiring];
        match self.despawn_player_scoped(
            pending.guid,
            userid,
            pending.generation,
            &expected,
            true,
            false,
            None,
            Some(&mut pending.retiring_guids),
        ) {
            Ok(()) => Ok(()),
            Err(err) => {
                pending.last_error = err.to_string();
                self.pending_retires.insert(userid.to_string(), pending);
                Err(err)
            }
        }
    }

    fn mark_disconnected_during_pending_out(&mut self, userid: &str, gen: u64) {
        for j in self.pending_outbound.values_mut() {
            if j.userid == userid && j.generation == gen {
                j.disconnected_during_pending_out = true;
            }
        }
    }

    /// Dispatches `RedirectToShard` ONLY for an existing committed handoff
    /// record created atomically inside `commit_outbound_migration` (P1-07),
    /// using the dedicated `pending_redirect_frame` slot flushed ahead of
    /// ordinary control errors and broadcast frames (P2-02).
    #[allow(clippy::too_many_arguments)]
    pub fn redirect_and_detach_client(
        &mut self,
        client_id: u32,
        to_shard_id: &str,
        target_addr: SocketAddr,
        transfer_id: u64,
        new_guid: u32,
        generation: u64,
        reservation_token: u64,
    ) -> Result<bool, LuaError> {
        let Some(rec) = self.pending_redirects.get_mut(&client_id) else {
            return Err(LuaError::Runtime(format!(
                "redirect_and_detach_client refused: no committed handoff record for client {client_id}"
            )));
        };
        if rec.transfer_id != transfer_id
            || rec.to_shard_id != to_shard_id
            || rec.new_guid != new_guid
            || rec.generation != generation
            || rec.reservation_token != reservation_token
        {
            return Err(LuaError::Runtime(
                "redirect_and_detach_client metadata mismatch with committed handoff".to_string(),
            ));
        }
        rec.target_addr = Some(target_addr);
        let userid = rec.userid.clone();
        if let Some(claim) = self.redirect_claims.get_mut(&userid) {
            if claim.transfer_id == transfer_id {
                claim.target_addr = Some(target_addr);
            }
        }

        if !rec.redirect_enqueued {
            let framed = encode_frame_bytes(&ServerWireMessage::RedirectToShard {
                to_shard_id: to_shard_id.to_string(),
                target_addr: target_addr.to_string(),
                transfer_id,
                new_guid,
                generation,
                reservation_token,
            })?;
            let Some(io) = rec.io.as_mut() else {
                return Err(LuaError::Runtime(
                    "redirect_and_detach_client: socket already closed before enqueue".to_string(),
                ));
            };
            io.set_redirect_frame(framed);
            rec.redirect_enqueued = true;
        }
        if rec.flushed {
            return Ok(true);
        }
        let (Some(stream), Some(io)) = (rec.stream.as_mut(), rec.io.as_mut()) else {
            return Ok(false);
        };
        match io.flush(stream, Instant::now() + Duration::from_secs(2)) {
            Ok(all_done) => {
                if io.redirect_frame_flushed() {
                    rec.flushed = true;
                }
                if all_done {
                    rec.stream = None;
                    rec.io = None;
                }
                Ok(rec.flushed)
            }
            Err(_) => {
                // Keep handoff metadata + RedirectClaim for ResumeSession recovery; close dead socket.
                rec.stream = None;
                rec.io = None;
                Ok(false)
            }
        }
    }

    /// Continues flushing any partially written `PendingRedirect` sockets.
    pub fn flush_pending_redirects(&mut self, deadline: Instant) -> usize {
        let mut completed = 0usize;
        let ids: Vec<u32> = self.pending_redirects.keys().copied().collect();
        for cid in ids {
            if Instant::now() >= deadline {
                break;
            }
            if let Some(rec) = self.pending_redirects.get_mut(&cid) {
                if rec.redirect_enqueued && !rec.flushed {
                    if let (Some(stream), Some(io)) = (rec.stream.as_mut(), rec.io.as_mut()) {
                        match io.flush(stream, deadline) {
                            Ok(all_done) => {
                                if io.redirect_frame_flushed() {
                                    rec.flushed = true;
                                    completed += 1;
                                }
                                if all_done {
                                    rec.stream = None;
                                    rec.io = None;
                                }
                            }
                            Err(_) => {
                                rec.stream = None;
                                rec.io = None;
                            }
                        }
                    }
                }
            }
        }
        completed
    }

    pub fn confirm_redirect_completed(
        &mut self,
        client_id: u32,
        dst_attached: bool,
    ) -> Result<PendingRedirectRecord, LuaError> {
        let Some(rec) = self.pending_redirects.get(&client_id) else {
            return Err(LuaError::Runtime(format!(
                "confirm_redirect_completed: unknown client_id {client_id}"
            )));
        };
        if !rec.flushed {
            return Err(LuaError::Runtime(format!(
                "confirm_redirect_completed rejected: redirect frame for client {client_id} not yet flushed"
            )));
        }
        if !dst_attached {
            return Err(LuaError::Runtime(format!(
                "confirm_redirect_completed rejected: destination attach not confirmed for client {client_id}"
            )));
        }
        let removed = self.pending_redirects.remove(&client_id).unwrap();
        // P2-02: bind claim removal strictly to (userid, transfer_id, generation)!
        let remove_claim = self.redirect_claims.get(&removed.userid).is_some_and(|c| {
            c.transfer_id == removed.transfer_id && c.generation == removed.generation
        });
        if remove_claim {
            self.redirect_claims.remove(&removed.userid);
        }
        Ok(removed)
    }

    pub fn abandon_pending_redirect(&mut self, client_id: u32) -> Option<PendingRedirectRecord> {
        self.pending_redirects.remove(&client_id)
    }

    /// Collects live [`PlayerNetState`] isolating any invalid/non-active owner.
    pub fn collect_player_states(&mut self) -> Result<Vec<PlayerNetState>, LuaError> {
        let mut out = Vec::with_capacity(self.clients.len());
        let ids = self.connected_client_ids();
        let mut retire_ids = Vec::new();
        for cid in ids {
            let (guid, gen, userid, display_name) = {
                let conn = &self.clients[&cid];
                (
                    conn.player_guid,
                    conn.generation,
                    conn.userid.clone(),
                    conn.display_name.clone(),
                )
            };
            if guid == 0 {
                continue;
            }
            let is_active = self.ownership.get(&userid).is_some_and(|r| {
                r.phase == OwnershipPhase::Active && r.generation == gen && r.guid == guid
            });
            if !is_active {
                continue;
            }
            match self.read_player_vitals(guid) {
                Ok(v) if v.userid == userid => {
                    out.push(PlayerNetState {
                        client_id: cid,
                        userid,
                        display_name,
                        prefab: v.prefab,
                        guid: v.guid,
                        pos: v.pos,
                        health: v.health,
                        hunger: v.hunger,
                        sanity: v.sanity,
                    });
                }
                Ok(_) | Err(_) => {
                    eprintln!("[m45-mp] isolating invalid player state for client {cid} (gen={gen})");
                    retire_ids.push(cid);
                }
            }
        }
        for cid in retire_ids {
            self.retire_disconnected_client(cid);
        }
        Ok(out)
    }

    fn quarantined_inbound_guids(&self) -> (HashSet<u32>, bool) {
        let mut set = HashSet::new();
        let mut suppress_all = false;
        let mut cur_lua_opt = None;
        let mut cur_rust_opt = None;
        for rec in self.inbound_transfers.values() {
            if matches!(
                rec.state,
                TransferState::PendingIn
                    | TransferState::PromotingUncertain
                    | TransferState::PromotionFailedCleanupPending
                    | TransferState::CleanupPending
            ) {
                for g in &rec.owned_guids {
                    set.insert(*g);
                }
                if rec.ack.new_guid > 0 {
                    set.insert(rec.ack.new_guid);
                }
                // P1-03: reconstruct bounded intervals for any incomplete
                // enumeration record so uncommitted entities/lights/sounds
                // NEVER leak into broadcasts!
                for iv in [&rec.staging_interval, &rec.promotion_interval]
                    .into_iter()
                    .flatten()
                {
                    if iv.incomplete {
                        let Some(ub) = iv.upper_bound else {
                            suppress_all = true;
                            continue;
                        };
                        if cur_lua_opt.is_none() {
                            cur_lua_opt = self.snapshot_ent_guids().ok();
                        }
                        if cur_rust_opt.is_none() {
                            cur_rust_opt = self.snapshot_native_guids().ok();
                        }
                        match (&cur_lua_opt, &cur_rust_opt) {
                            (Some(cl), Some(cr)) => {
                                for &g in cl.difference(&iv.pre_lua) {
                                    if g <= ub {
                                        set.insert(g);
                                    }
                                }
                                for &g in cr.difference(&iv.pre_rust) {
                                    if g <= ub {
                                        set.insert(g);
                                    }
                                }
                            }
                            _ => suppress_all = true,
                        }
                    }
                }
            }
        }
        (set, suppress_all)
    }

    /// Broadcasts per-recipient AOI [`HybridSimFrame`]s in round-robin order
    /// with per-iteration deadline checks, quarantining `PendingIn` /
    /// `CleanupPending` entities so uncommitted arrivals are never visible.
    pub fn broadcast_frame(&mut self) -> Result<Vec<PlayerNetState>, LuaError> {
        self.broadcast_frame_with_budget(MAX_TICK_IO_BUDGET)
    }

    /// Separates deterministic recipient rotation scheduling from bounded socket
    /// flushing (P2-03), enqueuing up to `max_recipients` frames per round.
    pub fn schedule_broadcast_round(&mut self, max_recipients: usize) -> Result<usize, LuaError> {
        let players = self.collect_player_states()?;
        let (sim_tick, sim_time_sec, fallback_season) = {
            let st = self
                .host
                .bridge()
                .state
                .lock()
                .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
            (st.tick, st.time_sec, st.season.clone())
        };
        let clock_tbl: Table = self
            .host
            .runtime()
            .lua()
            .load(
                r#"
                local w = rawget(_G, "TheWorld")
                local state = (w ~= nil and w.state) or nil
                local segs = (state ~= nil and type(state.segs) == "table") and state.segs or nil
                return {
                    phase = (state ~= nil and state.phase ~= nil) and tostring(state.phase) or "",
                    season = (state ~= nil and state.season ~= nil) and tostring(state.season) or "",
                    timeinphase = (state ~= nil and type(state.timeinphase) == "number") and state.timeinphase or 0.0,
                    day_segs = (segs ~= nil and type(segs.day) == "number") and segs.day or 8.0,
                    dusk_segs = (segs ~= nil and type(segs.dusk) == "number") and segs.dusk or 6.0,
                    night_segs = (segs ~= nil and type(segs.night) == "number") and segs.night or 2.0,
                }
                "#,
            )
            .eval()?;
        let phase_name: String = clock_tbl.get("phase")?;
        let lua_season: String = clock_tbl.get("season")?;
        let season = if lua_season.is_empty() {
            fallback_season
        } else {
            lua_season
        };
        let day_phase_01 = compute_day_phase_01(
            &phase_name,
            clock_tbl.get("timeinphase")?,
            clock_tbl.get("day_segs")?,
            clock_tbl.get("dusk_segs")?,
            clock_tbl.get("night_segs")?,
        );
        let (quarantined, suppress_all) = self.quarantined_inbound_guids();
        let shared_sounds: Vec<HybridSoundEvent> = {
            let mut store = lock_entities(&self.host.bridge().entities)?;
            store
                .sound_events
                .drain(..)
                .filter(|ev| !suppress_all && !quarantined.contains(&ev.guid))
                .map(|ev| HybridSoundEvent {
                    guid: ev.guid,
                    event_path: ev.path,
                    name: ev.name,
                    volume: ev.volume,
                    pos: ev.pos,
                    is_kill: ev.is_kill,
                })
                .collect()
        };
        let candidate_ids: Vec<u32> = self.clients.keys().copied().collect();
        let total_candidates = candidate_ids.len();
        let ids = Self::rotated_ids_from(candidate_ids, self.broadcast_rr_cursor);
        let mut scheduled = 0usize;
        let mut retire_ids = Vec::new();
        for cid in ids {
            if scheduled >= max_recipients {
                break;
            }
            let Some(p) = players.iter().find(|p| p.client_id == cid) else {
                continue;
            };
            let mut frame = {
                let mut store = lock_entities(&self.host.bridge().entities)?;
                export_hybrid_frame_from_store(
                    &mut store,
                    sim_tick,
                    sim_time_sec,
                    day_phase_01,
                    phase_name.clone(),
                    season.clone(),
                    [p.pos[0], p.pos[2]],
                    DEFAULT_MP_CULL_RADIUS,
                    p.guid,
                    MAX_SNAPSHOT_ENTITIES,
                )
            };
            if suppress_all {
                frame.entities.clear();
                frame.lights.clear();
            } else if !quarantined.is_empty() {
                frame.entities.retain(|e| !quarantined.contains(&e.guid));
                frame.lights.retain(|l| !quarantined.contains(&l.guid));
            }
            frame.sound_events = shared_sounds.clone();
            let msg = ServerWireMessage::FrameBroadcast {
                shard_id: self.shard_id.clone(),
                sim_tick,
                frame,
                players: players.clone(),
            };
            scheduled += 1;
            match encode_frame_bytes(&msg) {
                Ok(framed) => {
                    if let Some(conn) = self.clients.get_mut(&cid) {
                        if let Err(err) = conn.io.enqueue_frame(framed) {
                            eprintln!("[m45-mp] isolating slow client {cid}: {err}");
                            retire_ids.push(cid);
                        }
                    }
                }
                Err(err) => {
                    eprintln!("[m45-mp] isolating frame encode failure for client {cid}: {err}");
                    retire_ids.push(cid);
                }
            }
        }
        if total_candidates > 0 && scheduled > 0 {
            self.broadcast_rr_cursor = self.broadcast_rr_cursor.wrapping_add(scheduled);
        }
        for cid in retire_ids {
            self.retire_disconnected_client(cid);
        }
        Ok(scheduled)
    }

    /// Flushes queued client outbound frames strictly within `budget`.
    pub fn flush_client_queues(&mut self, budget: Duration) -> usize {
        let deadline = Instant::now() + budget;
        let mut flushed = 0usize;
        let mut retire_ids = Vec::new();
        for cid in self.connected_client_ids() {
            if Instant::now() >= deadline {
                break;
            }
            if let Some(conn) = self.clients.get_mut(&cid) {
                match conn.io.flush(&mut conn.stream, deadline) {
                    Ok(true) => flushed += 1,
                    Ok(false) => {}
                    Err(err) => {
                        eprintln!("[m45-mp] isolating failed broadcast client {cid}: {err}");
                        retire_ids.push(cid);
                    }
                }
            }
        }
        for cid in retire_ids {
            self.retire_disconnected_client(cid);
        }
        flushed
    }

    pub fn broadcast_frame_with_budget(
        &mut self,
        budget: Duration,
    ) -> Result<Vec<PlayerNetState>, LuaError> {
        let tick_deadline = Instant::now() + budget;
        let _ = self.flush_pending_redirects(tick_deadline);
        let players = self.collect_player_states()?;
        if Instant::now() >= tick_deadline {
            return Ok(players);
        }
        let (sim_tick, sim_time_sec, fallback_season) = {
            let st = self
                .host
                .bridge()
                .state
                .lock()
                .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
            (st.tick, st.time_sec, st.season.clone())
        };
        let clock_tbl: Table = self
            .host
            .runtime()
            .lua()
            .load(
                r#"
                local w = rawget(_G, "TheWorld")
                local state = (w ~= nil and w.state) or nil
                local segs = (state ~= nil and type(state.segs) == "table") and state.segs or nil
                return {
                    phase = (state ~= nil and state.phase ~= nil) and tostring(state.phase) or "",
                    season = (state ~= nil and state.season ~= nil) and tostring(state.season) or "",
                    timeinphase = (state ~= nil and type(state.timeinphase) == "number") and state.timeinphase or 0.0,
                    day_segs = (segs ~= nil and type(segs.day) == "number") and segs.day or 8.0,
                    dusk_segs = (segs ~= nil and type(segs.dusk) == "number") and segs.dusk or 6.0,
                    night_segs = (segs ~= nil and type(segs.night) == "number") and segs.night or 2.0,
                }
                "#,
            )
            .eval()?;
        let phase_name: String = clock_tbl.get("phase")?;
        let lua_season: String = clock_tbl.get("season")?;
        let season = if lua_season.is_empty() {
            fallback_season
        } else {
            lua_season
        };
        let day_phase_01 = compute_day_phase_01(
            &phase_name,
            clock_tbl.get("timeinphase")?,
            clock_tbl.get("day_segs")?,
            clock_tbl.get("dusk_segs")?,
            clock_tbl.get("night_segs")?,
        );

        let (quarantined, suppress_all) = self.quarantined_inbound_guids();
        let shared_sounds: Vec<HybridSoundEvent> = {
            let mut store = lock_entities(&self.host.bridge().entities)?;
            store
                .sound_events
                .drain(..)
                .filter(|ev| !suppress_all && !quarantined.contains(&ev.guid))
                .map(|ev| HybridSoundEvent {
                    guid: ev.guid,
                    event_path: ev.path,
                    name: ev.name,
                    volume: ev.volume,
                    pos: ev.pos,
                    is_kill: ev.is_kill,
                })
                .collect()
        };

        let candidate_ids: Vec<u32> = self.clients.keys().copied().collect();
        let total_candidates = candidate_ids.len();
        let ids = Self::rotated_ids_from(candidate_ids, self.broadcast_rr_cursor);
        let mut sent_count = 0usize;
        let mut retire_ids = Vec::new();
        for cid in ids {
            if Instant::now() >= tick_deadline {
                break;
            }
            let Some(p) = players.iter().find(|p| p.client_id == cid) else {
                continue;
            };
            let focus_xz = [p.pos[0], p.pos[2]];
            let focus_guid = p.guid;
            let mut frame = {
                let mut store = lock_entities(&self.host.bridge().entities)?;
                export_hybrid_frame_from_store(
                    &mut store,
                    sim_tick,
                    sim_time_sec,
                    day_phase_01,
                    phase_name.clone(),
                    season.clone(),
                    focus_xz,
                    DEFAULT_MP_CULL_RADIUS,
                    focus_guid,
                    MAX_SNAPSHOT_ENTITIES,
                )
            };
            if suppress_all {
                frame.entities.clear();
                frame.lights.clear();
            } else if !quarantined.is_empty() {
                frame.entities.retain(|e| !quarantined.contains(&e.guid));
                frame.lights.retain(|l| !quarantined.contains(&l.guid));
            }
            frame.sound_events = shared_sounds.clone();
            let msg = ServerWireMessage::FrameBroadcast {
                shard_id: self.shard_id.clone(),
                sim_tick,
                frame,
                players: players.clone(),
            };
            let framed = match encode_frame_bytes(&msg) {
                Ok(bytes) => bytes,
                Err(err) => {
                    eprintln!("[m45-mp] isolating frame encode failure for client {cid}: {err}");
                    retire_ids.push(cid);
                    continue;
                }
            };
            // P2-03: recheck broadcast deadline AFTER export/serialization and
            // BEFORE pushing into out_queue so expired budgets never accumulate
            // stale snapshots or falsely trigger slow-consumer disconnects!
            if Instant::now() >= tick_deadline {
                break;
            }
            sent_count += 1;
            if let Some(conn) = self.clients.get_mut(&cid) {
                if let Err(err) = conn.io.enqueue_frame(framed) {
                    eprintln!("[m45-mp] isolating slow client {cid}: {err}");
                    retire_ids.push(cid);
                    continue;
                }
                if let Err(err) = conn.io.flush(&mut conn.stream, tick_deadline) {
                    eprintln!("[m45-mp] isolating failed broadcast client {cid}: {err}");
                    retire_ids.push(cid);
                }
            }
        }
        if total_candidates > 0 && sent_count > 0 {
            self.broadcast_rr_cursor = self.broadcast_rr_cursor.wrapping_add(sent_count);
        }
        for cid in retire_ids {
            self.retire_disconnected_client(cid);
        }
        Ok(players)
    }

    pub fn current_tick(&self) -> Result<u64, LuaError> {
        Ok(self
            .host
            .bridge()
            .state
            .lock()
            .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?
            .tick)
    }

    pub fn live_entity_count(&self) -> Result<usize, LuaError> {
        let store = lock_entities(&self.host.bridge().entities)?;
        Ok(store.live_count())
    }

    pub fn is_entity_valid(&self, guid: u32) -> Result<bool, LuaError> {
        self.host
            .runtime()
            .lua()
            .load(
                r#"
                local guid = ...
                local e = Ents[guid]
                return e ~= nil and e:IsValid() == true
                "#,
            )
            .call(guid as i64)
            .map_err(LuaError::from)
    }

    pub fn has_player_userid(&self, userid: &str) -> Result<bool, LuaError> {
        self.host
            .runtime()
            .lua()
            .load(
                r#"
                local userid = ...
                if type(AllPlayers) == "table" then
                    for _, p in ipairs(AllPlayers) do
                        if p ~= nil and p:IsValid() and p.userid == userid then
                            return true
                        end
                    end
                end
                for _, e in pairs(Ents) do
                    if e ~= nil and e:IsValid() and e.userid == userid then
                        return true
                    end
                end
                return false
                "#,
            )
            .call(userid)
            .map_err(LuaError::from)
    }

    /// Reads live vitals, position, and canonical RECURSIVE inventory snapshot
    /// using ancestry-only cycle guards (`in_stack`) and explicit errors on
    /// cycles or nesting depth overflow.
    pub fn read_player_vitals(&self, guid: u32) -> Result<PlayerVitalSnapshot, LuaError> {
        let tbl: Table = self
            .host
            .runtime()
            .lua()
            .load(
                r#"
                local guid, max_depth = ...
                local p = Ents[guid]
                assert(p ~= nil and p:IsValid(), "player entity invalid: " .. tostring(guid))
                local x, y, z = 0, 0, 0
                if p.Transform ~= nil then
                    x, y, z = p.Transform:GetWorldPosition()
                end
                local health, hunger, sanity = 0, 0, 0
                if p.components ~= nil then
                    if p.components.health ~= nil then health = tonumber(p.components.health.currenthealth) or 0 end
                    if p.components.hunger ~= nil then hunger = tonumber(p.components.hunger.current) or 0 end
                    if p.components.sanity ~= nil then sanity = tonumber(p.components.sanity.current) or 0 end
                end
                local items = {}
                local has_axe = false
                local in_stack = {}
                local function walk_item(owner_guid, container_kind, path_prefix, slot_key, it, depth)
                    if it == nil or not it:IsValid() or it.prefab == nil then return end
                    if in_stack[it.GUID] then
                        error("cyclic carried container detected: guid=" .. tostring(it.GUID), 0)
                    end
                    local has_children = (it.components ~= nil and it.components.container ~= nil and type(it.components.container.slots) == "table" and next(it.components.container.slots) ~= nil)
                    if has_children and depth >= max_depth then
                        error("carried container nesting exceeded max depth " .. tostring(max_depth), 0)
                    end
                    in_stack[it.GUID] = true
                    local stack = 1
                    if it.components ~= nil and it.components.stackable ~= nil and type(it.components.stackable.StackSize) == "function" then
                        stack = tonumber(it.components.stackable:StackSize()) or 1
                    end
                    local pf = tostring(it.prefab)
                    if pf == "axe" then has_axe = true end
                    local irrep = (it.HasTag ~= nil and it:HasTag("irreplaceable") == true) or false
                    local full_path = {}
                    for i, seg in ipairs(path_prefix) do full_path[i] = seg end
                    table.insert(full_path, slot_key)
                    table.insert(items, {
                        owner_guid = owner_guid,
                        container_kind = container_kind,
                        slot_key = slot_key,
                        path = full_path,
                        guid = it.GUID,
                        prefab = pf,
                        stack_size = math.max(1, math.floor(stack)),
                        irreplaceable = irrep,
                    })
                    if has_children then
                        local child_prefix = {}
                        for i, seg in ipairs(full_path) do child_prefix[i] = seg end
                        table.insert(child_prefix, "container")
                        for ck, cit in pairs(it.components.container.slots) do
                            walk_item(it.GUID, "container", child_prefix, ck, cit, depth + 1)
                        end
                    end
                    in_stack[it.GUID] = nil
                end
                if p.components ~= nil and p.components.inventory ~= nil then
                    local inv = p.components.inventory
                    if type(inv.itemslots) == "table" then
                        for k, it in pairs(inv.itemslots) do
                            walk_item(p.GUID, "inv", { "inv" }, k, it, 0)
                        end
                    end
                    if type(inv.equipslots) == "table" then
                        for k, it in pairs(inv.equipslots) do
                            walk_item(p.GUID, "equip", { "equip" }, k, it, 0)
                        end
                    end
                    if inv.activeitem ~= nil then
                        walk_item(p.GUID, "active", { "active" }, 0, inv.activeitem, 0)
                    end
                    if inv.Has ~= nil and inv:Has("axe", 1) == true then
                        has_axe = true
                    end
                end
                return {
                    prefab = tostring(p.prefab or ""),
                    userid = tostring(p.userid or ""),
                    display_name = tostring(p.name or ""),
                    x = tonumber(x) or 0,
                    y = tonumber(y) or 0,
                    z = tonumber(z) or 0,
                    health = health,
                    hunger = hunger,
                    sanity = sanity,
                    has_axe = has_axe,
                    items = items,
                }
                "#,
            )
            .call((guid as i64, MAX_CONTAINER_DEPTH as i64))?;

        let items_tbl: Table = tbl.get("items")?;
        let mut items = Vec::new();
        for pair in items_tbl.sequence_values::<Table>() {
            let e = pair?;
            let path_tbl: Table = e.get("path")?;
            let mut path = Vec::new();
            for pv in path_tbl.sequence_values::<Value>() {
                path.push(TypedSlotKey::from_lua_value(&pv?)?);
            }
            let slot_key = TypedSlotKey::from_lua_value(&e.get::<Value>("slot_key")?)?;
            items.push(InventorySnapshotItem {
                parity: InventoryParityEntry {
                    path,
                    container_kind: e.get("container_kind")?,
                    prefab: e.get("prefab")?,
                    stack_size: e.get("stack_size")?,
                },
                owner_guid: e.get::<i64>("owner_guid")? as u32,
                slot_key,
                guid: e.get::<i64>("guid")? as u32,
                irreplaceable: e.get("irreplaceable")?,
            });
        }
        items.sort_by(|a, b| a.parity.cmp(&b.parity).then_with(|| a.guid.cmp(&b.guid)));
        Ok(PlayerVitalSnapshot {
            guid,
            prefab: tbl.get("prefab")?,
            userid: tbl.get("userid")?,
            display_name: tbl.get("display_name")?,
            pos: [tbl.get("x")?, tbl.get("y")?, tbl.get("z")?],
            health: tbl.get("health")?,
            hunger: tbl.get("hunger")?,
            sanity: tbl.get("sanity")?,
            has_axe: tbl.get("has_axe")?,
            items,
        })
    }

    /// Stage 1 of outbound 2PC with per-item `detached` journaling.
    pub fn prepare_outbound_migration(
        &mut self,
        transfer_id: u64,
        to_shard_id: &str,
        target_portal_id: u32,
        guid: u32,
        expected_userid: &str,
    ) -> Result<(MigratePreparePacket, PlayerVitalSnapshot, Vec<String>), LuaError> {
        if expected_userid.trim().is_empty() {
            return Err(LuaError::Runtime(
                "prepare_outbound_migration rejected empty/whitespace userid".to_string(),
            ));
        }
        if self.pending_outbound.contains_key(&transfer_id) {
            return Err(LuaError::Runtime(format!(
                "outbound transfer_id {transfer_id} already active"
            )));
        }
        let before = self.read_player_vitals(guid)?;
        if before.userid.trim().is_empty() || before.userid != expected_userid {
            return Err(LuaError::Runtime(format!(
                "identity mismatch on prepare_outbound_migration: expected '{expected_userid}', live '{}'",
                before.userid
            )));
        }
        if self
            .pending_outbound
            .values()
            .any(|j| j.userid == before.userid)
        {
            return Err(LuaError::Runtime(format!(
                "userid '{}' already has an in-flight outbound migration",
                before.userid
            )));
        }

        // P1-03: reject aliased transferable (non-irreplaceable) containers/items
        // sharing the same GUID across multiple slots before dispatch!
        Self::ensure_unique_transferable_guids(&before, "prepare_outbound_migration")?;

        let fresh_tree: BTreeSet<u32> = std::iter::once(guid)
            .chain(before.items.iter().map(|it| it.guid))
            .collect();
        let generation = match self.ownership.get_mut(&before.userid) {
            Some(rec) if rec.phase == OwnershipPhase::Active && rec.guid == guid => {
                rec.phase = OwnershipPhase::PendingOut;
                // P1-05: REPLACE (never monotonically accumulate) known_tree_guids!
                rec.known_tree_guids = fresh_tree;
                rec.generation
            }
            Some(rec) => {
                return Err(LuaError::Runtime(format!(
                    "cannot migrate '{}' in ownership phase {:?} (guid={})",
                    before.userid, rec.phase, rec.guid
                )));
            }
            None => {
                let gen = self.alloc_generation();
                self.ownership.insert(
                    before.userid.clone(),
                    OwnershipRecord {
                        guid,
                        generation: gen,
                        phase: OwnershipPhase::PendingOut,
                        reservation_token: None,
                        resume_token: None,
                        resume_allowed: false,
                        pending_in_transfer_id: None,
                        known_tree_guids: fresh_tree,
                    },
                );
                gen
            }
        };

        // P1-02: keep full occurrence paths for canonical parity, deduplicate
        // physical detach ops by (owner_guid, container_kind, slot_key), and
        // deduplicate physical drop ops by item_guid!
        let mut seen_detach_slots: HashSet<(u32, String, String)> = HashSet::new();
        let mut detached_items: Vec<DetachedIrreplaceable> = Vec::new();
        let mut seen_drop_guids: HashSet<u32> = HashSet::new();
        let mut drop_ops: Vec<ItemDropOp> = Vec::new();
        let mut irrep_prefabs: Vec<String> = Vec::new();

        for it in before.items.iter().filter(|it| it.irreplaceable) {
            let slot_dedup_key = (
                it.owner_guid,
                it.parity.container_kind.clone(),
                serde_json::to_string(&it.slot_key)
                    .map_err(|e| LuaError::Runtime(format!("slot key serialize error: {e}")))?,
            );
            if seen_detach_slots.insert(slot_dedup_key) {
                detached_items.push(DetachedIrreplaceable {
                    owner_guid: it.owner_guid,
                    container_kind: it.parity.container_kind.clone(),
                    slot_key: it.slot_key.clone(),
                    guid: it.guid,
                    detached: false,
                    restored: false,
                });
            }
            if seen_drop_guids.insert(it.guid) {
                drop_ops.push(ItemDropOp {
                    guid: it.guid,
                    removed_from_parent: false,
                    returned_to_scene: false,
                    positioned: false,
                    drop_state: DropCallbackState::NotStarted,
                    dropped: false,
                });
                irrep_prefabs.push(it.parity.prefab.clone());
            }
        }
        let detached_keys: HashSet<(u32, Vec<TypedSlotKey>)> = before
            .items
            .iter()
            .filter(|it| it.irreplaceable)
            .map(|it| (it.guid, it.parity.path.clone()))
            .collect();
        irrep_prefabs.sort();

        // P1-04 + P1-1 (R8): share the exact same detached-path exclusion
        // predicate between `expected_inventory` and `transferable_removal_guids`
        // so ordinary items inside a detached/dropped irreplaceable container
        // are NEVER included in `transferable_removal_guids`!
        let is_detached_or_descendant = |it: &InventorySnapshotItem| -> bool {
            detached_keys.contains(&(it.guid, it.parity.path.clone()))
                || detached_keys
                    .iter()
                    .any(|(_, dp)| it.parity.path.len() > dp.len() && it.parity.path.starts_with(dp))
        };
        let mut transferable_removal_guids: BTreeMap<u32, bool> = BTreeMap::new();
        transferable_removal_guids.insert(guid, false);
        for it in &before.items {
            if !is_detached_or_descendant(it) && !seen_drop_guids.contains(&it.guid) {
                transferable_removal_guids.insert(it.guid, false);
            }
        }
        // Install recoverable journal in PreparedLocal BEFORE first Lua mutation!
        self.pending_outbound.insert(
            transfer_id,
            PendingOutboundJournal {
                to_shard_id: to_shard_id.to_string(),
                userid: before.userid.clone(),
                guid,
                generation,
                payload_hash: String::new(),
                detached_items,
                drop_ops,
                transferable_removal_guids,
                removal_guids: BTreeMap::new(),
                despawn_started: false,
                remote_dispatched: false,
                state: OutboundJournalState::PreparedLocal,
                remote_proof: None,
                disconnected_during_pending_out: false,
                despawned: false,
            },
        );

        let prep_res = (|| -> Result<TypedLuaValue, LuaError> {
            let detach_count = self
                .pending_outbound
                .get(&transfer_id)
                .map(|j| j.detached_items.len())
                .unwrap_or(0);
            for idx in 0..detach_count {
                if self.inject_detach_fail_on_index == Some(idx) {
                    return Err(LuaError::Runtime(format!(
                        "injected detach failure on item index {idx}"
                    )));
                }
                let d = self.pending_outbound[&transfer_id].detached_items[idx].clone();
                let lua = self.host.runtime().lua();
                let slot_val = d.slot_key.to_lua_value(lua)?;
                lua.load(
                    r#"
                    local owner_guid, kind, slot_key, item_guid = ...
                    local owner = Ents[owner_guid]
                    assert(owner ~= nil and owner:IsValid(), "owner invalid on detach")
                    if kind == "inv" then
                        local cur = owner.components.inventory.itemslots[slot_key]
                        assert(cur ~= nil and cur.GUID == item_guid, "inv slot changed before detach")
                        owner.components.inventory.itemslots[slot_key] = nil
                    elseif kind == "equip" then
                        local cur = owner.components.inventory.equipslots[slot_key]
                        assert(cur ~= nil and cur.GUID == item_guid, "equip slot changed before detach")
                        owner.components.inventory.equipslots[slot_key] = nil
                    elseif kind == "active" then
                        local cur = owner.components.inventory.activeitem
                        assert(cur ~= nil and cur.GUID == item_guid, "activeitem changed before detach")
                        owner.components.inventory.activeitem = nil
                    elseif kind == "container" then
                        local cur = owner.components.container.slots[slot_key]
                        assert(cur ~= nil and cur.GUID == item_guid, "container slot changed before detach")
                        owner.components.container.slots[slot_key] = nil
                    else
                        error("unknown container kind: " .. tostring(kind))
                    end
                    "#,
                )
                .call::<()>((
                    d.owner_guid as i64,
                    d.container_kind.as_str(),
                    slot_val,
                    d.guid as i64,
                ))?;
                if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                    j.detached_items[idx].detached = true;
                }
            }

            if self.inject_outbound_after_detach_error {
                return Err(LuaError::Runtime(
                    "injected outbound failure after detach".to_string(),
                ));
            }
            let lua = self.host.runtime().lua();
            let record_val: Value = lua
                .load(
                    r#"
                    local guid, userid = ...
                    local p = Ents[guid]
                    assert(p ~= nil and p:IsValid() and p.userid == userid, "invalid player before GetSaveRecord")
                    assert(type(p.GetSaveRecord) == "function", "player missing GetSaveRecord")
                    return p:GetSaveRecord()
                    "#,
                )
                .call((guid as i64, before.userid.as_str()))?;
            let mut nodes = 0usize;
            let mut active = HashSet::new();
            encode_lua_value(record_val, 0, &mut nodes, &mut active)
        })();

        let save_record = match prep_res {
            Ok(sr) => sr,
            Err(err) => {
                if let Err(re) = self.rollback_outbound_migration(transfer_id) {
                    return Err(LuaError::Runtime(format!("{err}; local rollback failed: {re}")));
                }
                return Err(err);
            }
        };

        // P2-01 + P1-1 (R8): subtract ONLY exact detached `(guid, path)` occurrences (and their descendants).
        let mut expected_inventory: Vec<InventoryParityEntry> = before
            .items
            .iter()
            .filter(|it| !is_detached_or_descendant(it))
            .map(|it| it.parity.clone())
            .collect();
        expected_inventory.sort();

        let payload_hash = compute_prepare_payload_hash(
            &self.shard_id,
            to_shard_id,
            target_portal_id,
            transfer_id,
            generation,
            &before.userid,
            &before.display_name,
            &before.prefab,
            &expected_inventory,
            &save_record,
            before.health,
            before.hunger,
            before.sanity,
        )
        .map_err(|e| {
            if let Err(re) = self.rollback_outbound_migration(transfer_id) {
                LuaError::Runtime(format!("{e}; local rollback failed: {re}"))
            } else {
                e
            }
        })?;

        if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
            j.payload_hash = payload_hash.clone();
            j.state = OutboundJournalState::PreparedLocal;
        }

        let pkt = MigratePreparePacket {
            transfer_id,
            ownership_generation: generation,
            from_shard_id: self.shard_id.clone(),
            to_shard_id: to_shard_id.to_string(),
            target_portal_id,
            userid: before.userid.clone(),
            display_name: before.display_name.clone(),
            prefab: before.prefab.clone(),
            payload_hash,
            expected_health: before.health,
            expected_hunger: before.hunger,
            expected_sanity: before.sanity,
            expected_inventory,
            save_record,
        };
        Ok((pkt, before, irrep_prefabs))
    }

    /// Strict bidirectional outbound rollback:
    /// - Allowed freely from `PreparedLocal` (never dispatched remotely).
    /// - Once `Prepare` or `Commit` has been dispatched, FORBIDDEN unless a
    ///   verified `RemoteDecisionProof::Aborted` matching this exact shard,
    ///   transfer_id, userid, payload_hash, and generation is recorded!
    pub fn rollback_outbound_migration(&mut self, transfer_id: u64) -> Result<(), LuaError> {
        let (guid, userid, generation, detached_snapshot, was_disconnected) = {
            let Some(j) = self.pending_outbound.get_mut(&transfer_id) else {
                return Err(LuaError::Runtime(format!(
                    "rollback_outbound_migration: unknown transfer_id {transfer_id}"
                )));
            };
            let has_aborted_proof = matches!(
                j.remote_proof,
                Some(RemoteDecisionProof::Aborted {
                    ref responder_shard_id,
                    transfer_id: proof_tid,
                    ref userid,
                    ref payload_hash,
                    generation: proof_gen,
                }) if responder_shard_id == &j.to_shard_id
                    && proof_tid == transfer_id
                    && userid == &j.userid
                    && payload_hash == &j.payload_hash
                    && proof_gen == j.generation
            );
            let allowed = if !j.remote_dispatched {
                matches!(
                    j.state,
                    OutboundJournalState::PreparedLocal | OutboundJournalState::RollingBack
                )
            } else {
                matches!(
                    j.state,
                    OutboundJournalState::AbortedRemote | OutboundJournalState::RollingBack
                ) && has_aborted_proof
            };
            if !allowed {
                return Err(LuaError::Runtime(format!(
                    "rollback forbidden in outbound state {:?} (has_aborted_proof={has_aborted_proof}); reconcile via MigrateStatus/Abort first",
                    j.state
                )));
            }
            if j.drop_ops
                .iter()
                .any(|d| d.drop_state != DropCallbackState::NotStarted || d.dropped)
            {
                return Err(LuaError::Runtime(format!(
                    "cannot rollback transfer {transfer_id}: one or more OnDropped callbacks already started/completed"
                )));
            }
            j.state = OutboundJournalState::RollingBack;
            (
                j.guid,
                j.userid.clone(),
                j.generation,
                j.detached_items.clone(),
                j.disconnected_during_pending_out,
            )
        };

        let lua = self.host.runtime().lua();
        for (idx, d) in detached_snapshot.iter().enumerate() {
            if !d.detached || d.restored {
                continue;
            }
            let slot_val = d.slot_key.to_lua_value(lua)?;
            // Idempotent self-slot restoration; still rejects unrelated occupant!
            lua.load(
                r#"
                local owner_guid, kind, slot_key, item_guid = ...
                local owner = Ents[owner_guid]
                local it = Ents[item_guid]
                assert(owner ~= nil and owner:IsValid(), "owner invalid during rollback")
                assert(it ~= nil and it:IsValid(), "detached item invalid during rollback")
                if kind == "inv" then
                    local cur = owner.components.inventory.itemslots[slot_key]
                    assert(cur == nil or cur.GUID == item_guid, "rollback refused: inv slot occupied by unrelated entity")
                    owner.components.inventory.itemslots[slot_key] = it
                elseif kind == "equip" then
                    local cur = owner.components.inventory.equipslots[slot_key]
                    assert(cur == nil or cur.GUID == item_guid, "rollback refused: equip slot occupied by unrelated entity")
                    owner.components.inventory.equipslots[slot_key] = it
                elseif kind == "active" then
                    local cur = owner.components.inventory.activeitem
                    assert(cur == nil or cur.GUID == item_guid, "rollback refused: activeitem occupied by unrelated entity")
                    owner.components.inventory.activeitem = it
                elseif kind == "container" then
                    local cur = owner.components.container.slots[slot_key]
                    assert(cur == nil or cur.GUID == item_guid, "rollback refused: container slot occupied by unrelated entity")
                    owner.components.container.slots[slot_key] = it
                else
                    error("unknown container kind: " .. tostring(kind))
                end
                "#,
            )
            .call::<()>((
                d.owner_guid as i64,
                d.container_kind.as_str(),
                slot_val,
                d.guid as i64,
            ))?;
            if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                j.detached_items[idx].restored = true;
            }
        }

        // P1-08: preserve the Welcome-issued resume_token and enable single-use
        // ResumeSession ONLY when client dropped during PendingOut!
        if let Some(rec) = self.ownership.get_mut(&userid) {
            if rec.generation == generation && rec.guid == guid {
                rec.phase = OwnershipPhase::Active;
                if was_disconnected && rec.resume_token.is_some() {
                    rec.resume_allowed = true;
                }
            }
        }
        self.pending_outbound.remove(&transfer_id);
        Ok(())
    }

    /// Idempotent outbound commit:
    /// - Strictly requires legal predecessor state AND verified
    ///   `RemoteDecisionProof::Committed`.
    /// - Persists `DropCallbackState::InvokedUncertain` BEFORE entering Lua
    ///   `OnDropped` and NEVER replays an `InvokedUncertain` callback on retry.
    /// - Journals complete `removal_guids` set BEFORE clearing inventory slots.
    /// - Atomically moves originating TCP connection out of `clients` into
    ///   `PendingRedirectRecord` as part of committing outbound migration!
    pub fn commit_outbound_migration(
        &mut self,
        transfer_id: u64,
        ack_userid: &str,
        ack_payload_hash: &str,
        ack_generation: u64,
    ) -> Result<(), LuaError> {
        let (
            to_shard_id,
            guid,
            userid,
            generation,
            drop_snapshot,
            already_despawned,
            despawn_started,
            proof_new_guid,
            proof_res_token,
        ) = {
            let Some(j) = self.pending_outbound.get_mut(&transfer_id) else {
                return Err(LuaError::Runtime(format!(
                    "commit_outbound_migration: no pending journal for transfer {transfer_id}"
                )));
            };
            if j.userid != ack_userid
                || j.payload_hash != ack_payload_hash
                || j.generation != ack_generation
            {
                return Err(LuaError::Runtime(
                    "commit_outbound_migration identity/hash/generation mismatch".to_string(),
                ));
            }
            let legal_state = matches!(
                j.state,
                OutboundJournalState::PreparedRemote
                    | OutboundJournalState::CommitDispatched
                    | OutboundJournalState::CommitUncertain
                    | OutboundJournalState::Committing
            );
            if !legal_state {
                return Err(LuaError::Runtime(format!(
                    "commit forbidden in outbound state {:?}",
                    j.state
                )));
            }
            let Some(RemoteDecisionProof::Committed {
                ref responder_shard_id,
                transfer_id: proof_tid,
                userid: ref proof_uid,
                payload_hash: ref proof_hash,
                generation: proof_gen,
                new_guid,
                reservation_token,
            }) = j.remote_proof
            else {
                return Err(LuaError::Runtime(format!(
                    "commit forbidden for transfer {transfer_id}: missing verified RemoteDecisionProof::Committed"
                )));
            };
            if responder_shard_id != &j.to_shard_id
                || proof_tid != transfer_id
                || proof_uid != &j.userid
                || proof_hash != &j.payload_hash
                || proof_gen != j.generation
            {
                return Err(LuaError::Runtime(
                    "commit forbidden: RemoteDecisionProof::Committed identity mismatch".to_string(),
                ));
            }
            j.state = OutboundJournalState::Committing;
            (
                j.to_shard_id.clone(),
                j.guid,
                j.userid.clone(),
                j.generation,
                j.drop_ops.clone(),
                j.despawned,
                j.despawn_started,
                new_guid,
                reservation_token,
            )
        };

        let lua = self.host.runtime().lua();
        for (idx, d) in drop_snapshot.iter().enumerate() {
            if d.dropped {
                continue;
            }
            // Sub-step 1: RemoveFromOwner / detach parent.
            if !d.removed_from_parent {
                lua.load(
                    r#"
                    local item_guid = ...
                    local it = Ents[item_guid]
                    assert(it ~= nil and it:IsValid(), "detached irreplaceable missing during RemoveFromOwner")
                    if it.entity ~= nil and it.entity.SetParent ~= nil then it.entity:SetParent(nil) end
                    if it.components ~= nil and it.components.inventoryitem ~= nil and it.components.inventoryitem.RemoveFromOwner ~= nil then
                        it.components.inventoryitem:RemoveFromOwner(true)
                    end
                    "#,
                )
                .call::<()>(d.guid as i64)?;
                if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                    j.drop_ops[idx].removed_from_parent = true;
                }
            }
            // Sub-step 2: ReturnToScene.
            if !d.returned_to_scene {
                lua.load(
                    r#"
                    local item_guid = ...
                    local it = Ents[item_guid]
                    assert(it ~= nil and it:IsValid(), "item missing during ReturnToScene")
                    if it.ReturnToScene ~= nil then it:ReturnToScene() end
                    "#,
                )
                .call::<()>(d.guid as i64)?;
                if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                    j.drop_ops[idx].returned_to_scene = true;
                }
            }
            // Sub-step 3: Position on source world ground.
            if !d.positioned {
                lua.load(
                    r#"
                    local pguid, item_guid = ...
                    local p = Ents[pguid]
                    local x, z = 0, 0
                    if p ~= nil and p:IsValid() and p.Transform ~= nil then x, _, z = p.Transform:GetWorldPosition() end
                    local it = Ents[item_guid]
                    assert(it ~= nil and it:IsValid(), "item missing during position")
                    if it.Transform ~= nil then it.Transform:SetPosition(x, 0, z) end
                    "#,
                )
                .call::<()>((guid as i64, d.guid as i64))?;
                if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                    j.drop_ops[idx].positioned = true;
                }
            }
            // Sub-step 4 (P1-01): persist InvokedUncertain BEFORE entering Lua!
            // NEVER replay an InvokedUncertain callback on retry!
            if d.drop_state == DropCallbackState::NotStarted {
                if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                    j.drop_ops[idx].drop_state = DropCallbackState::InvokedUncertain;
                }
                let call_res = lua
                    .load(
                        r#"
                        local item_guid = ...
                        local it = Ents[item_guid]
                        assert(it ~= nil and it:IsValid(), "item missing during OnDropped")
                        if it.components ~= nil and it.components.inventoryitem ~= nil and it.components.inventoryitem.OnDropped ~= nil then
                            it.components.inventoryitem:OnDropped(true)
                        end
                        "#,
                    )
                    .call::<()>(d.guid as i64);
                call_res?;
                if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                    j.drop_ops[idx].drop_state = DropCallbackState::Completed;
                    j.drop_ops[idx].dropped = true;
                }
                if self.inject_commit_fail_after_first_drop && idx == 0 {
                    self.inject_commit_fail_after_first_drop = false;
                    return Err(LuaError::Runtime(
                        "injected commit failure after first item drop".to_string(),
                    ));
                }
            } else if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                // Already InvokedUncertain or Completed — do NOT re-invoke Lua!
                j.drop_ops[idx].dropped = true;
            }
        }

        // Capture Welcome-issued resume_token BEFORE despawn clears ownership tokens
        // so clients that disconnected during PendingOut or hit a redirect write
        // failure can still recover their RedirectToShard via ResumeSession (P1-08).
        let orig_resume_token = self.ownership.get(&userid).and_then(|r| r.resume_token);
        // P0-01: dropped irreplaceable GUIDs MUST NEVER be included in migration despawn!
        let dropped_irrep_guids: HashSet<u32> = drop_snapshot.iter().map(|d| d.guid).collect();

        if !already_despawned {
            // P1-03 + P1-04 + P1-2 + P1-3 (R8): snapshot complete remaining
            // removal_guids into persistent journal BEFORE clearing slots; if
            // root is already absent (on initial commit OR retry) and
            // transferable_removal_guids is available, recover from it and allow
            // idempotent absent-root completion in ONE invocation. Always apply
            // dropped-irreplaceable AND other-live-players ownership filters
            // immediately before removal!
            let root_live = self.is_entity_valid(guid)?;
            let has_transferable_recovery = !self.pending_outbound[&transfer_id]
                .transferable_removal_guids
                .is_empty();
            let allow_absent_idempotent =
                despawn_started || (!root_live && has_transferable_recovery);
            let mut removal_guids = if !despawn_started {
                let mut snap = if root_live {
                    self.collect_player_tree_guids(guid)?
                } else {
                    self.pending_outbound[&transfer_id]
                        .transferable_removal_guids
                        .clone()
                };
                let other_owned = self.collect_other_live_players_item_guids(&userid)?;
                snap.retain(|g, _| {
                    !dropped_irrep_guids.contains(g) && (*g == guid || !other_owned.contains(g))
                });
                if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                    j.removal_guids = snap.clone();
                    j.despawn_started = true;
                }
                snap
            } else {
                let mut m = self.pending_outbound[&transfer_id].removal_guids.clone();
                if !root_live {
                    for (&g, _) in &self.pending_outbound[&transfer_id].transferable_removal_guids {
                        if !dropped_irrep_guids.contains(&g) {
                            m.entry(g).or_insert(false);
                        }
                    }
                }
                let other_owned = self.collect_other_live_players_item_guids(&userid)?;
                m.retain(|g, _| {
                    !dropped_irrep_guids.contains(g) && (*g == guid || !other_owned.contains(g))
                });
                m
            };
            let despawn_res = self.despawn_player_scoped(
                guid,
                &userid,
                generation,
                &[OwnershipPhase::PendingOut],
                allow_absent_idempotent,
                true,
                Some((to_shard_id.clone(), transfer_id)),
                Some(&mut removal_guids),
            );
            if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                j.removal_guids = removal_guids;
            }
            despawn_res?;
            if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                j.despawned = true;
            }
        }

        // P1-08 + P2-02: persist recoverable RedirectClaim bound to src_guid + (transfer_id, generation)!
        if let Some(rtok) = orig_resume_token {
            self.redirect_claims.insert(
                userid.clone(),
                RedirectClaim {
                    resume_token: rtok,
                    src_guid: guid,
                    to_shard_id: to_shard_id.clone(),
                    target_addr: None,
                    transfer_id,
                    new_guid: proof_new_guid,
                    generation,
                    reservation_token: proof_res_token,
                    consumed: false,
                },
            );
        }

        // P0-02: atomically hand off originating client socket out of `clients`
        // into `PendingRedirectRecord` as part of committing outbound migration!
        let originating_cid = self
            .clients
            .iter()
            .find(|(_, c)| c.userid == userid && c.generation == generation && c.player_guid == guid)
            .map(|(cid, _)| *cid);
        if let Some(cid) = originating_cid {
            if let Some(conn) = self.clients.remove(&cid) {
                self.pending_redirects.insert(
                    cid,
                    PendingRedirectRecord {
                        client_id: cid,
                        userid: conn.userid,
                        transfer_id,
                        to_shard_id,
                        target_addr: None,
                        new_guid: proof_new_guid,
                        generation,
                        reservation_token: proof_res_token,
                        redirect_enqueued: false,
                        flushed: false,
                        stream: Some(conn.stream),
                        io: Some(conn.io),
                    },
                );
            }
        }

        self.pending_outbound.remove(&transfer_id);
        Ok(())
    }

    /// Reconciles an uncertain outbound journal (`PrepareUncertain` or
    /// `CommitUncertain`) directly against `dst` via `MigrateStatus` / `Abort`,
    /// strictly verifying `responder_shard_id` + full transaction identity.
    pub fn reconcile_outbound_migration(
        &mut self,
        dst: &mut HybridShardNode,
        transfer_id: u64,
    ) -> Result<ReconcileOutcome, LuaError> {
        let (to_shard_id, userid, payload_hash, generation) = {
            let Some(j) = self.pending_outbound.get(&transfer_id) else {
                return Err(LuaError::Runtime(format!(
                    "reconcile_outbound_migration: no journal for {transfer_id}"
                )));
            };
            (
                j.to_shard_id.clone(),
                j.userid.clone(),
                j.payload_hash.clone(),
                j.generation,
            )
        };
        let Ok(dst_addr) = dst.shard_link_addr() else {
            return Ok(ReconcileOutcome::StillUncertain(
                "dst shard_link_addr unavailable".to_string(),
            ));
        };
        let status_msg = ShardLinkMessage::Status {
            from_shard_id: self.shard_id.clone(),
            to_shard_id: to_shard_id.clone(),
            transfer_id,
            userid: userid.clone(),
            payload_hash: payload_hash.clone(),
            ownership_generation: generation,
        };
        let (_sres, cres) = send_shard_rpc_blocking(dst_addr, dst, status_msg);
        let ack = match cres {
            Ok(a) => a,
            Err(e) => return Ok(ReconcileOutcome::StillUncertain(e)),
        };
        Self::verify_ack_identity(
            &ack,
            &to_shard_id,
            transfer_id,
            &userid,
            &payload_hash,
            generation,
        )?;
        match ack.state {
            TransferState::Committed => {
                let token = ack.reservation_token.ok_or_else(|| {
                    LuaError::Runtime("reconciled Committed missing reservation_token".to_string())
                })?;
                self.record_outbound_committed_proof_from_ack(transfer_id, &ack)?;
                self.commit_outbound_migration(transfer_id, &userid, &payload_hash, generation)?;
                Ok(ReconcileOutcome::Committed {
                    new_guid: ack.new_guid,
                    reservation_token: token,
                })
            }
            TransferState::PromotingUncertain => Ok(ReconcileOutcome::StillUncertain(
                "destination promotion in progress (PromotingUncertain)".to_string(),
            )),
            TransferState::PendingIn
            | TransferState::NotFound
            | TransferState::CleanupPending
            | TransferState::PromotionFailedCleanupPending => {
                // P0-04: On NotFound (as well as PendingIn / CleanupPending), send an
                // explicit identity-bound Abort to install/confirm destination tombstone
                // and ONLY enter AbortedRemote upon confirmed TerminalAborted!
                let abort_msg = ShardLinkMessage::Abort {
                    from_shard_id: self.shard_id.clone(),
                    to_shard_id: to_shard_id.clone(),
                    transfer_id,
                    userid: userid.clone(),
                    payload_hash: payload_hash.clone(),
                    ownership_generation: generation,
                };
                let (_as, ac) = send_shard_rpc_blocking(dst_addr, dst, abort_msg);
                match ac {
                    Ok(a) => {
                        Self::verify_ack_identity(
                            &a,
                            &to_shard_id,
                            transfer_id,
                            &userid,
                            &payload_hash,
                            generation,
                        )?;
                        if a.state == TransferState::TerminalAborted {
                            self.record_outbound_aborted_proof_from_ack(transfer_id, &a)?;
                            self.rollback_outbound_migration(transfer_id)?;
                            Ok(ReconcileOutcome::RolledBack)
                        } else {
                            Ok(ReconcileOutcome::StillUncertain(format!(
                                "abort returned non-terminal state {:?}: {:?}",
                                a.state, a.error
                            )))
                        }
                    }
                    Err(e) => Ok(ReconcileOutcome::StillUncertain(format!(
                        "abort transport error: {e}"
                    ))),
                }
            }
            TransferState::TerminalAborted | TransferState::TerminalRejected => {
                self.record_outbound_aborted_proof_from_ack(transfer_id, &ack)?;
                self.rollback_outbound_migration(transfer_id)?;
                Ok(ReconcileOutcome::RolledBack)
            }
            TransferState::RetiredOwner => Err(LuaError::Runtime(
                "reconcile hit RetiredOwner — manual cluster intervention required".to_string(),
            )),
            TransferState::OwnerUnavailable => Err(LuaError::Runtime(
                "reconcile hit OwnerUnavailable — live committed entity vanished".to_string(),
            )),
            TransferState::ProtocolError => Err(LuaError::Runtime(format!(
                "reconcile hit ProtocolError: {:?}",
                ack.error
            ))),
        }
    }

    /// Collects the complete set of entity GUIDs rooted at `player_guid`
    /// (player + carried inventory/equip/active/container items + `player_classified`)
    /// using an ancestry cycle guard so journaled removal never misses a GUID.
    fn collect_player_tree_guids(&self, guid: u32) -> Result<BTreeMap<u32, bool>, LuaError> {
        let guids_tbl: Table = self
            .host
            .runtime()
            .lua()
            .load(
                r#"
                local root_guid = ...
                local out = {}
                local seen = {}
                local function add(g)
                    if type(g) == "number" and g > 0 and not seen[g] then
                        seen[g] = true
                        table.insert(out, g)
                    end
                end
                local in_stack = {}
                local function walk(it)
                    if it == nil or type(it.GUID) ~= "number" or in_stack[it.GUID] then return end
                    in_stack[it.GUID] = true
                    add(it.GUID)
                    if it.components ~= nil and it.components.container ~= nil and type(it.components.container.slots) == "table" then
                        for _, cit in pairs(it.components.container.slots) do
                            walk(cit)
                        end
                    end
                    in_stack[it.GUID] = nil
                end
                add(root_guid)
                local p = Ents[root_guid]
                if p ~= nil then
                    if p.player_classified ~= nil and type(p.player_classified.GUID) == "number" then
                        add(p.player_classified.GUID)
                    end
                    if p.components ~= nil and p.components.inventory ~= nil then
                        local inv = p.components.inventory
                        if type(inv.itemslots) == "table" then
                            for _, it in pairs(inv.itemslots) do walk(it) end
                        end
                        if type(inv.equipslots) == "table" then
                            for _, it in pairs(inv.equipslots) do walk(it) end
                        end
                        if inv.activeitem ~= nil then walk(inv.activeitem) end
                    end
                end
                return out
                "#,
            )
            .call(guid as i64)?;
        let mut map = BTreeMap::new();
        for g in guids_tbl.sequence_values::<i64>() {
            map.insert(g? as u32, false);
        }
        Ok(map)
    }

    fn ensure_unique_transferable_guids(
        snap: &PlayerVitalSnapshot,
        stage: &str,
    ) -> Result<(), LuaError> {
        let mut seen_ordinary_guids: HashSet<u32> = HashSet::new();
        for it in snap.items.iter().filter(|it| !it.irreplaceable) {
            if !seen_ordinary_guids.insert(it.guid) {
                return Err(LuaError::Runtime(format!(
                    "{stage} rejected aliased transferable item/container guid={} (prefab='{}')",
                    it.guid, it.parity.prefab
                )));
            }
        }
        Ok(())
    }

    fn collect_other_live_players_item_guids(
        &self,
        exclude_userid: &str,
    ) -> Result<HashSet<u32>, LuaError> {
        let guids_tbl: Table = self
            .host
            .runtime()
            .lua()
            .load(
                r#"
                local exclude_uid = ...
                local out = {}
                local seen = {}
                local function add(g)
                    if type(g) == "number" and g > 0 and not seen[g] then
                        seen[g] = true
                        table.insert(out, g)
                    end
                end
                local in_stack = {}
                local function walk(it)
                    if it == nil or type(it.GUID) ~= "number" or in_stack[it.GUID] then return end
                    in_stack[it.GUID] = true
                    add(it.GUID)
                    if it.components ~= nil and it.components.container ~= nil and type(it.components.container.slots) == "table" then
                        for _, cit in pairs(it.components.container.slots) do
                            walk(cit)
                        end
                    end
                    in_stack[it.GUID] = nil
                end
                if type(rawget(_G, "Ents")) == "table" then
                    for _, e in pairs(Ents) do
                        if e ~= nil and type(e.userid) == "string" and e.userid ~= "" and e.userid ~= exclude_uid then
                            if type(e.IsValid) ~= "function" or e:IsValid() then
                                add(e.GUID)
                                if e.components ~= nil and e.components.inventory ~= nil then
                                    local inv = e.components.inventory
                                    if type(inv.itemslots) == "table" then
                                        for _, it in pairs(inv.itemslots) do walk(it) end
                                    end
                                    if type(inv.equipslots) == "table" then
                                        for _, it in pairs(inv.equipslots) do walk(it) end
                                    end
                                    if inv.activeitem ~= nil then walk(inv.activeitem) end
                                end
                            end
                        end
                    end
                end
                return out
                "#,
            )
            .call(exclude_userid)?;
        let mut set = HashSet::new();
        for g in guids_tbl.sequence_values::<i64>() {
            set.insert(g? as u32);
        }
        Ok(set)
    }

    fn current_max_live_native_guid(&self) -> Option<u32> {
        let store = lock_entities(&self.host.bridge().entities).ok()?;
        Some(store.iter_live().map(|r| r.guid).max().unwrap_or(0))
    }

    /// Strict `(guid, userid, generation, expected_phases)`-verified despawn
    /// using journaled `removal_guids` tracked independently of cleared slots.
    #[allow(clippy::too_many_arguments)]
    pub fn despawn_player_scoped(
        &mut self,
        guid: u32,
        userid: &str,
        generation: u64,
        expected_phases: &[OwnershipPhase],
        allow_absent_idempotent: bool,
        mark_migrated_away: bool,
        migrated_target: Option<(String, u64)>,
        pre_removal_guids: Option<&mut BTreeMap<u32, bool>>,
    ) -> Result<(), LuaError> {
        if userid.trim().is_empty() {
            return Err(LuaError::Runtime(
                "despawn_player_scoped refused empty/whitespace userid".to_string(),
            ));
        }
        let owner_phase_ok = self.ownership.get(userid).is_some_and(|r| {
            r.guid == guid
                && r.generation == generation
                && expected_phases.iter().any(|p| p == &r.phase)
        });
        if !owner_phase_ok {
            return Err(LuaError::Runtime(format!(
                "despawn_player_scoped refused: tuple ({guid}, '{userid}', {generation}) not in allowed phases {expected_phases:?}"
            )));
        }

        let player_live = self.is_entity_valid(guid)?;
        if !player_live && !allow_absent_idempotent {
            return Err(LuaError::Runtime(format!(
                "despawn_player_scoped refused: player entity {guid} unexpectedly absent"
            )));
        }

        let mut local_map;
        let removal_map = match pre_removal_guids {
            Some(m) => m,
            None => {
                // P0-01 & P1-05: when live player root exists, use ONLY the live
                // remaining tree (so dropped irreplaceables are never deleted!).
                // Fall back to known_tree_guids ONLY when the player root is
                // missing.
                if player_live {
                    local_map = self.collect_player_tree_guids(guid)?;
                } else {
                    local_map = BTreeMap::new();
                    if let Some(own) = self.ownership.get(userid) {
                        for &g in &own.known_tree_guids {
                            local_map.insert(g, false);
                        }
                    }
                }
                &mut local_map
            }
        };
        // P1-01 + P1-2 (R8): ALWAYS filter candidate removal GUIDs against other
        // live players' currently owned items immediately before removal (both
        // retirement AND migration commit/retry, alive or absent root!).
        let other_owned = self.collect_other_live_players_item_guids(userid)?;
        removal_map.retain(|g, _| *g == guid || !other_owned.contains(g));
        removal_map.entry(guid).or_insert(false);

        if self.inject_disconnect_remove_error && !mark_migrated_away {
            return Err(LuaError::Runtime(
                "injected disconnect removal failure".to_string(),
            ));
        }

        let guids_to_remove: Vec<u32> = removal_map
            .iter()
            .filter_map(|(&g, &retired)| if !retired { Some(g) } else { None })
            .collect();
        let mut remove_errors: Vec<String> = Vec::new();
        if !guids_to_remove.is_empty() {
            let lua = self.host.runtime().lua();
            let g_tbl = lua.create_table()?;
            for (i, g) in guids_to_remove.iter().enumerate() {
                g_tbl.raw_set(i + 1, *g as i64)?;
            }
            let errs_tbl: Table = lua
                .load(
                    r#"
                    local root_guid, userid, target_guids = ...
                    local errs = {}
                    local p = Ents[root_guid]
                    assert(p == nil or p.userid == userid, "despawn refused: live entity userid mismatch")
                    if type(AllPlayers) == "table" then
                        for i = #AllPlayers, 1, -1 do
                            local ap = AllPlayers[i]
                            if ap ~= nil and ap.GUID == root_guid and ap.userid == userid then
                                table.remove(AllPlayers, i)
                            end
                        end
                    end
                    -- Clear inventory/container slot pointers first; removal still uses target_guids!
                    for _, g in ipairs(target_guids) do
                        local e = Ents[g]
                        if e ~= nil and e.components ~= nil then
                            if e.components.inventory ~= nil then
                                e.components.inventory.itemslots = {}
                                e.components.inventory.equipslots = {}
                                e.components.inventory.activeitem = nil
                            end
                            if e.components.container ~= nil and type(e.components.container.slots) == "table" then
                                e.components.container.slots = {}
                            end
                        end
                    end
                    -- Remove non-root entities first, then root player last.
                    for i = #target_guids, 1, -1 do
                        local g = target_guids[i]
                        local e = Ents[g]
                        if e ~= nil then
                            if type(e.IsValid) == "function" and e:IsValid() and type(e.Remove) == "function" then
                                local ok, err = pcall(e.Remove, e)
                                if not ok then
                                    table.insert(errs, "guid=" .. tostring(g) .. ":" .. tostring(err))
                                end
                            end
                            if e == Ents[g] and not (type(e.IsValid) == "function" and e:IsValid()) then
                                Ents[g] = nil
                            end
                        end
                    end
                    return errs
                    "#,
                )
                .call((guid as i64, userid, g_tbl))?;
            for e in errs_tbl.sequence_values::<String>() {
                remove_errors.push(e?);
            }
        }

        // Verify BOTH Lua Ents[g] == nil AND native !store.is_valid(g) for every GUID!
        // When allow_absent_idempotent is set and a Lua entity is already gone
        // without a Remove() error, retire its orphaned native EntityStore handle.
        let cur_lua = self.snapshot_ent_guids()?;
        if allow_absent_idempotent && remove_errors.is_empty() {
            let mut store = lock_entities(&self.host.bridge().entities)?;
            for g in &guids_to_remove {
                if !cur_lua.contains(g) && store.is_valid(*g) {
                    store.retire(*g);
                }
            }
        }
        let cur_rust = self.snapshot_native_guids()?;
        let mut unretired = Vec::new();
        for g in guids_to_remove {
            let lua_gone = !cur_lua.contains(&g);
            let rust_gone = !cur_rust.contains(&g);
            if lua_gone && rust_gone {
                removal_map.insert(g, true);
            } else {
                unretired.push(g);
            }
        }
        if !remove_errors.is_empty() || !unretired.is_empty() {
            return Err(LuaError::Runtime(format!(
                "despawn_player_scoped incomplete: unretired={unretired:?} errors={}",
                remove_errors.join("; ")
            )));
        }

        // P2-01: purge buffered sound events for retired GUIDs!
        let retired_set: BTreeSet<u32> = removal_map.keys().copied().collect();
        self.purge_sound_events_for_guids(&retired_set)?;

        if let Some(rec) = self.ownership.get_mut(userid) {
            rec.reservation_token = None;
            rec.resume_token = None;
            rec.resume_allowed = false;
            rec.pending_in_transfer_id = None;
            rec.known_tree_guids.clear();
            rec.phase = if mark_migrated_away {
                let (target_shard_id, transfer_id) =
                    migrated_target.unwrap_or_else(|| ("unknown".to_string(), 0));
                OwnershipPhase::MigratedAway {
                    target_shard_id,
                    transfer_id,
                    generation,
                }
            } else {
                OwnershipPhase::Retired
            };
        }
        let mut st = self
            .host
            .bridge()
            .state
            .lock()
            .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
        st.connected_clients.retain(|c| c.userid != userid);
        st.client_in_world = !st.connected_clients.is_empty();
        Ok(())
    }

    fn make_ack(
        responder_shard_id: &str,
        transfer_id: u64,
        userid: &str,
        payload_hash: &str,
        ownership_generation: u64,
        state: TransferState,
        error: Option<String>,
    ) -> MigrateAck {
        MigrateAck {
            responder_shard_id: responder_shard_id.to_string(),
            transfer_id,
            userid: userid.to_string(),
            payload_hash: payload_hash.to_string(),
            ownership_generation,
            state,
            owner_live: false,
            new_guid: 0,
            reservation_token: None,
            prefab: String::new(),
            health: 0.0,
            hunger: 0.0,
            sanity: 0.0,
            has_axe: false,
            inventory: Vec::new(),
            placed_at_portal_id: None,
            error,
        }
    }

    fn live_player_matches_userid(&self, guid: u32, userid: &str) -> Result<bool, LuaError> {
        self.host
            .runtime()
            .lua()
            .load(
                r#"
                local guid, userid = ...
                local e = Ents[guid]
                return e ~= nil and e:IsValid() == true and e.userid == userid
                "#,
            )
            .call((guid as i64, userid))
            .map_err(LuaError::from)
    }

    /// Centralized validator checking historical terminal state + live owner
    /// tuple + live Lua entity + unconsumed reservation token uniformly across
    /// `Prepare`, `Commit`, `Abort`, and `Status`.
    fn validate_existing_inbound(
        &self,
        rec: &InboundTransferRecord,
        to_shard_id: &str,
        userid: &str,
        payload_hash: &str,
        generation: u64,
    ) -> MigrateAck {
        if to_shard_id != self.shard_id
            || rec.userid != userid
            || rec.payload_hash != payload_hash
            || rec.generation != generation
        {
            return Self::make_ack(
                &self.shard_id,
                rec.ack.transfer_id,
                userid,
                payload_hash,
                generation,
                TransferState::ProtocolError,
                Some("identity/shard/hash/generation conflict on existing transfer".to_string()),
            );
        }
        if rec.state == TransferState::Committed {
            let own_opt = self.ownership.get(&rec.userid);
            let Some(own) = own_opt else {
                return Self::make_ack(
                    &self.shard_id,
                    rec.ack.transfer_id,
                    userid,
                    payload_hash,
                    generation,
                    TransferState::RetiredOwner,
                    Some("transfer previously committed but ownership record missing".to_string()),
                );
            };
            if own.phase != OwnershipPhase::Active
                || own.generation != rec.generation
                || own.guid != rec.ack.new_guid
            {
                return Self::make_ack(
                    &self.shard_id,
                    rec.ack.transfer_id,
                    userid,
                    payload_hash,
                    generation,
                    TransferState::RetiredOwner,
                    Some("transfer previously committed but ownership retired/moved".to_string()),
                );
            }
            let live_ok = self
                .live_player_matches_userid(rec.ack.new_guid, &rec.userid)
                .unwrap_or(false);
            if !live_ok {
                return Self::make_ack(
                    &self.shard_id,
                    rec.ack.transfer_id,
                    userid,
                    payload_hash,
                    generation,
                    TransferState::OwnerUnavailable,
                    Some("transfer committed but live Lua entity missing/mismatched".to_string()),
                );
            }
            let mut ack = rec.ack.clone();
            ack.responder_shard_id = self.shard_id.clone();
            ack.owner_live = true;
            // Only expose single-use reservation_token while it remains unconsumed!
            ack.reservation_token = own.reservation_token;
            return ack;
        }
        let mut ack = rec.ack.clone();
        ack.responder_shard_id = self.shard_id.clone();
        ack
    }

    fn record_terminal_reject(&mut self, pkt: &MigratePreparePacket, err: String) -> MigrateAck {
        let ack = Self::make_ack(
            &self.shard_id,
            pkt.transfer_id,
            &pkt.userid,
            &pkt.payload_hash,
            pkt.ownership_generation,
            TransferState::TerminalRejected,
            Some(err),
        );
        let key = (pkt.from_shard_id.clone(), pkt.transfer_id);
        self.inbound_transfers
            .entry(key)
            .or_insert_with(|| InboundTransferRecord {
                userid: pkt.userid.clone(),
                display_name: pkt.display_name.clone(),
                prefab: pkt.prefab.clone(),
                payload_hash: pkt.payload_hash.clone(),
                generation: pkt.ownership_generation,
                owned_guids: BTreeSet::new(),
                staging_interval: None,
                promotion_interval: None,
                prior_ownership: None,
                roster_delta: None,
                pre_all_players_guids: HashSet::new(),
                state: TransferState::TerminalRejected,
                ack: ack.clone(),
            });
        ack
    }

    /// Handles Phase-1 `MigratePrepare`:
    /// - Resolves existing `(from_shard_id, transfer_id)` BEFORE every
    ///   malformed-packet rejection check (returning `ProtocolError`, never
    ///   `TerminalRejected`, for conflicting replays).
    /// - Validates `MigratedAway.target_shard_id == pkt.from_shard_id` and saves
    ///   `prior_ownership` verbatim for abort restoration.
    /// - Reserves `OwnershipPhase::PendingIn` BEFORE staging and quarantines
    ///   the arrival until `Commit` promotes it.
    pub fn handle_inbound_prepare(&mut self, pkt: &MigratePreparePacket) -> MigrateAck {
        // P0-03: check existing transaction key FIRST before rejecting bad
        // to_shard_id or blank userid so malformed replays NEVER return TerminalRejected!
        let key = (pkt.from_shard_id.clone(), pkt.transfer_id);
        if self.inbound_transfers.contains_key(&key) {
            if pkt.to_shard_id != self.shard_id || pkt.userid.trim().is_empty() {
                return Self::make_ack(
                    &self.shard_id,
                    pkt.transfer_id,
                    &pkt.userid,
                    &pkt.payload_hash,
                    pkt.ownership_generation,
                    TransferState::ProtocolError,
                    Some("conflicting malformed replay for existing transfer".to_string()),
                );
            }
            let recomputed = compute_prepare_payload_hash(
                &pkt.from_shard_id,
                &pkt.to_shard_id,
                pkt.target_portal_id,
                pkt.transfer_id,
                pkt.ownership_generation,
                &pkt.userid,
                &pkt.display_name,
                &pkt.prefab,
                &pkt.expected_inventory,
                &pkt.save_record,
                pkt.expected_health,
                pkt.expected_hunger,
                pkt.expected_sanity,
            );
            match recomputed {
                Ok(h) if h == pkt.payload_hash => {
                    let existing = &self.inbound_transfers[&key];
                    return self.validate_existing_inbound(
                        existing,
                        &pkt.to_shard_id,
                        &pkt.userid,
                        &pkt.payload_hash,
                        pkt.ownership_generation,
                    );
                }
                Ok(h) => {
                    return Self::make_ack(
                        &self.shard_id,
                        pkt.transfer_id,
                        &pkt.userid,
                        &pkt.payload_hash,
                        pkt.ownership_generation,
                        TransferState::ProtocolError,
                        Some(format!(
                            "payload_hash mismatch on replay: pkt='{}' computed='{}'",
                            pkt.payload_hash, h
                        )),
                    );
                }
                Err(e) => {
                    return Self::make_ack(
                        &self.shard_id,
                        pkt.transfer_id,
                        &pkt.userid,
                        &pkt.payload_hash,
                        pkt.ownership_generation,
                        TransferState::ProtocolError,
                        Some(e.to_string()),
                    );
                }
            }
        }

        if pkt.to_shard_id != self.shard_id {
            return Self::make_ack(
                &self.shard_id,
                pkt.transfer_id,
                &pkt.userid,
                &pkt.payload_hash,
                pkt.ownership_generation,
                TransferState::TerminalRejected,
                Some(format!(
                    "destination shard mismatch: pkt='{}' local='{}'",
                    pkt.to_shard_id, self.shard_id
                )),
            );
        }
        if pkt.userid.trim().is_empty() {
            return self.record_terminal_reject(
                pkt,
                "empty or whitespace userid rejected on Prepare".to_string(),
            );
        }

        let computed_hash = match compute_prepare_payload_hash(
            &pkt.from_shard_id,
            &pkt.to_shard_id,
            pkt.target_portal_id,
            pkt.transfer_id,
            pkt.ownership_generation,
            &pkt.userid,
            &pkt.display_name,
            &pkt.prefab,
            &pkt.expected_inventory,
            &pkt.save_record,
            pkt.expected_health,
            pkt.expected_hunger,
            pkt.expected_sanity,
        ) {
            Ok(h) => h,
            Err(e) => {
                let key = (pkt.from_shard_id.clone(), pkt.transfer_id);
                if self.inbound_transfers.contains_key(&key) {
                    return Self::make_ack(
                        &self.shard_id,
                        pkt.transfer_id,
                        &pkt.userid,
                        &pkt.payload_hash,
                        pkt.ownership_generation,
                        TransferState::ProtocolError,
                        Some(e.to_string()),
                    );
                }
                return self.record_terminal_reject(pkt, e.to_string());
            }
        };
        let key = (pkt.from_shard_id.clone(), pkt.transfer_id);
        if computed_hash != pkt.payload_hash {
            let msg = format!(
                "payload_hash mismatch: pkt='{}' computed='{}'",
                pkt.payload_hash, computed_hash
            );
            if self.inbound_transfers.contains_key(&key) {
                return Self::make_ack(
                    &self.shard_id,
                    pkt.transfer_id,
                    &pkt.userid,
                    &pkt.payload_hash,
                    pkt.ownership_generation,
                    TransferState::ProtocolError,
                    Some(msg),
                );
            }
            return self.record_terminal_reject(pkt, msg);
        }

        if let Some(existing) = self.inbound_transfers.get(&key) {
            return self.validate_existing_inbound(
                existing,
                &pkt.to_shard_id,
                &pkt.userid,
                &pkt.payload_hash,
                pkt.ownership_generation,
            );
        }

        // P0-01: allow returning player ONLY if Retired or MigratedAway from
        // the EXACT target_shard_id; capture prior_ownership verbatim!
        let prior_ownership = self.ownership.get(&pkt.userid).cloned();
        if let Some(ref rec) = prior_ownership {
            match rec.phase {
                OwnershipPhase::Retired => {}
                OwnershipPhase::MigratedAway {
                    ref target_shard_id,
                    ..
                } if target_shard_id == &pkt.from_shard_id => {}
                OwnershipPhase::MigratedAway {
                    ref target_shard_id,
                    ..
                } => {
                    return self.record_terminal_reject(
                        pkt,
                        format!(
                            "return migration shard mismatch for '{}': expected from '{}', got '{}'",
                            pkt.userid, target_shard_id, pkt.from_shard_id
                        ),
                    );
                }
                _ => {
                    return self.record_terminal_reject(
                        pkt,
                        format!(
                            "userid '{}' already active/in-flight on destination (phase={:?})",
                            pkt.userid, rec.phase
                        ),
                    );
                }
            }
        }

        let pre_lua = match self.snapshot_ent_guids() {
            Ok(g) => g,
            Err(e) => return self.record_terminal_reject(pkt, e.to_string()),
        };
        let pre_rust = match self.snapshot_native_guids() {
            Ok(g) => g,
            Err(e) => return self.record_terminal_reject(pkt, e.to_string()),
        };
        let pre_ap = match self.snapshot_all_players_guids() {
            Ok(g) => g,
            Err(e) => return self.record_terminal_reject(pkt, e.to_string()),
        };

        // P1-03: reserve PendingIn ownership fence BEFORE entering Lua staging
        // so no concurrent Join or second Prepare for this userid can overlap!
        self.ownership.insert(
            pkt.userid.clone(),
            OwnershipRecord {
                guid: 0,
                generation: pkt.ownership_generation,
                phase: OwnershipPhase::PendingIn,
                reservation_token: None,
                resume_token: None,
                resume_allowed: false,
                pending_in_transfer_id: Some(pkt.transfer_id),
                known_tree_guids: BTreeSet::new(),
            },
        );

        let stage_res = (|| -> Result<(PlayerVitalSnapshot, Option<u32>, BTreeSet<u32>), LuaError> {
            let lua = self.host.runtime().lua();
            let mut nodes = 0usize;
            let saved_val = decode_lua_value(lua, &pkt.save_record, 0, &mut nodes)?;
            let Value::Table(ref saved_tbl) = saved_val else {
                return Err(LuaError::Runtime(
                    "incoming save_record must be a Lua table".to_string(),
                ));
            };
            let saved_prefab: String = saved_tbl
                .get::<Option<String>>("prefab")?
                .unwrap_or_default();
            if saved_prefab.is_empty() || saved_prefab != pkt.prefab {
                return Err(LuaError::Runtime(format!(
                    "save_record prefab mismatch: pkt='{}' record='{}'",
                    pkt.prefab, saved_prefab
                )));
            }

            // P1-05: stage player QUARANTINED — DO NOT insert into AllPlayers,
            // DO NOT upsert connected_clients roster, DO NOT emit ms_playerspawn!
            let res: Table = lua
                .load(
                    r#"
                    local saved, userid, display_name, target_portal_id, inject_err = ...
                    assert(type(saved) == "table", "saved record must be a table")
                    assert(type(rawget(_G, "SpawnSaveRecord")) == "function", "SpawnSaveRecord missing")
                    local newents = {}
                    local player = SpawnSaveRecord(saved, newents)
                    assert(player ~= nil and player:IsValid(), "SpawnSaveRecord returned invalid player")
                    player.userid = userid
                    player.name = display_name
                    if inject_err then
                        error("injected post-spawn staging failure", 0)
                    end
                    if player.Network ~= nil and player.Network.SetClassifiedTarget ~= nil then
                        player.Network:SetClassifiedTarget(player)
                    end
                    if player.player_classified ~= nil and player.player_classified.Network ~= nil and player.player_classified.Network.SetClassifiedTarget ~= nil then
                        player.player_classified.Network:SetClassifiedTarget(player)
                    end
                    if player.components ~= nil and player.components.playercontroller == nil and player.AddComponent ~= nil then
                        player:AddComponent("playercontroller")
                    end
                    local placed_portal = nil
                    if target_portal_id ~= nil and target_portal_id > 0 then
                        for _, e in pairs(Ents) do
                            if e ~= nil and e:IsValid() and e.Transform ~= nil and e.components ~= nil and e.components.worldmigrator ~= nil then
                                if tonumber(e.components.worldmigrator.id) == target_portal_id then
                                    local px, _, pz = e.Transform:GetWorldPosition()
                                    player.Transform:SetPosition(px, 0, pz)
                                    placed_portal = target_portal_id
                                    break
                                end
                            end
                        end
                    end
                    if placed_portal == nil then
                        local x, _, z = 0, 0, 0
                        if player.Transform ~= nil then x, _, z = player.Transform:GetWorldPosition() end
                        if TheWorld ~= nil and TheWorld.Map ~= nil and not TheWorld.Map:IsPassableAtPoint(x, 0, z) then
                            if TheWorld.components ~= nil and TheWorld.components.playerspawner ~= nil then
                                TheWorld.components.playerspawner:SpawnAtNextLocation(TheWorld, player)
                            else
                                player.Transform:SetPosition(0, 0, 0)
                            end
                        end
                    end
                    return { guid = player.GUID, portal = placed_portal }
                    "#,
                )
                .call((
                    saved_val,
                    pkt.userid.as_str(),
                    pkt.display_name.as_str(),
                    pkt.target_portal_id as i64,
                    self.inject_dst_post_spawn_error,
                ))?;

            let guid_val: Value = res.get("guid")?;
            let portal: Option<u32> = res.get::<Option<i64>>("portal")?.map(|p| p as u32);
            let new_guid = extract_guid(&guid_val)
                .map_err(|e| LuaError::Runtime(format!("invalid migrated player GUID: {e}")))?;
            let snap = self.read_player_vitals(new_guid)?;
            if snap.userid != pkt.userid || snap.prefab != pkt.prefab {
                return Err(LuaError::Runtime(format!(
                    "post-staging identity/prefab mismatch: expected ('{}','{}'), got ('{}','{}')",
                    pkt.userid, pkt.prefab, snap.userid, snap.prefab
                )));
            }
            // P1-03: reject aliased transferable physical GUIDs on staged tree!
            Self::ensure_unique_transferable_guids(&snap, "handle_inbound_prepare(staged)")?;
            let got_inv = snap.parity_inventory();
            if got_inv != pkt.expected_inventory {
                return Err(LuaError::Runtime(format!(
                    "pre-commit inventory parity mismatch: expected={:?} got={:?}",
                    pkt.expected_inventory, got_inv
                )));
            }
            assert_vitals_close("health", pkt.expected_health, snap.health, 1.0)?;
            assert_vitals_close("hunger", pkt.expected_hunger, snap.hunger, 1.0)?;
            assert_vitals_close("sanity", pkt.expected_sanity, snap.sanity, 1.0)?;

            let post_lua = self.snapshot_ent_guids()?;
            let post_rust = self.snapshot_native_guids()?;
            let mut owned: BTreeSet<u32> = post_lua.difference(&pre_lua).copied().collect();
            for g in post_rust.difference(&pre_rust) {
                owned.insert(*g);
            }
            Ok((snap, portal, owned))
        })();

        let (snap, portal, owned_guids) = match stage_res {
            Ok(ok) => ok,
            Err(err) => {
                // P0-02: capture bounded upper GUID allocated during staging
                // IMMEDIATELY before returning control so a delayed Abort NEVER
                // sweeps later unrelated Player B joins or world spawns!
                let tx_alloc_upper_bound = self.current_max_live_native_guid();
                let mut owned = BTreeSet::new();
                let snap_err = if self.inject_prepare_post_fail_snapshot_error {
                    self.inject_prepare_post_fail_snapshot_error = false;
                    Some(LuaError::Runtime(
                        "injected post-failure snapshot enumeration error".to_string(),
                    ))
                } else {
                    match (self.snapshot_ent_guids(), self.snapshot_native_guids()) {
                        (Ok(post_lua), Ok(post_rust)) => {
                            for g in post_lua.difference(&pre_lua) {
                                owned.insert(*g);
                            }
                            for g in post_rust.difference(&pre_rust) {
                                owned.insert(*g);
                            }
                            None
                        }
                        (Err(e), _) | (_, Err(e)) => Some(e),
                    }
                };
                if let Some(se) = snap_err {
                    let msg = format!("{err}; CLEANUP_SNAPSHOT_ERROR: {se}");
                    let ack = Self::make_ack(
                        &self.shard_id,
                        pkt.transfer_id,
                        &pkt.userid,
                        &pkt.payload_hash,
                        pkt.ownership_generation,
                        TransferState::CleanupPending,
                        Some(msg),
                    );
                    self.inbound_transfers.insert(
                        key,
                        InboundTransferRecord {
                            userid: pkt.userid.clone(),
                            display_name: pkt.display_name.clone(),
                            prefab: pkt.prefab.clone(),
                            payload_hash: pkt.payload_hash.clone(),
                            generation: pkt.ownership_generation,
                            owned_guids: owned,
                            staging_interval: Some(AllocInterval {
                                pre_lua,
                                pre_rust,
                                upper_bound: tx_alloc_upper_bound,
                                incomplete: true,
                            }),
                            promotion_interval: None,
                            prior_ownership,
                            roster_delta: None,
                            pre_all_players_guids: pre_ap,
                            state: TransferState::CleanupPending,
                            ack: ack.clone(),
                        },
                    );
                    return ack;
                }
                match self.cleanup_owned_guids_fixed_point(&mut owned, &pre_ap, None) {
                    Ok(()) => {
                        // Restore prior_ownership verbatim (preserving MigratedAway!)
                        if let Some(prev) = prior_ownership {
                            self.ownership.insert(pkt.userid.clone(), prev);
                        } else {
                            self.ownership.remove(&pkt.userid);
                        }
                        return self.record_terminal_reject(pkt, err.to_string());
                    }
                    Err(ce) => {
                        let msg = format!("{err}; CLEANUP_PENDING: {ce}");
                        let ack = Self::make_ack(
                            &self.shard_id,
                            pkt.transfer_id,
                            &pkt.userid,
                            &pkt.payload_hash,
                            pkt.ownership_generation,
                            TransferState::CleanupPending,
                            Some(msg),
                        );
                        self.inbound_transfers.insert(
                            key,
                            InboundTransferRecord {
                                userid: pkt.userid.clone(),
                                display_name: pkt.display_name.clone(),
                                prefab: pkt.prefab.clone(),
                                payload_hash: pkt.payload_hash.clone(),
                                generation: pkt.ownership_generation,
                                owned_guids: owned,
                                staging_interval: None,
                                promotion_interval: None,
                                prior_ownership,
                                roster_delta: None,
                                pre_all_players_guids: pre_ap,
                                state: TransferState::CleanupPending,
                                ack: ack.clone(),
                            },
                        );
                        return ack;
                    }
                }
            }
        };

        let ack = MigrateAck {
            responder_shard_id: self.shard_id.clone(),
            transfer_id: pkt.transfer_id,
            userid: pkt.userid.clone(),
            payload_hash: pkt.payload_hash.clone(),
            ownership_generation: pkt.ownership_generation,
            state: TransferState::PendingIn,
            owner_live: false,
            new_guid: snap.guid,
            reservation_token: None,
            prefab: snap.prefab.clone(),
            health: snap.health,
            hunger: snap.hunger,
            sanity: snap.sanity,
            has_axe: snap.has_axe,
            inventory: snap.parity_inventory(),
            placed_at_portal_id: portal,
            error: None,
        };
        self.ownership.insert(
            pkt.userid.clone(),
            OwnershipRecord {
                guid: snap.guid,
                generation: pkt.ownership_generation,
                phase: OwnershipPhase::PendingIn,
                reservation_token: None,
                resume_token: None,
                resume_allowed: false,
                pending_in_transfer_id: Some(pkt.transfer_id),
                known_tree_guids: owned_guids.clone(),
            },
        );
        self.inbound_transfers.insert(
            key,
            InboundTransferRecord {
                userid: pkt.userid.clone(),
                display_name: pkt.display_name.clone(),
                prefab: pkt.prefab.clone(),
                payload_hash: pkt.payload_hash.clone(),
                generation: pkt.ownership_generation,
                owned_guids,
                staging_interval: None,
                promotion_interval: None,
                prior_ownership,
                roster_delta: None,
                pre_all_players_guids: pre_ap,
                state: TransferState::PendingIn,
                ack: ack.clone(),
            },
        );
        ack
    }

    pub fn handle_inbound_commit(
        &mut self,
        from_shard_id: &str,
        to_shard_id: &str,
        transfer_id: u64,
        userid: &str,
        payload_hash: &str,
        generation: u64,
    ) -> MigrateAck {
        if to_shard_id != self.shard_id {
            return Self::make_ack(
                &self.shard_id,
                transfer_id,
                userid,
                payload_hash,
                generation,
                TransferState::ProtocolError,
                Some("commit destination shard mismatch".to_string()),
            );
        }
        let key = (from_shard_id.to_string(), transfer_id);
        let (pending_guid, display_name, prefab) = match self.inbound_transfers.get(&key) {
            Some(rec) => {
                let checked = self.validate_existing_inbound(
                    rec,
                    to_shard_id,
                    userid,
                    payload_hash,
                    generation,
                );
                if checked.state != TransferState::PendingIn {
                    return checked;
                }
                (
                    rec.ack.new_guid,
                    rec.display_name.clone(),
                    rec.prefab.clone(),
                )
            }
            None => {
                return Self::make_ack(
                    &self.shard_id,
                    transfer_id,
                    userid,
                    payload_hash,
                    generation,
                    TransferState::NotFound,
                    Some("unknown transfer on commit".to_string()),
                );
            }
        };

        let own_ok = self.ownership.get(userid).is_some_and(|r| {
            r.phase == OwnershipPhase::PendingIn
                && r.pending_in_transfer_id == Some(transfer_id)
                && r.guid == pending_guid
                && r.generation == generation
        });
        if !own_ok {
            return Self::make_ack(
                &self.shard_id,
                transfer_id,
                userid,
                payload_hash,
                generation,
                TransferState::ProtocolError,
                Some("PendingIn ownership tuple no longer matches on commit".to_string()),
            );
        }
        let expected_inv = self.inbound_transfers[&key].ack.inventory.clone();
        let expected_prefab = self.inbound_transfers[&key].ack.prefab.clone();
        match self.read_player_vitals(pending_guid) {
            Ok(snap)
                if snap.userid == userid
                    && snap.prefab == expected_prefab
                    && snap.parity_inventory() == expected_inv
                    && Self::ensure_unique_transferable_guids(&snap, "handle_inbound_commit(pre)")
                        .is_ok() => {}
            _ => {
                return Self::make_ack(
                    &self.shard_id,
                    transfer_id,
                    userid,
                    payload_hash,
                    generation,
                    TransferState::OwnerUnavailable,
                    Some("live PendingIn entity failed pre-commit re-validation".to_string()),
                );
            }
        }

        // P0-01: refuse to enter Lua promotion if pre_promotion baseline snapshots
        // cannot be captured (leaving PendingIn intact & unpromoted!).
        let promo_pre_lua = match self.snapshot_ent_guids() {
            Ok(g) => g,
            Err(e) => {
                return Self::make_ack(
                    &self.shard_id,
                    transfer_id,
                    userid,
                    payload_hash,
                    generation,
                    TransferState::CleanupPending,
                    Some(format!("cannot snapshot pre_promotion Lua GUIDs: {e}")),
                );
            }
        };
        let promo_pre_rust = match self.snapshot_native_guids() {
            Ok(g) => g,
            Err(e) => {
                return Self::make_ack(
                    &self.shard_id,
                    transfer_id,
                    userid,
                    payload_hash,
                    generation,
                    TransferState::CleanupPending,
                    Some(format!("cannot snapshot pre_promotion native GUIDs: {e}")),
                );
            }
        };
        // P1-06: journal PromotingUncertain BEFORE entering Lua ms_playerspawn
        // / AllPlayers mutation so Status/Commit retries NEVER re-invoke it!
        {
            let rec = self.inbound_transfers.get_mut(&key).unwrap();
            rec.state = TransferState::PromotingUncertain;
            rec.ack.responder_shard_id = self.shard_id.clone();
            rec.ack.state = TransferState::PromotingUncertain;
            rec.ack.owner_live = false;
            rec.ack.reservation_token = None;
        }

        let roster_delta = match self.apply_roster_upsert(ConnectedClient {
            userid: userid.to_string(),
            name: display_name,
            prefab,
            admin: true,
            performance: 0,
            colour: [1.0, 1.0, 1.0, 1.0],
        }) {
            Ok(d) => d,
            Err(e) => {
                let rec = self.inbound_transfers.get_mut(&key).unwrap();
                rec.state = TransferState::PromotionFailedCleanupPending;
                rec.ack.state = TransferState::PromotionFailedCleanupPending;
                rec.ack.error = Some(format!("commit roster upsert failed: {e}"));
                return rec.ack.clone();
            }
        };
        if let Some(rec) = self.inbound_transfers.get_mut(&key) {
            rec.roster_delta = Some(roster_delta);
        }

        let promote_res = self
            .host
            .runtime()
            .lua()
            .load(
                r#"
                local guid, userid = ...
                local player = Ents[guid]
                assert(player ~= nil and player:IsValid() and player.userid == userid, "player vanished during Commit promotion")
                if type(AllPlayers) == "table" then
                    local found = false
                    for _, p in ipairs(AllPlayers) do
                        if p == player then found = true break end
                    end
                    if not found then
                        table.insert(AllPlayers, player)
                    end
                end
                if TheWorld ~= nil and type(TheWorld.PushEvent) == "function" then
                    TheWorld:PushEvent("ms_playerspawn", player)
                end
                "#,
            )
            .call::<()>((pending_guid as i64, userid));

        // P0-01: record separate promotion_interval disjoint from staging_interval!
        let promo_ub = self.current_max_live_native_guid();
        match (self.snapshot_ent_guids(), self.snapshot_native_guids()) {
            (Ok(al), Ok(ar)) => {
                let rec = self.inbound_transfers.get_mut(&key).unwrap();
                for g in al.difference(&promo_pre_lua) {
                    rec.owned_guids.insert(*g);
                }
                for g in ar.difference(&promo_pre_rust) {
                    rec.owned_guids.insert(*g);
                }
            }
            _ => {
                let rec = self.inbound_transfers.get_mut(&key).unwrap();
                rec.promotion_interval = Some(AllocInterval {
                    pre_lua: promo_pre_lua,
                    pre_rust: promo_pre_rust,
                    upper_bound: promo_ub,
                    incomplete: true,
                });
            }
        }

        if let Err(e) = promote_res {
            let rec = self.inbound_transfers.get_mut(&key).unwrap();
            rec.state = TransferState::PromotionFailedCleanupPending;
            rec.ack.responder_shard_id = self.shard_id.clone();
            rec.ack.state = TransferState::PromotionFailedCleanupPending;
            rec.ack.owner_live = false;
            rec.ack.reservation_token = None;
            rec.ack.error = Some(format!("commit promotion failed: {e}"));
            return rec.ack.clone();
        }

        // P0-02 + P1-03: post-promotion revalidation AFTER ms_playerspawn ran
        // (propagating exact ensure_unique_transferable_guids error message!).
        let post_err = match self.read_player_vitals(pending_guid) {
            Ok(snap) => {
                if snap.userid != userid || snap.prefab != expected_prefab {
                    Some("post-promotion identity/prefab mismatch".to_string())
                } else if let Err(ue) =
                    Self::ensure_unique_transferable_guids(&snap, "handle_inbound_commit(post)")
                {
                    Some(ue.to_string())
                } else if snap.parity_inventory() != expected_inv {
                    Some("post-promotion inventory parity mismatch".to_string())
                } else {
                    None
                }
            }
            Err(e) => Some(format!("post-promotion entity vanished: {e}")),
        };
        if let Some(err_msg) = post_err {
            let rec = self.inbound_transfers.get_mut(&key).unwrap();
            rec.state = TransferState::PromotionFailedCleanupPending;
            rec.ack.responder_shard_id = self.shard_id.clone();
            rec.ack.state = TransferState::PromotionFailedCleanupPending;
            rec.ack.owner_live = false;
            rec.ack.reservation_token = None;
            rec.ack.error = Some(err_msg);
            return rec.ack.clone();
        }

        let token = Some(self.alloc_reservation_token());
        let owned_snapshot = self.inbound_transfers[&key].owned_guids.clone();
        let rec = self.inbound_transfers.get_mut(&key).unwrap();
        rec.state = TransferState::Committed;
        rec.ack.responder_shard_id = self.shard_id.clone();
        rec.ack.state = TransferState::Committed;
        rec.ack.owner_live = true;
        rec.ack.reservation_token = token;
        rec.ack.error = None;
        // P1-02: drop 100% of world-sized baseline HashSet heap capacity!
        rec.staging_interval = None;
        rec.promotion_interval = None;
        rec.pre_all_players_guids = HashSet::new();
        rec.prior_ownership = None;
        if let Some(own) = self.ownership.get_mut(userid) {
            if own.generation == generation
                && own.guid == pending_guid
                && own.pending_in_transfer_id == Some(transfer_id)
            {
                own.phase = OwnershipPhase::Active;
                own.reservation_token = token;
                own.resume_token = None;
                own.resume_allowed = false;
                own.pending_in_transfer_id = None;
                own.known_tree_guids = owned_snapshot;
                own.known_tree_guids.insert(pending_guid);
            }
        }
        rec.ack.clone()
    }

    pub fn handle_inbound_abort(
        &mut self,
        from_shard_id: &str,
        to_shard_id: &str,
        transfer_id: u64,
        userid: &str,
        payload_hash: &str,
        generation: u64,
    ) -> MigrateAck {
        if to_shard_id != self.shard_id {
            return Self::make_ack(
                &self.shard_id,
                transfer_id,
                userid,
                payload_hash,
                generation,
                TransferState::ProtocolError,
                Some("abort destination shard mismatch".to_string()),
            );
        }
        let key = (from_shard_id.to_string(), transfer_id);
        let (
            mut owned_guids,
            pre_ap,
            roster_delta,
            prior_ownership,
            expected_guid,
            mut staging_iv,
            mut promotion_iv,
        ) = {
            let Some(rec) = self.inbound_transfers.get(&key) else {
                // Install terminal abort tombstone so late Prepare cannot resurrect this key!
                let ack = Self::make_ack(
                    &self.shard_id,
                    transfer_id,
                    userid,
                    payload_hash,
                    generation,
                    TransferState::TerminalAborted,
                    None,
                );
                self.inbound_transfers.insert(
                    key,
                    InboundTransferRecord {
                        userid: userid.to_string(),
                        display_name: String::new(),
                        prefab: String::new(),
                        payload_hash: payload_hash.to_string(),
                        generation,
                        owned_guids: BTreeSet::new(),
                        staging_interval: None,
                        promotion_interval: None,
                        prior_ownership: None,
                        roster_delta: None,
                        pre_all_players_guids: HashSet::new(),
                        state: TransferState::TerminalAborted,
                        ack: ack.clone(),
                    },
                );
                return ack;
            };
            let checked = self.validate_existing_inbound(
                rec,
                to_shard_id,
                userid,
                payload_hash,
                generation,
            );
            if !matches!(
                checked.state,
                TransferState::PendingIn
                    | TransferState::CleanupPending
                    | TransferState::PromotingUncertain
                    | TransferState::PromotionFailedCleanupPending
            ) {
                return checked;
            }
            (
                rec.owned_guids.clone(),
                rec.pre_all_players_guids.clone(),
                rec.roster_delta.clone(),
                rec.prior_ownership.clone(),
                rec.ack.new_guid,
                rec.staging_interval.clone(),
                rec.promotion_interval.clone(),
            )
        };

        if self.inject_inbound_abort_cleanup_error {
            self.inject_inbound_abort_cleanup_error = false;
            let rec = self.inbound_transfers.get_mut(&key).unwrap();
            rec.state = TransferState::CleanupPending;
            rec.ack.responder_shard_id = self.shard_id.clone();
            rec.ack.state = TransferState::CleanupPending;
            rec.ack.error = Some("injected inbound abort cleanup failure".to_string());
            return rec.ack.clone();
        }

        // P0-01: reconstruct ownership independently from each incomplete disjoint
        // bounded interval (staging_interval AND promotion_interval) so an
        // unrelated Player B who joined BETWEEN Prepare and Commit is NEVER touched!
        let has_incomplete = staging_iv.as_ref().is_some_and(|i| i.incomplete)
            || promotion_iv.as_ref().is_some_and(|i| i.incomplete);
        if has_incomplete {
            let (cur_lua, cur_rust) =
                match (self.snapshot_ent_guids(), self.snapshot_native_guids()) {
                    (Ok(l), Ok(r)) => (l, r),
                    (Err(e), _) | (_, Err(e)) => {
                        let rec = self.inbound_transfers.get_mut(&key).unwrap();
                        rec.state = TransferState::CleanupPending;
                        rec.ack.responder_shard_id = self.shard_id.clone();
                        rec.ack.state = TransferState::CleanupPending;
                        rec.ack.error = Some(format!("incomplete enumeration retry failed: {e}"));
                        return rec.ack.clone();
                    }
                };
            for iv_opt in [&mut staging_iv, &mut promotion_iv] {
                if let Some(iv) = iv_opt.as_mut().filter(|i| i.incomplete) {
                    let Some(ub) = iv.upper_bound else {
                        let rec = self.inbound_transfers.get_mut(&key).unwrap();
                        rec.state = TransferState::CleanupPending;
                        rec.ack.responder_shard_id = self.shard_id.clone();
                        rec.ack.state = TransferState::CleanupPending;
                        rec.ack.error = Some(
                            "incomplete enumeration missing bounded upper_bound".to_string(),
                        );
                        return rec.ack.clone();
                    };
                    for &g in cur_lua.difference(&iv.pre_lua) {
                        if g <= ub {
                            owned_guids.insert(g);
                        }
                    }
                    for &g in cur_rust.difference(&iv.pre_rust) {
                        if g <= ub {
                            owned_guids.insert(g);
                        }
                    }
                    iv.incomplete = false;
                }
            }
            if let Some(rec) = self.inbound_transfers.get_mut(&key) {
                rec.owned_guids = owned_guids.clone();
                rec.staging_interval = staging_iv.clone();
                rec.promotion_interval = promotion_iv.clone();
            }
        }

        // P1-04: propagate cleanup/snapshot errors and preserve evolving owned_guids!
        let cleanup_res =
            self.cleanup_owned_guids_fixed_point(&mut owned_guids, &pre_ap, roster_delta.clone());
        if let Err(ce) = cleanup_res {
            let rec = self.inbound_transfers.get_mut(&key).unwrap();
            rec.owned_guids = owned_guids;
            rec.roster_delta = roster_delta;
            rec.state = TransferState::CleanupPending;
            rec.ack.responder_shard_id = self.shard_id.clone();
            rec.ack.state = TransferState::CleanupPending;
            rec.ack.error = Some(format!("inbound abort cleanup pending: {ce}"));
            return rec.ack.clone();
        }

        // P0-01 + P1-03: bind Abort restoration strictly to (transfer_id, guid, generation)!
        let should_restore = self.ownership.get(userid).is_some_and(|own| {
            own.phase == OwnershipPhase::PendingIn
                && own.pending_in_transfer_id == Some(transfer_id)
                && own.generation == generation
                && (own.guid == 0 || expected_guid == 0 || own.guid == expected_guid)
        });
        if should_restore {
            if let Some(prev) = prior_ownership {
                self.ownership.insert(userid.to_string(), prev);
            } else {
                self.ownership.remove(userid);
            }
        }
        let rec = self.inbound_transfers.get_mut(&key).unwrap();
        rec.owned_guids = owned_guids;
        // P1-02: drop 100% of world-sized baseline HashSet heap capacity!
        rec.staging_interval = None;
        rec.promotion_interval = None;
        rec.pre_all_players_guids = HashSet::new();
        rec.prior_ownership = None;
        rec.state = TransferState::TerminalAborted;
        rec.ack.responder_shard_id = self.shard_id.clone();
        rec.ack.state = TransferState::TerminalAborted;
        rec.ack.owner_live = false;
        rec.ack.reservation_token = None;
        rec.ack.error = None;
        rec.roster_delta = None;
        rec.ack.clone()
    }

    pub fn handle_inbound_status(
        &self,
        from_shard_id: &str,
        to_shard_id: &str,
        transfer_id: u64,
        userid: &str,
        payload_hash: &str,
        generation: u64,
    ) -> MigrateAck {
        if to_shard_id != self.shard_id {
            return Self::make_ack(
                &self.shard_id,
                transfer_id,
                userid,
                payload_hash,
                generation,
                TransferState::ProtocolError,
                Some("status destination shard mismatch".to_string()),
            );
        }
        let key = (from_shard_id.to_string(), transfer_id);
        match self.inbound_transfers.get(&key) {
            Some(rec) => self.validate_existing_inbound(
                rec,
                to_shard_id,
                userid,
                payload_hash,
                generation,
            ),
            None => Self::make_ack(
                &self.shard_id,
                transfer_id,
                userid,
                payload_hash,
                generation,
                TransferState::NotFound,
                None,
            ),
        }
    }

    /// Accepts and handles one 2PC shard-link RPC with shared absolute deadline.
    pub fn accept_one_shard_rpc(&mut self) -> Result<MigrateAck, LuaError> {
        let deadline = Instant::now() + DEFAULT_IO_TIMEOUT;
        let (mut stream, _) = accept_with_timeout(&self.shard_listener, DEFAULT_IO_TIMEOUT)?;
        let msg: ShardLinkMessage = read_wire_frame_deadline(&mut stream, deadline)?;
        let mut ack = match msg {
            ShardLinkMessage::Prepare(pkt) => self.handle_inbound_prepare(&pkt),
            ShardLinkMessage::Commit {
                from_shard_id,
                to_shard_id,
                transfer_id,
                userid,
                payload_hash,
                ownership_generation,
            } => self.handle_inbound_commit(
                &from_shard_id,
                &to_shard_id,
                transfer_id,
                &userid,
                &payload_hash,
                ownership_generation,
            ),
            ShardLinkMessage::Abort {
                from_shard_id,
                to_shard_id,
                transfer_id,
                userid,
                payload_hash,
                ownership_generation,
            } => self.handle_inbound_abort(
                &from_shard_id,
                &to_shard_id,
                transfer_id,
                &userid,
                &payload_hash,
                ownership_generation,
            ),
            ShardLinkMessage::Status {
                from_shard_id,
                to_shard_id,
                transfer_id,
                userid,
                payload_hash,
                ownership_generation,
            } => self.handle_inbound_status(
                &from_shard_id,
                &to_shard_id,
                transfer_id,
                &userid,
                &payload_hash,
                ownership_generation,
            ),
            other => {
                return Err(LuaError::Runtime(format!(
                    "unexpected inbound shard RPC: {other:?}"
                )));
            }
        };
        if let Some(ref spoof_id) = self.spoof_responder_shard_id {
            ack.responder_shard_id = spoof_id.clone();
        }
        if self.simulate_lost_prepare_ack && ack.state == TransferState::PendingIn {
            self.simulate_lost_prepare_ack = false;
            drop(stream);
            return Ok(ack);
        }
        if self.simulate_lost_commit_ack && ack.state == TransferState::Committed {
            self.simulate_lost_commit_ack = false;
            drop(stream);
            return Ok(ack);
        }
        write_wire_frame_deadline(&mut stream, &ShardLinkMessage::Ack(ack.clone()), deadline)?;
        Ok(ack)
    }
}

/// Summary of one directional 2PC Forest<->Caves migration leg.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MigrationLegReport {
    pub transfer_id: u64,
    pub from_shard_id: String,
    pub to_shard_id: String,
    pub ownership_generation: u64,
    pub reservation_token: u64,
    pub src_guid_before: u32,
    pub dst_guid_after: u32,
    pub src_ents_before: usize,
    pub src_ents_after: usize,
    pub dst_ents_before: usize,
    pub dst_ents_after: usize,
    pub src_ghost_present: bool,
    pub prefab_preserved: String,
    pub has_axe_before: bool,
    pub has_axe_after: bool,
    pub health_before: f64,
    pub health_after: f64,
    pub hunger_before: f64,
    pub hunger_after: f64,
    pub sanity_before: f64,
    pub sanity_after: f64,
    pub inventory_before: Vec<InventoryParityEntry>,
    pub inventory_after: Vec<InventoryParityEntry>,
    pub dropped_irreplaceables: Vec<String>,
    pub placed_at_portal_id: Option<u32>,
    pub save_record_bytes: usize,
    pub reconciled_lost_ack: bool,
    pub elapsed_ms: f64,
}

/// Full report emitted by `--hybrid-mp-e2e`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HybridMpE2EReport {
    pub seed: u32,
    pub forest_shard_id: String,
    pub caves_shard_id: String,
    pub forest_boot_ents: usize,
    pub caves_boot_ents: usize,
    pub sync_ticks: u64,
    pub client_count: usize,
    pub client1_saw_client2: bool,
    pub client2_saw_client1: bool,
    pub client1_moved_distance: f32,
    pub client2_moved_distance: f32,
    pub client1_saw_client2_in_frame_ents: bool,
    pub client2_saw_client1_in_frame_ents: bool,
    pub willow_stayed_in_forest: bool,
    pub caves_ticks_executed: u64,
    pub caves_wilson_moved_distance: f32,
    pub caves_wilson_received_frames: bool,
    pub caves_hunger_before_ticks: f64,
    pub caves_hunger_after_ticks: f64,
    pub caves_sanity_before_ticks: f64,
    pub caves_sanity_after_ticks: f64,
    pub wilson_returned_visible_to_willow: bool,
    pub wilson_returned_in_willow_frame_ents: bool,
    pub wilson_far_aoi_excluded: bool,
    pub willow_far_aoi_excluded: bool,
    pub forest_to_caves: MigrationLegReport,
    pub caves_to_forest: MigrationLegReport,
    pub total_elapsed_ms: f64,
}

fn send_shard_rpc_blocking(
    dst_addr: SocketAddr,
    dst: &mut HybridShardNode,
    msg: ShardLinkMessage,
) -> (Result<MigrateAck, LuaError>, Result<MigrateAck, String>) {
    let client_handle = thread::spawn(move || -> Result<MigrateAck, String> {
        let deadline = Instant::now() + DEFAULT_IO_TIMEOUT;
        let mut stream = TcpStream::connect_timeout(&dst_addr, DEFAULT_IO_TIMEOUT)
            .map_err(|e| format!("shard link connect failed: {e}"))?;
        configure_blocking_stream(&stream).map_err(|e| e.to_string())?;
        write_wire_frame_deadline(&mut stream, &msg, deadline).map_err(|e| e.to_string())?;
        let reply: ShardLinkMessage =
            read_wire_frame_deadline(&mut stream, deadline).map_err(|e| e.to_string())?;
        match reply {
            ShardLinkMessage::Ack(ack) => Ok(ack),
            other => Err(format!("unexpected shard link reply: {other:?}")),
        }
    });
    let server_res = dst.accept_one_shard_rpc();
    let client_res = client_handle
        .join()
        .map_err(|_| "shard link client thread panicked".to_string())
        .and_then(|r| r);
    (server_res, client_res)
}

/// Executes a strict 2PC migration with lost-Prepare-ACK and lost-Commit-ACK
/// reconciliation via `MigrateStatus` + confirmed `MigrateAbort`.
pub fn migrate_player_over_shard_link(
    src: &mut HybridShardNode,
    dst: &mut HybridShardNode,
    transfer_id: u64,
    player_guid: u32,
    expected_userid: &str,
    target_portal_id: u32,
) -> Result<MigrationLegReport, LuaError> {
    let t0 = Instant::now();
    let src_ents_before = src.live_entity_count()?;
    let dst_ents_before = dst.live_entity_count()?;
    let dst_shard_id = dst.shard_id.clone();

    let (pkt, before, dropped_irreplaceables) = src.prepare_outbound_migration(
        transfer_id,
        &dst_shard_id,
        target_portal_id,
        player_guid,
        expected_userid,
    )?;
    let save_record_bytes = serde_json::to_vec(&pkt.save_record)
        .map_err(|e| LuaError::Runtime(format!("serialize save_record error: {e}")))?
        .len();
    let payload_hash = pkt.payload_hash.clone();
    let generation = pkt.ownership_generation;
    let expected_inventory = pkt.expected_inventory.clone();

    let dst_addr = match dst.shard_link_addr() {
        Ok(a) => a,
        Err(e) => {
            let _ = src.rollback_outbound_migration(transfer_id);
            return Err(LuaError::Runtime(format!("dst shard_link_addr failed: {e}")));
        }
    };

    // Phase 1: Prepare (mark dispatched BEFORE wire write; reconcile if ACK lost!).
    src.mark_outbound_prepare_dispatched(transfer_id)?;
    let (_ps_res, pc_res) =
        send_shard_rpc_blocking(dst_addr, dst, ShardLinkMessage::Prepare(pkt));
    let prep_ack = match pc_res {
        Ok(ack) => {
            if let Err(id_err) = HybridShardNode::verify_ack_identity(
                &ack,
                &dst_shard_id,
                transfer_id,
                &before.userid,
                &payload_hash,
                generation,
            ) {
                src.mark_outbound_prepare_uncertain(transfer_id)?;
                return Err(LuaError::Runtime(format!(
                    "prepare ack identity mismatch (journal retained): {id_err}"
                )));
            }
            match ack.state {
                TransferState::PendingIn => {
                    src.mark_outbound_prepared_remote(transfer_id, &ack)?;
                    ack
                }
                TransferState::TerminalAborted | TransferState::TerminalRejected => {
                    src.record_outbound_aborted_proof_from_ack(transfer_id, &ack)?;
                    let _ = src.rollback_outbound_migration(transfer_id);
                    return Err(LuaError::Runtime(format!(
                        "migration prepare rejected ({:?}): {:?}",
                        ack.state, ack.error
                    )));
                }
                other => {
                    src.mark_outbound_prepare_uncertain(transfer_id)?;
                    let rec = src.reconcile_outbound_migration(dst, transfer_id)?;
                    return Err(LuaError::Runtime(format!(
                        "unexpected prepare response ({other:?}); reconciled={rec:?}"
                    )));
                }
            }
        }
        Err(err) => {
            src.mark_outbound_prepare_uncertain(transfer_id)?;
            let rec = src.reconcile_outbound_migration(dst, transfer_id)?;
            return Err(LuaError::Runtime(format!(
                "migration prepare ACK lost ({err}); reconciled={rec:?}"
            )));
        }
    };

    // Phase 2: Commit (mark dispatched BEFORE wire write; reconcile if ACK lost!).
    src.mark_outbound_commit_dispatched(transfer_id)?;
    let commit_msg = ShardLinkMessage::Commit {
        from_shard_id: src.shard_id.clone(),
        to_shard_id: dst.shard_id.clone(),
        transfer_id,
        userid: before.userid.clone(),
        payload_hash: payload_hash.clone(),
        ownership_generation: generation,
    };
    let (_cs_res, cc_res) = send_shard_rpc_blocking(dst_addr, dst, commit_msg);
    let mut reconciled_lost_ack = false;
    let final_ack = match cc_res {
        Ok(ack) => {
            if let Err(id_err) = HybridShardNode::verify_ack_identity(
                &ack,
                &dst_shard_id,
                transfer_id,
                &before.userid,
                &payload_hash,
                generation,
            ) {
                src.mark_outbound_commit_uncertain(transfer_id)?;
                return Err(LuaError::Runtime(format!(
                    "commit ack identity mismatch (journal retained): {id_err}"
                )));
            }
            if ack.state == TransferState::Committed {
                ack
            } else {
                src.mark_outbound_commit_uncertain(transfer_id)?;
                let rec = src.reconcile_outbound_migration(dst, transfer_id)?;
                return Err(LuaError::Runtime(format!(
                    "migration commit unexpected state ({:?}); reconciled={rec:?}",
                    ack.state
                )));
            }
        }
        Err(_lost_err) => {
            reconciled_lost_ack = true;
            src.mark_outbound_commit_uncertain(transfer_id)?;
            match src.reconcile_outbound_migration(dst, transfer_id)? {
                ReconcileOutcome::Committed {
                    new_guid,
                    reservation_token,
                } => {
                    let src_ents_after = src.live_entity_count()?;
                    let dst_ents_after = dst.live_entity_count()?;
                    let src_ghost_present = src.is_entity_valid(player_guid)?
                        || src.has_player_userid(&before.userid)?;
                    let arrived = dst.read_player_vitals(new_guid)?;
                    return Ok(MigrationLegReport {
                        transfer_id,
                        from_shard_id: src.shard_id.clone(),
                        to_shard_id: dst.shard_id.clone(),
                        ownership_generation: generation,
                        reservation_token,
                        src_guid_before: player_guid,
                        dst_guid_after: new_guid,
                        src_ents_before,
                        src_ents_after,
                        dst_ents_before,
                        dst_ents_after,
                        src_ghost_present,
                        prefab_preserved: arrived.prefab.clone(),
                        has_axe_before: before.has_axe,
                        has_axe_after: arrived.has_axe,
                        health_before: before.health,
                        health_after: arrived.health,
                        hunger_before: before.hunger,
                        hunger_after: arrived.hunger,
                        sanity_before: before.sanity,
                        sanity_after: arrived.sanity,
                        inventory_before: expected_inventory,
                        inventory_after: arrived.parity_inventory(),
                        dropped_irreplaceables,
                        placed_at_portal_id: prep_ack.placed_at_portal_id,
                        save_record_bytes,
                        reconciled_lost_ack,
                        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    });
                }
                ReconcileOutcome::RolledBack => {
                    return Err(LuaError::Runtime(
                        "migration commit lost ACK; reconciled and rolled back cleanly".to_string(),
                    ));
                }
                ReconcileOutcome::StillUncertain(reason) => {
                    return Err(LuaError::Runtime(format!(
                        "migration commit outcome still uncertain (journal retained): {reason}"
                    )));
                }
            }
        }
    };

    let reservation_token = final_ack.reservation_token.ok_or_else(|| {
        LuaError::Runtime("committed MigrateAck missing reservation_token".to_string())
    })?;
    src.record_outbound_committed_proof_from_ack(transfer_id, &final_ack)?;
    src.commit_outbound_migration(transfer_id, &final_ack.userid, &payload_hash, generation)?;
    let src_ents_after = src.live_entity_count()?;
    let dst_ents_after = dst.live_entity_count()?;
    let src_ghost_present =
        src.is_entity_valid(player_guid)? || src.has_player_userid(&before.userid)?;

    Ok(MigrationLegReport {
        transfer_id,
        from_shard_id: src.shard_id.clone(),
        to_shard_id: dst.shard_id.clone(),
        ownership_generation: generation,
        reservation_token,
        src_guid_before: player_guid,
        dst_guid_after: final_ack.new_guid,
        src_ents_before,
        src_ents_after,
        dst_ents_before,
        dst_ents_after,
        src_ghost_present,
        prefab_preserved: final_ack.prefab,
        has_axe_before: before.has_axe,
        has_axe_after: final_ack.has_axe,
        health_before: before.health,
        health_after: final_ack.health,
        hunger_before: before.hunger,
        hunger_after: final_ack.hunger,
        sanity_before: before.sanity,
        sanity_after: final_ack.sanity,
        inventory_before: expected_inventory,
        inventory_after: final_ack.inventory,
        dropped_irreplaceables,
        placed_at_portal_id: prep_ack.placed_at_portal_id,
        save_record_bytes,
        reconciled_lost_ack,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
    })
}

fn spawn_client_join(
    addr: SocketAddr,
    userid: String,
    display_name: String,
    prefab: String,
) -> thread::JoinHandle<Result<(TcpStream, u32, u32, u64, [f32; 3]), String>> {
    thread::spawn(move || {
        let mut stream = TcpStream::connect_timeout(&addr, DEFAULT_IO_TIMEOUT)
            .map_err(|e| format!("client connect failed: {e}"))?;
        configure_blocking_stream(&stream).map_err(|e| e.to_string())?;
        write_wire_frame(
            &mut stream,
            &ClientWireMessage::Join {
                userid,
                display_name,
                prefab,
            },
        )
        .map_err(|e| e.to_string())?;
        match read_wire_frame::<ServerWireMessage>(&mut stream).map_err(|e| e.to_string())? {
            ServerWireMessage::Welcome {
                client_id,
                player_guid,
                generation,
                initial_pos,
                ..
            } => Ok((stream, client_id, player_guid, generation, initial_pos)),
            other => Err(format!("expected Welcome, got {other:?}")),
        }
    })
}

fn spawn_client_attach_migrated(
    addr: SocketAddr,
    userid: String,
    display_name: String,
    expected_guid: u32,
    generation: u64,
    reservation_token: u64,
) -> thread::JoinHandle<Result<(TcpStream, u32, String, u32, u64, [f32; 3]), String>> {
    thread::spawn(move || {
        let mut stream = TcpStream::connect_timeout(&addr, DEFAULT_IO_TIMEOUT)
            .map_err(|e| format!("migrated client connect failed: {e}"))?;
        configure_blocking_stream(&stream).map_err(|e| e.to_string())?;
        write_wire_frame(
            &mut stream,
            &ClientWireMessage::AttachMigrated {
                userid,
                display_name,
                expected_guid,
                generation,
                reservation_token,
            },
        )
        .map_err(|e| e.to_string())?;
        match read_wire_frame::<ServerWireMessage>(&mut stream).map_err(|e| e.to_string())? {
            ServerWireMessage::Welcome {
                client_id,
                shard_id,
                player_guid,
                generation,
                initial_pos,
                ..
            } => Ok((stream, client_id, shard_id, player_guid, generation, initial_pos)),
            other => Err(format!("expected Welcome on AttachMigrated, got {other:?}")),
        }
    })
}

fn assert_vitals_close(label: &str, before: f64, after: f64, tol: f64) -> Result<(), LuaError> {
    if !before.is_finite() || !after.is_finite() || (before - after).abs() > tol {
        return Err(LuaError::Runtime(format!(
            "{label} mismatch across migration: before={before:.4}, after={after:.4}, tol={tol:.4}"
        )));
    }
    Ok(())
}

/// Runs the full M4.5 Phase A multi-client `TheNet` sync + 2PC seamless
/// Forest <-> Caves (with strict `RedirectToShard`, Caves movement, AOI cull
/// verification, and empty `pending_redirects` check) <-> Forest E2E.
pub fn run_hybrid_mp_e2e(vfs: Arc<VirtualFs>, seed: u32) -> Result<HybridMpE2EReport, LuaError> {
    let total_start = Instant::now();

    let forest_wg = WorldGenConfig::forest(seed);
    let forest_cfg = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: format!("M45_MP_{seed}"),
        world_save_lua: "m45_forest.lua".to_string(),
        world_name: "M45-Forest-Master".to_string(),
        seed,
    };
    let mut forest = HybridShardNode::boot_from_worldgen(Arc::clone(&vfs), &forest_wg, &forest_cfg)?;
    let forest_boot_ents = forest.live_entity_count()?;
    eprintln!(
        "[m45-mp] forest booted: live_ents={forest_boot_ents} ({:.1}ms)",
        total_start.elapsed().as_secs_f64() * 1000.0
    );

    let forest_client_addr = forest
        .client_addr()
        .map_err(|e| LuaError::Runtime(format!("forest client_addr failed: {e}")))?;

    let c1_join = spawn_client_join(
        forest_client_addr,
        "KU_client_1".to_string(),
        "Wilson".to_string(),
        "wilson".to_string(),
    );
    let (c1_id, wilson_guid) = forest.accept_and_join_client()?;
    let (mut c1_stream, c1_ack_id, c1_guid, _, c1_pos0) = c1_join
        .join()
        .map_err(|_| LuaError::Runtime("c1 join thread panicked".to_string()))?
        .map_err(LuaError::Runtime)?;
    assert_eq!(c1_id, c1_ack_id);
    assert_eq!(wilson_guid, c1_guid);

    let c2_join = spawn_client_join(
        forest_client_addr,
        "KU_client_2".to_string(),
        "Willow".to_string(),
        "willow".to_string(),
    );
    let (c2_id, willow_guid) = forest.accept_and_join_client()?;
    let (mut c2_stream, c2_ack_id, c2_guid, _, c2_pos0) = c2_join
        .join()
        .map_err(|_| LuaError::Runtime("c2 join thread panicked".to_string()))?
        .map_err(LuaError::Runtime)?;
    assert_eq!(c2_id, c2_ack_id);
    assert_eq!(willow_guid, c2_guid);

    let sync_ticks = 15u64;
    let mut last_c1_players = Vec::new();
    let mut last_c2_players = Vec::new();
    let mut last_c1_frame_ents: HashSet<u32> = HashSet::new();
    let mut last_c2_frame_ents: HashSet<u32> = HashSet::new();
    for seq in 1..=sync_ticks {
        write_wire_frame(
            &mut c1_stream,
            &ClientWireMessage::Move {
                client_id: c1_id,
                seq,
                dx: 0.25,
                dz: 0.10,
            },
        )?;
        write_wire_frame(
            &mut c2_stream,
            &ClientWireMessage::Move {
                client_id: c2_id,
                seq,
                dx: -0.20,
                dz: 0.15,
            },
        )?;
        forest.process_client_rpcs(&[c1_id, c2_id])?;
        let _ = forest.host.step_one_tick()?;
        forest.broadcast_frame()?;

        match read_wire_frame::<ServerWireMessage>(&mut c1_stream)? {
            ServerWireMessage::FrameBroadcast { frame, players, .. } => {
                last_c1_frame_ents = frame.entities.iter().map(|e| e.guid).collect();
                last_c1_players = players;
            }
            other => {
                return Err(LuaError::Runtime(format!(
                    "c1 expected FrameBroadcast, got {other:?}"
                )));
            }
        }
        match read_wire_frame::<ServerWireMessage>(&mut c2_stream)? {
            ServerWireMessage::FrameBroadcast { frame, players, .. } => {
                last_c2_frame_ents = frame.entities.iter().map(|e| e.guid).collect();
                last_c2_players = players;
            }
            other => {
                return Err(LuaError::Runtime(format!(
                    "c2 expected FrameBroadcast, got {other:?}"
                )));
            }
        }
    }

    let c1_sees_c1 = last_c1_players
        .iter()
        .find(|p| p.userid == "KU_client_1")
        .ok_or_else(|| LuaError::Runtime("c1 missing self in broadcast".to_string()))?;
    let client1_saw_client2 = last_c1_players
        .iter()
        .any(|p| p.userid == "KU_client_2" && p.prefab == "willow");
    let client2_saw_client1 = last_c2_players
        .iter()
        .any(|p| p.userid == "KU_client_1" && p.prefab == "wilson");
    let c2_sees_c2 = last_c2_players
        .iter()
        .find(|p| p.userid == "KU_client_2")
        .ok_or_else(|| LuaError::Runtime("c2 missing self in broadcast".to_string()))?;

    let client1_moved_distance = ((c1_sees_c1.pos[0] - c1_pos0[0]).powi(2)
        + (c1_sees_c1.pos[2] - c1_pos0[2]).powi(2))
    .sqrt();
    let client2_moved_distance = ((c2_sees_c2.pos[0] - c2_pos0[0]).powi(2)
        + (c2_sees_c2.pos[2] - c2_pos0[2]).powi(2))
    .sqrt();
    let client1_saw_client2_in_frame_ents = last_c1_frame_ents.contains(&willow_guid);
    let client2_saw_client1_in_frame_ents = last_c2_frame_ents.contains(&wilson_guid);
    // P2-04: enforce BOTH roster AND frame.entities mutual visibility!
    if !client1_saw_client2
        || !client2_saw_client1
        || !client1_saw_client2_in_frame_ents
        || !client2_saw_client1_in_frame_ents
    {
        return Err(LuaError::Runtime(format!(
            "cross-client visibility parity failed: roster=({client1_saw_client2},{client2_saw_client1}) frame=({client1_saw_client2_in_frame_ents},{client2_saw_client1_in_frame_ents})"
        )));
    }
    if client1_moved_distance < 1.0 || client2_moved_distance < 1.0 {
        return Err(LuaError::Runtime(format!(
            "expected players to move >1.0u, got wilson={client1_moved_distance:.3}, willow={client2_moved_distance:.3}"
        )));
    }
    eprintln!(
        "[m45-mp] 2-client sync ok ({:.1}ms): wilson_moved={client1_moved_distance:.2} willow_moved={client2_moved_distance:.2}",
        total_start.elapsed().as_secs_f64() * 1000.0
    );

    let crafted_axe: bool = forest
        .host
        .runtime()
        .lua()
        .load(
            r#"
            local guid = ...
            local p = Ents[guid]
            assert(p ~= nil and p.components.inventory ~= nil and p.components.builder ~= nil)
            local twigs = SpawnPrefab("twigs")
            local flint = SpawnPrefab("flint")
            p.components.inventory:GiveItem(twigs)
            p.components.inventory:GiveItem(flint)
            if p.components.builder:CanBuild("axe") then
                p.components.builder:DoBuild("axe")
            end
            local eq = p.components.inventory:GetEquippedItem(EQUIPSLOTS.HANDS)
            return p.components.inventory:Has("axe", 1) == true or (eq ~= nil and eq.prefab == "axe")
            "#,
        )
        .call(wilson_guid as i64)?;
    if !crafted_axe {
        return Err(LuaError::Runtime(
            "Wilson failed to craft real axe before migration".to_string(),
        ));
    }

    let mut caves_opt = None;
    let mut last_caves_err = None;
    for attempt in 0..3u32 {
        let attempt_seed = seed.wrapping_add(attempt.wrapping_mul(1009));
        let caves_wg = WorldGenConfig::caves(attempt_seed);
        let caves_cfg = DedicatedServerConfig {
            shard_kind: ShardKind::Caves,
            shard_id: "2".to_string(),
            session_id: format!("M45_MP_{seed}"),
            world_save_lua: "m45_caves.lua".to_string(),
            world_name: "M45-Caves-Secondary".to_string(),
            seed: attempt_seed,
        };
        match HybridShardNode::boot_from_worldgen(Arc::clone(&vfs), &caves_wg, &caves_cfg) {
            Ok(node) => {
                caves_opt = Some(node);
                break;
            }
            Err(err)
                if err.to_string().contains("worldgen_main.lua returned nil") && attempt < 2 =>
            {
                eprintln!(
                    "[m45-mp] caves worldgen attempt {}/3 failed (RNG retry): seed={attempt_seed}",
                    attempt + 1
                );
                last_caves_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }
    let mut caves = match caves_opt {
        Some(node) => node,
        None => {
            return Err(last_caves_err.unwrap_or_else(|| {
                LuaError::Runtime("caves worldgen failed after 3 retries".to_string())
            }));
        }
    };
    let caves_boot_ents = caves.live_entity_count()?;
    eprintln!(
        "[m45-mp] caves booted: live_ents={caves_boot_ents} ({:.1}ms)",
        total_start.elapsed().as_secs_f64() * 1000.0
    );

    let caves_client_addr = caves
        .client_addr()
        .map_err(|e| LuaError::Runtime(format!("caves client_addr failed: {e}")))?;

    // Leg 1: 2PC Forest -> Caves.
    let forest_to_caves =
        migrate_player_over_shard_link(&mut forest, &mut caves, 1, wilson_guid, "KU_client_1", 1)?;
    if forest_to_caves.src_ghost_present
        || !forest_to_caves.has_axe_after
        || forest_to_caves.inventory_before != forest_to_caves.inventory_after
    {
        return Err(LuaError::Runtime(
            "Leg 1 Forest->Caves post-condition failed".to_string(),
        ));
    }
    if !matches!(
        forest.ownership_phase("KU_client_1"),
        Some(OwnershipPhase::MigratedAway { ref target_shard_id, transfer_id: 1, .. }) if target_shard_id == "2"
    ) {
        return Err(LuaError::Runtime(
            "Forest must fence Wilson as MigratedAway after commit".to_string(),
        ));
    }

    let _ = forest.redirect_and_detach_client(
        c1_id,
        &caves.shard_id,
        caves_client_addr,
        1,
        forest_to_caves.dst_guid_after,
        forest_to_caves.ownership_generation,
        forest_to_caves.reservation_token,
    )?;
    let (r1_addr, r1_guid, r1_gen, r1_tok, r1_shard) =
        match read_wire_frame::<ServerWireMessage>(&mut c1_stream)? {
            ServerWireMessage::RedirectToShard {
                to_shard_id,
                target_addr,
                transfer_id,
                new_guid,
                generation,
                reservation_token,
            } => {
                if transfer_id != 1
                    || to_shard_id != "2"
                    || new_guid != forest_to_caves.dst_guid_after
                    || generation != forest_to_caves.ownership_generation
                    || reservation_token != forest_to_caves.reservation_token
                {
                    return Err(LuaError::Runtime("invalid RedirectToShard F->C fields".to_string()));
                }
                let addr: SocketAddr = target_addr
                    .parse()
                    .map_err(|e| LuaError::Runtime(format!("bad redirect addr F->C: {e}")))?;
                (addr, new_guid, generation, reservation_token, to_shard_id)
            }
            other => {
                return Err(LuaError::Runtime(format!(
                    "c1 expected RedirectToShard F->C, got {other:?}"
                )));
            }
        };
    drop(c1_stream);

    let caves_c1_join = spawn_client_attach_migrated(
        r1_addr,
        "KU_client_1".to_string(),
        "Wilson".to_string(),
        r1_guid,
        r1_gen,
        r1_tok,
    );
    let (caves_c1_id, caves_wilson_guid) = caves.accept_and_join_client()?;
    let (
        mut caves_c1_stream,
        caves_welcome_cid,
        caves_welcome_shard,
        caves_welcome_guid,
        caves_welcome_gen,
        caves_pos0,
    ) = caves_c1_join
        .join()
        .map_err(|_| LuaError::Runtime("caves c1 attach thread panicked".to_string()))?
        .map_err(LuaError::Runtime)?;
    if caves_welcome_cid != caves_c1_id
        || caves_welcome_shard != r1_shard
        || caves_welcome_guid != r1_guid
        || caves_welcome_gen != r1_gen
    {
        return Err(LuaError::Runtime("Caves Welcome identity mismatch".to_string()));
    }
    forest.confirm_redirect_completed(
        c1_id,
        caves.is_client_attached_for_owner("KU_client_1", r1_guid, r1_gen),
    )?;

    let willow_stayed_in_forest =
        forest.is_entity_valid(willow_guid)? && forest.has_player_userid("KU_client_2")?;
    if !willow_stayed_in_forest {
        return Err(LuaError::Runtime(
            "Willow disappeared from Forest during Wilson migration".to_string(),
        ));
    }

    let caves_ticks_executed = 15u64;
    let caves_hunger_before_ticks = forest_to_caves.hunger_after;
    let caves_sanity_before_ticks = forest_to_caves.sanity_after;
    let mut caves_wilson_received_frames = false;
    let mut last_caves_pos = caves_pos0;
    for seq in 1..=caves_ticks_executed {
        write_wire_frame(
            &mut caves_c1_stream,
            &ClientWireMessage::Move {
                client_id: caves_c1_id,
                seq,
                dx: 0.25,
                dz: 0.15,
            },
        )?;
        caves.process_client_rpcs(&[caves_c1_id])?;
        let _ = caves.host.step_one_tick()?;
        caves.broadcast_frame()?;
        match read_wire_frame::<ServerWireMessage>(&mut caves_c1_stream)? {
            ServerWireMessage::FrameBroadcast {
                shard_id,
                frame,
                players,
                ..
            } => {
                // P2-04: require Wilson's GUID explicitly inside Caves frame.entities!
                if shard_id == "2"
                    && frame.total_world_entities > 500
                    && frame.entities.iter().any(|e| e.guid == caves_wilson_guid)
                {
                    caves_wilson_received_frames = true;
                }
                if let Some(w) = players.iter().find(|p| p.userid == "KU_client_1") {
                    last_caves_pos = w.pos;
                }
            }
            other => {
                return Err(LuaError::Runtime(format!(
                    "caves c1 expected FrameBroadcast, got {other:?}"
                )));
            }
        }
    }
    let caves_wilson_moved_distance = ((last_caves_pos[0] - caves_pos0[0]).powi(2)
        + (last_caves_pos[2] - caves_pos0[2]).powi(2))
    .sqrt();
    if !caves_wilson_received_frames || caves_wilson_moved_distance < 1.0 {
        return Err(LuaError::Runtime(format!(
            "live Caves movement failed: received={caves_wilson_received_frames} moved={caves_wilson_moved_distance:.3}"
        )));
    }
    let caves_after = caves.read_player_vitals(caves_wilson_guid)?;
    let caves_hunger_after_ticks = caves_after.hunger;
    let caves_sanity_after_ticks = caves_after.sanity;

    // Leg 2: 2PC Caves -> Forest.
    let caves_to_forest = migrate_player_over_shard_link(
        &mut caves,
        &mut forest,
        2,
        caves_wilson_guid,
        "KU_client_1",
        1,
    )?;
    if caves_to_forest.src_ghost_present
        || !caves_to_forest.has_axe_after
        || caves_to_forest.inventory_before != caves_to_forest.inventory_after
    {
        return Err(LuaError::Runtime(
            "Leg 2 Caves->Forest post-condition failed".to_string(),
        ));
    }

    let _ = caves.redirect_and_detach_client(
        caves_c1_id,
        &forest.shard_id,
        forest_client_addr,
        2,
        caves_to_forest.dst_guid_after,
        caves_to_forest.ownership_generation,
        caves_to_forest.reservation_token,
    )?;
    let (r2_addr, r2_guid, r2_gen, r2_tok, r2_shard) =
        match read_wire_frame::<ServerWireMessage>(&mut caves_c1_stream)? {
            ServerWireMessage::RedirectToShard {
                to_shard_id,
                target_addr,
                transfer_id,
                new_guid,
                generation,
                reservation_token,
            } => {
                if transfer_id != 2
                    || to_shard_id != "1"
                    || new_guid != caves_to_forest.dst_guid_after
                    || generation != caves_to_forest.ownership_generation
                    || reservation_token != caves_to_forest.reservation_token
                {
                    return Err(LuaError::Runtime("invalid RedirectToShard C->F fields".to_string()));
                }
                let addr: SocketAddr = target_addr
                    .parse()
                    .map_err(|e| LuaError::Runtime(format!("bad redirect addr C->F: {e}")))?;
                (addr, new_guid, generation, reservation_token, to_shard_id)
            }
            other => {
                return Err(LuaError::Runtime(format!(
                    "c1 expected RedirectToShard C->F, got {other:?}"
                )));
            }
        };
    drop(caves_c1_stream);

    let back_join = spawn_client_attach_migrated(
        r2_addr,
        "KU_client_1".to_string(),
        "Wilson".to_string(),
        r2_guid,
        r2_gen,
        r2_tok,
    );
    let (back_c1_id, back_wilson_guid) = forest.accept_and_join_client()?;
    let (
        mut back_c1_stream,
        back_welcome_cid,
        back_welcome_shard,
        back_welcome_guid,
        back_welcome_gen,
        _,
    ) = back_join
        .join()
        .map_err(|_| LuaError::Runtime("forest return c1 attach panicked".to_string()))?
        .map_err(LuaError::Runtime)?;
    if back_welcome_cid != back_c1_id
        || back_welcome_shard != r2_shard
        || back_welcome_guid != r2_guid
        || back_welcome_gen != r2_gen
    {
        return Err(LuaError::Runtime("Forest return Welcome identity mismatch".to_string()));
    }
    caves.confirm_redirect_completed(
        caves_c1_id,
        forest.is_client_attached_for_owner("KU_client_1", r2_guid, r2_gen),
    )?;
    assert_eq!(back_wilson_guid, caves_to_forest.dst_guid_after);
    if forest.pending_redirect_count() != 0 || caves.pending_redirect_count() != 0 {
        return Err(LuaError::Runtime(
            "pending_redirects must be empty after both redirects confirm".to_string(),
        ));
    }

    // P2-04: deterministically separate Wilson & Willow >64u so mutual far-AOI
    // exclusion is ALWAYS exercised, then bring them back within range for
    // mutual inclusion!
    let wilson_ret_pos = forest.read_player_vitals(back_wilson_guid)?.pos;
    let willow_cur_pos = forest.read_player_vitals(willow_guid)?.pos;
    let arrival_dist = ((wilson_ret_pos[0] - willow_cur_pos[0]).powi(2)
        + (wilson_ret_pos[2] - willow_cur_pos[2]).powi(2))
    .sqrt();
    if arrival_dist <= DEFAULT_MP_CULL_RADIUS {
        forest
            .host
            .runtime()
            .lua()
            .load("local g, x, z = ...; Ents[g].Transform:SetPosition(x, 0, z)")
            .call::<()>((
                willow_guid as i64,
                (wilson_ret_pos[0] + DEFAULT_MP_CULL_RADIUS + 16.0) as f64,
                wilson_ret_pos[2] as f64,
            ))?;
    }
    forest.broadcast_frame()?;
    let wilson_far_aoi_excluded = match read_wire_frame::<ServerWireMessage>(&mut back_c1_stream)? {
        ServerWireMessage::FrameBroadcast { frame, .. } => {
            !frame.entities.iter().any(|e| e.guid == willow_guid)
        }
        other => {
            return Err(LuaError::Runtime(format!(
                "expected FrameBroadcast for Wilson far AOI check, got {other:?}"
            )));
        }
    };
    let willow_far_aoi_excluded = match read_wire_frame::<ServerWireMessage>(&mut c2_stream)? {
        ServerWireMessage::FrameBroadcast { frame, .. } => !frame
            .entities
            .iter()
            .any(|e| e.guid == caves_to_forest.dst_guid_after),
        other => {
            return Err(LuaError::Runtime(format!(
                "expected FrameBroadcast for Willow far AOI check, got {other:?}"
            )));
        }
    };
    if !wilson_far_aoi_excluded || !willow_far_aoi_excluded {
        return Err(LuaError::Runtime(format!(
            "mutual far-AOI cull violated: wilson_excl={wilson_far_aoi_excluded} willow_excl={willow_far_aoi_excluded}"
        )));
    }
    forest
        .host
        .runtime()
        .lua()
        .load("local g, x, z = ...; Ents[g].Transform:SetPosition(x + 3.0, 0, z)")
        .call::<()>((
            willow_guid as i64,
            wilson_ret_pos[0] as f64,
            wilson_ret_pos[2] as f64,
        ))?;

    forest.broadcast_frame()?;
    let willow_returned_in_wilson_frame_ents =
        match read_wire_frame::<ServerWireMessage>(&mut back_c1_stream)? {
            ServerWireMessage::FrameBroadcast { frame, .. } => {
                frame.entities.iter().any(|e| e.guid == willow_guid)
            }
            other => {
                return Err(LuaError::Runtime(format!(
                    "expected final FrameBroadcast for Wilson, got {other:?}"
                )));
            }
        };
    let (wilson_returned_visible_to_willow, wilson_returned_in_willow_frame_ents) =
        match read_wire_frame::<ServerWireMessage>(&mut c2_stream)? {
            ServerWireMessage::FrameBroadcast { frame, players, .. } => (
                players
                    .iter()
                    .any(|p| p.userid == "KU_client_1" && p.guid == caves_to_forest.dst_guid_after),
                frame
                    .entities
                    .iter()
                    .any(|e| e.guid == caves_to_forest.dst_guid_after),
            ),
            other => {
                return Err(LuaError::Runtime(format!(
                    "expected final FrameBroadcast for Willow, got {other:?}"
                )));
            }
        };
    if !wilson_returned_visible_to_willow
        || !wilson_returned_in_willow_frame_ents
        || !willow_returned_in_wilson_frame_ents
    {
        return Err(LuaError::Runtime(format!(
            "mutual return visibility failed: roster={wilson_returned_visible_to_willow} willow_sees_wilson={wilson_returned_in_willow_frame_ents} wilson_sees_willow={willow_returned_in_wilson_frame_ents}"
        )));
    }

    Ok(HybridMpE2EReport {
        seed,
        forest_shard_id: forest.shard_id,
        caves_shard_id: caves.shard_id,
        forest_boot_ents,
        caves_boot_ents,
        sync_ticks,
        client_count: 2,
        client1_saw_client2,
        client2_saw_client1,
        client1_moved_distance,
        client2_moved_distance,
        client1_saw_client2_in_frame_ents,
        client2_saw_client1_in_frame_ents,
        willow_stayed_in_forest,
        caves_ticks_executed,
        caves_wilson_moved_distance,
        caves_wilson_received_frames,
        caves_hunger_before_ticks,
        caves_hunger_after_ticks,
        caves_sanity_before_ticks,
        caves_sanity_after_ticks,
        wilson_returned_visible_to_willow,
        wilson_returned_in_willow_frame_ents,
        wilson_far_aoi_excluded,
        willow_far_aoi_excluded,
        forest_to_caves,
        caves_to_forest,
        total_elapsed_ms: total_start.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Per-radius statistics inside [`SpatialBenchReport`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpatialRadiusBucket {
    pub radius: f32,
    pub queries: usize,
    pub total_hits: usize,
    pub grid_mean_us: f64,
    pub brute_mean_us: f64,
    pub speedup_x: f64,
}

/// Timing percentiles in microseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LatencyStatsUs {
    pub mean_us: f64,
    pub p50_us: f64,
    pub p95_us: f64,
    pub p99_us: f64,
    pub total_ms: f64,
}

/// Report emitted by [`run_spatial_benchmark`] and `--hybrid-bench-spatial`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpatialBenchReport {
    pub seed: u32,
    pub live_entities: usize,
    pub query_count: usize,
    pub chunk_size: usize,
    pub exact_guid_mismatches: usize,
    pub exact_parity_pct: f64,
    pub total_hits: usize,
    pub grid_us: LatencyStatsUs,
    pub brute_us: LatencyStatsUs,
    pub speedup_x: f64,
    pub radius_buckets: Vec<SpatialRadiusBucket>,
}

struct SpatialQuerySpec {
    cx: f32,
    cy: f32,
    cz: f32,
    radius: f32,
    must: Vec<String>,
    cant: Vec<String>,
    oneof: Vec<String>,
}

struct SplitMix64(u64);
impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_usize(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }
}

/// Exact O(N) brute-force linear scan matching [`EntityStore::find_entities_3d`].
pub fn find_entities_3d_brute(
    store: &EntityStore,
    cx: f32,
    cy: f32,
    cz: f32,
    radius: f32,
    must_tags: &[String],
    cant_tags: &[String],
    one_of_tags: &[String],
) -> Vec<u32> {
    if !cx.is_finite() || !cy.is_finite() || !cz.is_finite() || !radius.is_finite() || radius < 0.0
    {
        return Vec::new();
    }
    let must_norm: Vec<String> = must_tags.iter().map(|t| normalize_tag(t)).collect();
    let cant_norm: Vec<String> = cant_tags.iter().map(|t| normalize_tag(t)).collect();
    let oneof_norm: Vec<String> = one_of_tags.iter().map(|t| normalize_tag(t)).collect();
    let allow_inlimbo_tag = must_norm.iter().any(|t| t == "inlimbo");
    let r_sq = (radius as f64) * (radius as f64);

    let mut hits: Vec<(f64, u32)> = Vec::new();
    for rec in store.iter_live() {
        if rec.in_limbo
            || rec.transform.is_none()
            || (!allow_inlimbo_tag && rec.tags.contains("inlimbo"))
        {
            continue;
        }
        if !must_norm.iter().all(|t| rec.tags.contains(t)) {
            continue;
        }
        if cant_norm.iter().any(|t| rec.tags.contains(t)) {
            continue;
        }
        if !oneof_norm.is_empty() && !oneof_norm.iter().any(|t| rec.tags.contains(t)) {
            continue;
        }
        let [wx, wy, wz] = if rec.parent.is_some() {
            store.get_world_position(rec.guid)
        } else {
            rec.transform.as_ref().map(|t| t.pos).unwrap_or([0.0; 3])
        };
        let dx = (wx as f64) - (cx as f64);
        let dy = (wy as f64) - (cy as f64);
        let dz = (wz as f64) - (cz as f64);
        let d_sq = dx * dx + dy * dy + dz * dz;
        if d_sq <= r_sq {
            hits.push((d_sq, rec.guid));
        }
    }
    hits.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    hits.into_iter().map(|(_, g)| g).collect()
}

fn summarize_us(samples: &mut [f64]) -> LatencyStatsUs {
    if samples.is_empty() {
        return LatencyStatsUs {
            mean_us: 0.0,
            p50_us: 0.0,
            p95_us: 0.0,
            p99_us: 0.0,
            total_ms: 0.0,
        };
    }
    let total_us: f64 = samples.iter().sum();
    let mean_us = total_us / (samples.len() as f64);
    samples.sort_by(|a, b| a.total_cmp(b));
    let pick = |q: f64| -> f64 {
        let idx = (((samples.len() - 1) as f64) * q).round() as usize;
        samples[idx.min(samples.len() - 1)]
    };
    LatencyStatsUs {
        mean_us,
        p50_us: pick(0.50),
        p95_us: pick(0.95),
        p99_us: pick(0.99),
        total_ms: total_us / 1000.0,
    }
}

/// Runs an alternating A/B benchmark comparing [`EntityStore::find_entities_3d`]
/// against exact O(N) brute-force linear scan across live entities.
pub fn run_spatial_benchmark_on_store(
    store: &mut EntityStore,
    seed: u32,
    query_count: usize,
) -> Result<SpatialBenchReport, LuaError> {
    if query_count == 0 {
        return Err(LuaError::Runtime("query_count must be > 0".to_string()));
    }
    store.sync_spatial_grid();
    let live_entities = store.live_count();

    let mut anchors: Vec<[f32; 3]> = Vec::new();
    for rec in store.iter_live() {
        if !rec.in_limbo && rec.transform.is_some() {
            let pos = if rec.parent.is_some() {
                store.get_world_position(rec.guid)
            } else {
                rec.transform.as_ref().map(|t| t.pos).unwrap_or([0.0; 3])
            };
            if pos[0].is_finite() && pos[1].is_finite() && pos[2].is_finite() {
                anchors.push(pos);
            }
        }
    }
    if anchors.is_empty() {
        return Err(LuaError::Runtime(
            "cannot benchmark spatial queries on empty EntityStore".to_string(),
        ));
    }

    let radii = [4.0f32, 8.0, 16.0, 32.0];
    let filter_presets: [(&[&str], &[&str], &[&str]); 7] = [
        (&[], &["FX", "NOCLICK", "INLIMBO"], &[]),
        (&["tree"], &[], &[]),
        (
            &[],
            &["INLIMBO"],
            &["pickable", "CHOP_workable", "MINE_workable"],
        ),
        (&["_inventoryitem"], &["INLIMBO", "fire"], &[]),
        (&[], &[], &[]),
        (&["plant"], &["INLIMBO"], &["pickable", "tree"]),
        (&["INLIMBO"], &[], &[]),
    ];

    let mut rng = SplitMix64((seed as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x4545_4245);
    let mut queries = Vec::with_capacity(query_count);
    for i in 0..query_count {
        let anchor = anchors[rng.next_usize(anchors.len())];
        let radius = radii[i % radii.len()];
        let (must, cant, oneof) = filter_presets[i % filter_presets.len()];
        queries.push(SpatialQuerySpec {
            cx: anchor[0],
            cy: anchor[1],
            cz: anchor[2],
            radius,
            must: must.iter().map(|s| (*s).to_string()).collect(),
            cant: cant.iter().map(|s| (*s).to_string()).collect(),
            oneof: oneof.iter().map(|s| (*s).to_string()).collect(),
        });
    }

    let warmup = query_count.min(64);
    for q in &queries[..warmup] {
        let g = store.find_entities_3d(q.cx, q.cy, q.cz, q.radius, &q.must, &q.cant, &q.oneof);
        let b =
            find_entities_3d_brute(store, q.cx, q.cy, q.cz, q.radius, &q.must, &q.cant, &q.oneof);
        if g != b {
            return Err(LuaError::Runtime(format!(
                "spatial parity mismatch during warmup at r={}: grid={} brute={}",
                q.radius,
                g.len(),
                b.len()
            )));
        }
        black_box((g, b));
    }

    let chunk_size = 50usize;
    let mut grid_samples = vec![0.0f64; query_count];
    let mut brute_samples = vec![0.0f64; query_count];
    let mut bucket_hits = [0usize; 4];
    let mut bucket_count = [0usize; 4];
    let mut bucket_grid_us = [0.0f64; 4];
    let mut bucket_brute_us = [0.0f64; 4];
    let mut mismatches = 0usize;
    let mut total_hits = 0usize;

    for (chunk_idx, start) in (0..query_count).step_by(chunk_size).enumerate() {
        let end = (start + chunk_size).min(query_count);
        let grid_first = chunk_idx % 2 == 0;
        let mut grid_res: Vec<Vec<u32>> = Vec::with_capacity(end - start);
        let mut brute_res: Vec<Vec<u32>> = Vec::with_capacity(end - start);

        if grid_first {
            for i in start..end {
                let q = &queries[i];
                let t0 = Instant::now();
                let res =
                    store.find_entities_3d(q.cx, q.cy, q.cz, q.radius, &q.must, &q.cant, &q.oneof);
                grid_samples[i] = t0.elapsed().as_secs_f64() * 1e6;
                grid_res.push(black_box(res));
            }
            for i in start..end {
                let q = &queries[i];
                let t0 = Instant::now();
                let res = find_entities_3d_brute(
                    store, q.cx, q.cy, q.cz, q.radius, &q.must, &q.cant, &q.oneof,
                );
                brute_samples[i] = t0.elapsed().as_secs_f64() * 1e6;
                brute_res.push(black_box(res));
            }
        } else {
            for i in start..end {
                let q = &queries[i];
                let t0 = Instant::now();
                let res = find_entities_3d_brute(
                    store, q.cx, q.cy, q.cz, q.radius, &q.must, &q.cant, &q.oneof,
                );
                brute_samples[i] = t0.elapsed().as_secs_f64() * 1e6;
                brute_res.push(black_box(res));
            }
            for i in start..end {
                let q = &queries[i];
                let t0 = Instant::now();
                let res =
                    store.find_entities_3d(q.cx, q.cy, q.cz, q.radius, &q.must, &q.cant, &q.oneof);
                grid_samples[i] = t0.elapsed().as_secs_f64() * 1e6;
                grid_res.push(black_box(res));
            }
        }

        for offset in 0..(end - start) {
            let i = start + offset;
            let bi = i % radii.len();
            if grid_res[offset] != brute_res[offset] {
                mismatches += 1;
            }
            let hits = grid_res[offset].len();
            total_hits += hits;
            bucket_hits[bi] += hits;
            bucket_count[bi] += 1;
            bucket_grid_us[bi] += grid_samples[i];
            bucket_brute_us[bi] += brute_samples[i];
        }
    }

    if mismatches > 0 {
        return Err(LuaError::Runtime(format!(
            "spatial parity check FAILED: {mismatches}/{query_count} queries mismatched"
        )));
    }

    let grid_us = summarize_us(&mut grid_samples);
    let brute_us = summarize_us(&mut brute_samples);
    let speedup_x = if grid_us.mean_us > 0.0 {
        brute_us.mean_us / grid_us.mean_us
    } else {
        0.0
    };
    let radius_buckets = radii
        .iter()
        .enumerate()
        .map(|(idx, &radius)| {
            let cnt = bucket_count[idx].max(1) as f64;
            let g_mean = bucket_grid_us[idx] / cnt;
            let b_mean = bucket_brute_us[idx] / cnt;
            SpatialRadiusBucket {
                radius,
                queries: bucket_count[idx],
                total_hits: bucket_hits[idx],
                grid_mean_us: g_mean,
                brute_mean_us: b_mean,
                speedup_x: if g_mean > 0.0 { b_mean / g_mean } else { 0.0 },
            }
        })
        .collect();

    Ok(SpatialBenchReport {
        seed,
        live_entities,
        query_count,
        chunk_size,
        exact_guid_mismatches: mismatches,
        exact_parity_pct: 100.0,
        total_hits,
        grid_us,
        brute_us,
        speedup_x,
        radius_buckets,
    })
}

/// Boots a real official Steam DST Forest world and runs
/// [`run_spatial_benchmark_on_store`].
pub fn run_spatial_benchmark(
    vfs: Arc<VirtualFs>,
    seed: u32,
    query_count: usize,
) -> Result<SpatialBenchReport, LuaError> {
    let wg_cfg = WorldGenConfig::forest(seed);
    let srv_cfg = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: format!("M45_BENCH_{seed}"),
        world_save_lua: "m45_bench_forest.lua".to_string(),
        world_name: "M45-Spatial-Bench".to_string(),
        seed,
    };
    let host = OfficialSimHost::boot_from_worldgen(vfs, &wg_cfg, &srv_cfg)?;
    let mut store = lock_entities(&host.bridge().entities)?;
    run_spatial_benchmark_on_store(&mut store, seed, query_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_preempts_offset_zero_and_preserves_partial_write_framing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(addr).unwrap();
        let (mut server, _) = accept_with_timeout(&listener, Duration::from_secs(2)).unwrap();
        configure_nonblocking_stream(&server).unwrap();

        // Case 1 (offset == 0): redirect preempts an ordinary queued active_out frame!
        let mut io = NonBlockingFrameState::new();
        let ord = encode_frame_bytes(&ServerWireMessage::Error {
            message: "ordinary".to_string(),
        })
        .unwrap();
        let redir = encode_frame_bytes(&ServerWireMessage::RedirectToShard {
            to_shard_id: "2".to_string(),
            target_addr: addr.to_string(),
            transfer_id: 7,
            new_guid: 99,
            generation: 1,
            reservation_token: 42,
        })
        .unwrap();
        io.active_out = Some((ord, 0, OutFrameKind::Data));
        io.set_redirect_frame(redir);
        assert!(io.flush(&mut server, Instant::now() + Duration::from_secs(1)).unwrap());
        assert!(io.redirect_frame_flushed());
        assert!(matches!(
            read_wire_frame::<ServerWireMessage>(&mut client).unwrap(),
            ServerWireMessage::RedirectToShard { transfer_id: 7, .. }
        ));
        assert!(matches!(
            read_wire_frame::<ServerWireMessage>(&mut client).unwrap(),
            ServerWireMessage::Error { message } if message == "ordinary"
        ));

        // Case 2 (offset > 0): partially written ordinary frame finishes BEFORE redirect!
        let ord2 = encode_frame_bytes(&ServerWireMessage::Error {
            message: "partial_first".to_string(),
        })
        .unwrap();
        let split = 2usize;
        server.write_all(&ord2[..split]).unwrap();
        io.active_out = Some((ord2, split, OutFrameKind::Data));
        let redir2 = encode_frame_bytes(&ServerWireMessage::RedirectToShard {
            to_shard_id: "2".to_string(),
            target_addr: addr.to_string(),
            transfer_id: 8,
            new_guid: 100,
            generation: 2,
            reservation_token: 43,
        })
        .unwrap();
        io.set_redirect_frame(redir2);
        assert!(io.flush(&mut server, Instant::now() + Duration::from_secs(1)).unwrap());
        assert!(io.redirect_frame_flushed());
        assert!(matches!(
            read_wire_frame::<ServerWireMessage>(&mut client).unwrap(),
            ServerWireMessage::Error { message } if message == "partial_first"
        ));
        assert!(matches!(
            read_wire_frame::<ServerWireMessage>(&mut client).unwrap(),
            ServerWireMessage::RedirectToShard { transfer_id: 8, .. }
        ));
    }
}
