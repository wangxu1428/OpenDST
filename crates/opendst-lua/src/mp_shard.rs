// License: LicenseRef-Freeware-Non-Commercial
//! Stage M4.5 Phase A: Multi-client `TheNet`/`TheShard` non-blocking loopback
//! synchronization, true 2PC seamless Forest <-> Caves shard migration with
//! lost-ACK reconciliation & recursive `irreplaceable` container handling,
//! and real O(1) `FlatSpatialGrid` vs O(N) linear scan spatial benchmark.
//!
//! Strictly per-world / per-cluster isolated (zero process-global statics).
//! All wire frames are length-prefixed UTF-8 JSON capped at [`MAX_FRAME_BYTES`]
//! (4 MiB) with explicit deadlines and bounded per-client queues.

use std::collections::{HashMap, HashSet, VecDeque};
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

/// Maximum allowed player movement delta per single client Move RPC (world units).
const MAX_MOVE_STEP: f32 = 4.0;

/// Per-tick I/O budget when flushing non-blocking client broadcast queues.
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

/// Deterministic 128-bit digest (dual independent FNV-1a lanes + length mix)
/// binding migration transfer identity to immutable payload contents.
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

/// Writes a length-prefixed JSON wire frame with strict `MAX_FRAME_BYTES` cap.
pub fn write_wire_frame<T: Serialize>(stream: &mut TcpStream, msg: &T) -> Result<(), LuaError> {
    let framed = encode_frame_bytes(msg)?;
    stream
        .write_all(&framed)
        .map_err(|e| LuaError::Runtime(format!("wire write error: {e}")))?;
    stream
        .flush()
        .map_err(|e| LuaError::Runtime(format!("wire flush error: {e}")))?;
    Ok(())
}

/// Reads a length-prefixed JSON wire frame with strict `MAX_FRAME_BYTES` cap.
pub fn read_wire_frame<T: for<'de> Deserialize<'de>>(
    stream: &mut TcpStream,
) -> Result<T, LuaError> {
    let mut len_bytes = [0u8; 4];
    stream
        .read_exact(&mut len_bytes)
        .map_err(|e| LuaError::Runtime(format!("wire read len error: {e}")))?;
    let len = u32::from_le_bytes(len_bytes) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(LuaError::Runtime(format!(
            "invalid wire frame length {len} (max {MAX_FRAME_BYTES})"
        )));
    }
    let mut buf = vec![0u8; len];
    stream
        .read_exact(&mut buf)
        .map_err(|e| LuaError::Runtime(format!("wire read body error: {e}")))?;
    serde_json::from_slice(&buf)
        .map_err(|e| LuaError::Runtime(format!("wire deserialize error: {e}")))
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

/// Canonical cross-shard inventory parity key preserving recursive container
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
    Committed,
    Aborted,
    Rejected,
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
    pub transfer_id: u64,
    pub userid: String,
    pub payload_hash: String,
    pub ownership_generation: u64,
    pub state: TransferState,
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

/// Ownership lifecycle state enforcing unique single active owner per `userid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnershipPhase {
    Joining,
    Active,
    PendingIn,
    PendingOut,
    PendingRedirect,
    Retired,
}

#[derive(Debug, Clone)]
struct OwnershipRecord {
    guid: u32,
    generation: u64,
    phase: OwnershipPhase,
    reservation_token: Option<u64>,
}

#[derive(Debug, Clone)]
struct DetachedIrreplaceable {
    owner_guid: u32,
    container_kind: String,
    slot_key: TypedSlotKey,
    guid: u32,
    prefab: String,
    restored: bool,
    dropped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutboundJournalState {
    Preparing,
    Prepared,
    CommitUncertain,
    Committing,
    RollingBack,
}

struct PendingOutboundJournal {
    userid: String,
    guid: u32,
    generation: u64,
    payload_hash: String,
    detached_items: Vec<DetachedIrreplaceable>,
    state: OutboundJournalState,
    despawned: bool,
}

struct InboundTransferRecord {
    userid: String,
    payload_hash: String,
    generation: u64,
    spawned_new_guids: Vec<u32>,
    prev_clients: Vec<ConnectedClient>,
    prev_in_world: bool,
    prev_all_players_guids: HashSet<u32>,
    state: TransferState,
    ack: MigrateAck,
}

/// Pending client handoff record preserved until destination confirms attach.
#[derive(Debug, Clone)]
pub struct PendingRedirectRecord {
    pub client_id: u32,
    pub userid: String,
    pub transfer_id: u64,
    pub to_shard_id: String,
    pub target_addr: SocketAddr,
    pub new_guid: u32,
    pub generation: u64,
    pub reservation_token: u64,
}

struct NonBlockingFrameState {
    in_len_buf: [u8; 4],
    in_len_pos: usize,
    in_body_buf: Vec<u8>,
    in_body_pos: usize,
    out_queue: VecDeque<Vec<u8>>,
    out_pos: usize,
}

impl NonBlockingFrameState {
    fn new() -> Self {
        Self {
            in_len_buf: [0u8; 4],
            in_len_pos: 0,
            in_body_buf: Vec::new(),
            in_body_pos: 0,
            out_queue: VecDeque::new(),
            out_pos: 0,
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

    fn flush(&mut self, stream: &mut TcpStream, deadline: Instant) -> Result<bool, LuaError> {
        while let Some(front) = self.out_queue.front() {
            if Instant::now() >= deadline {
                return Ok(false);
            }
            match stream.write(&front[self.out_pos..]) {
                Ok(0) => {
                    return Err(LuaError::Runtime("client socket closed on write".to_string()));
                }
                Ok(n) => {
                    self.out_pos += n;
                    if self.out_pos >= front.len() {
                        self.out_queue.pop_front();
                        self.out_pos = 0;
                    }
                }
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                    return Ok(false);
                }
                Err(e) => {
                    return Err(LuaError::Runtime(format!("client write error: {e}")));
                }
            }
        }
        Ok(true)
    }

    fn try_read<T: for<'de> Deserialize<'de>>(
        &mut self,
        stream: &mut TcpStream,
    ) -> Result<Option<T>, LuaError> {
        loop {
            if self.in_len_pos < 4 {
                match stream.read(&mut self.in_len_buf[self.in_len_pos..]) {
                    Ok(0) => {
                        return Err(LuaError::Runtime("client socket EOF".to_string()));
                    }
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

/// Authoritative shard node wrapping one isolated [`OfficialSimHost`], a
/// client-facing TCP listener, an inter-shard 2PC migration TCP listener,
/// ownership registry, and recoverable transaction journals.
pub struct HybridShardNode {
    pub host: OfficialSimHost,
    pub shard_id: String,
    pub is_master: bool,
    client_listener: TcpListener,
    shard_listener: TcpListener,
    next_client_id: u32,
    next_generation: u64,
    next_reservation_token: u64,
    clients: HashMap<u32, ConnectedClientConn>,
    ownership: HashMap<String, OwnershipRecord>,
    inbound_transfers: HashMap<(String, u64), InboundTransferRecord>,
    pending_outbound: HashMap<u64, PendingOutboundJournal>,
    pending_redirects: HashMap<u32, PendingRedirectRecord>,
    /// Optional test fault injection: simulate dropping the `Commit` ACK after
    /// destination promotes `PendingIn -> Active`.
    simulate_lost_commit_ack: bool,
    /// Optional test fault injection: force a Lua error in destination staging
    /// AFTER `SpawnSaveRecord()` runs.
    inject_dst_post_spawn_error: bool,
    /// Optional test fault injection: force an error in `prepare_outbound_migration`
    /// AFTER detaching `irreplaceable` items.
    inject_outbound_after_detach_error: bool,
    /// Optional test fault injection: force an error in `accept_and_join_client`
    /// AFTER spawning the player entity.
    inject_join_after_spawn_error: bool,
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
            clients: HashMap::new(),
            ownership: HashMap::new(),
            inbound_transfers: HashMap::new(),
            pending_outbound: HashMap::new(),
            pending_redirects: HashMap::new(),
            simulate_lost_commit_ack: false,
            inject_dst_post_spawn_error: false,
            inject_outbound_after_detach_error: false,
            inject_join_after_spawn_error: false,
        })
    }

    pub fn set_simulate_lost_commit_ack(&mut self, enable: bool) {
        self.simulate_lost_commit_ack = enable;
    }

    pub fn set_inject_dst_post_spawn_error(&mut self, enable: bool) {
        self.inject_dst_post_spawn_error = enable;
    }

    pub fn set_inject_outbound_after_detach_error(&mut self, enable: bool) {
        self.inject_outbound_after_detach_error = enable;
    }

    pub fn set_inject_join_after_spawn_error(&mut self, enable: bool) {
        self.inject_join_after_spawn_error = enable;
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

    pub fn has_pending_outbound(&self, transfer_id: u64) -> bool {
        self.pending_outbound.contains_key(&transfer_id)
    }

    pub fn ownership_phase(&self, userid: &str) -> Option<OwnershipPhase> {
        self.ownership.get(userid).map(|r| r.phase)
    }

    pub fn ownership_generation(&self, userid: &str) -> Option<u64> {
        self.ownership.get(userid).map(|r| r.generation)
    }

    /// Registers a directly-spawned player (used by tests / local host setup)
    /// into the ownership table if not already active.
    pub fn register_active_owner(&mut self, userid: &str, guid: u32) -> Result<u64, LuaError> {
        if let Some(rec) = self.ownership.get(userid) {
            if rec.phase != OwnershipPhase::Retired {
                return Err(LuaError::Runtime(format!(
                    "userid '{userid}' already has live ownership ({:?})",
                    rec.phase
                )));
            }
        }
        let gen = self.alloc_generation();
        self.ownership.insert(
            userid.to_string(),
            OwnershipRecord {
                guid,
                generation: gen,
                phase: OwnershipPhase::Active,
                reservation_token: None,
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

    fn rollback_new_entities_and_roster(
        &mut self,
        pre_ent_guids: &HashSet<u32>,
        pre_all_players_guids: &HashSet<u32>,
        prev_clients: Vec<ConnectedClient>,
        prev_in_world: bool,
    ) -> Result<(), LuaError> {
        let cur_guids = self.snapshot_ent_guids()?;
        let mut new_guids: Vec<u32> = cur_guids.difference(pre_ent_guids).copied().collect();
        new_guids.sort_unstable();

        let lua = self.host.runtime().lua();
        let new_tbl = lua.create_table()?;
        for (i, g) in new_guids.iter().enumerate() {
            new_tbl.raw_set(i + 1, *g as i64)?;
        }
        let keep_ap_tbl = lua.create_table()?;
        for (i, g) in pre_all_players_guids.iter().enumerate() {
            keep_ap_tbl.raw_set(i + 1, *g as i64)?;
        }

        lua.load(
            r#"
            local new_guids, keep_ap = ...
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
                    if type(e.IsValid) == "function" and e:IsValid() then
                        if type(e.Remove) == "function" then
                            pcall(e.Remove, e)
                        end
                    end
                    if Ents[g] ~= nil then
                        Ents[g] = nil
                    end
                end
            end
            "#,
        )
        .call::<()>((new_tbl, keep_ap_tbl))?;

        let mut st = self
            .host
            .bridge()
            .state
            .lock()
            .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
        st.connected_clients = prev_clients;
        st.client_in_world = prev_in_world;
        Ok(())
    }

    /// Accepts one client TCP connection (`Join` or `AttachMigrated`), enforcing
    /// unique active ownership, single-use attach reservation tokens, and full
    /// transactional rollback on any provisional join error.
    pub fn accept_and_join_client(&mut self) -> Result<(u32, u32), LuaError> {
        let (mut stream, _peer) = accept_with_timeout(&self.client_listener, DEFAULT_IO_TIMEOUT)?;
        let msg: ClientWireMessage = read_wire_frame(&mut stream)?;
        match msg {
            ClientWireMessage::Join {
                userid,
                display_name,
                prefab,
            } => {
                if let Some(rec) = self.ownership.get(&userid) {
                    if rec.phase != OwnershipPhase::Retired {
                        let err_msg = format!(
                            "duplicate active userid '{userid}' rejected (phase={:?})",
                            rec.phase
                        );
                        let _ = write_wire_frame(
                            &mut stream,
                            &ServerWireMessage::Error {
                                message: err_msg.clone(),
                            },
                        );
                        return Err(LuaError::Runtime(err_msg));
                    }
                }
                let pre_guids = self.snapshot_ent_guids()?;
                let pre_all_players = self.snapshot_all_players_guids()?;
                let (prev_clients, prev_in_world) = {
                    let st = self.host.bridge().state.lock().map_err(|_| {
                        LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string())
                    })?;
                    (st.connected_clients.clone(), st.client_in_world)
                };
                let gen = self.alloc_generation();
                self.ownership.insert(
                    userid.clone(),
                    OwnershipRecord {
                        guid: 0,
                        generation: gen,
                        phase: OwnershipPhase::Joining,
                        reservation_token: None,
                    },
                );

                let join_res = (|| -> Result<(u32, u32, [f32; 3], u64), LuaError> {
                    let player_guid = self.host.spawn_player(&prefab, &userid, &display_name)?;
                    if self.inject_join_after_spawn_error {
                        return Err(LuaError::Runtime(
                            "injected provisional join error after spawn".to_string(),
                        ));
                    }
                    let initial_pos = self.read_player_vitals(player_guid)?.pos;
                    let sim_tick = self.current_tick()?;
                    let client_id = self.next_client_id;
                    self.next_client_id = self.next_client_id.saturating_add(1);
                    write_wire_frame(
                        &mut stream,
                        &ServerWireMessage::Welcome {
                            client_id,
                            shard_id: self.shard_id.clone(),
                            player_guid,
                            generation: gen,
                            sim_tick,
                            initial_pos,
                        },
                    )?;
                    configure_nonblocking_stream(&stream)?;
                    Ok((client_id, player_guid, initial_pos, sim_tick))
                })();

                let (client_id, player_guid, _, _) = match join_res {
                    Ok(v) => v,
                    Err(err) => {
                        let _ = self.rollback_new_entities_and_roster(
                            &pre_guids,
                            &pre_all_players,
                            prev_clients,
                            prev_in_world,
                        );
                        self.ownership.remove(&userid);
                        let _ = write_wire_frame(
                            &mut stream,
                            &ServerWireMessage::Error {
                                message: err.to_string(),
                            },
                        );
                        return Err(err);
                    }
                };

                self.ownership.insert(
                    userid.clone(),
                    OwnershipRecord {
                        guid: player_guid,
                        generation: gen,
                        phase: OwnershipPhase::Active,
                        reservation_token: None,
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
                let Some(own) = self.ownership.get(&userid).cloned() else {
                    let err_msg = format!("no active migrated owner for userid '{userid}'");
                    let _ = write_wire_frame(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                    );
                    return Err(LuaError::Runtime(err_msg));
                };
                if own.phase != OwnershipPhase::Active
                    || own.guid != expected_guid
                    || own.generation != generation
                    || own.reservation_token != Some(reservation_token)
                {
                    let err_msg = format!(
                        "invalid or already-used attach reservation for '{userid}'"
                    );
                    let _ = write_wire_frame(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                    );
                    return Err(LuaError::Runtime(err_msg));
                }
                let snap = self.read_player_vitals(expected_guid)?;
                if snap.userid != userid {
                    let err_msg = format!(
                        "AttachMigrated userid mismatch for guid {expected_guid}: expected {userid}, got {}",
                        snap.userid
                    );
                    let _ = write_wire_frame(
                        &mut stream,
                        &ServerWireMessage::Error {
                            message: err_msg.clone(),
                        },
                    );
                    return Err(LuaError::Runtime(err_msg));
                }
                let sim_tick = self.current_tick()?;
                let client_id = self.next_client_id;
                self.next_client_id = self.next_client_id.saturating_add(1);
                write_wire_frame(
                    &mut stream,
                    &ServerWireMessage::Welcome {
                        client_id,
                        shard_id: self.shard_id.clone(),
                        player_guid: expected_guid,
                        generation,
                        sim_tick,
                        initial_pos: snap.pos,
                    },
                )?;
                configure_nonblocking_stream(&stream)?;
                // Consume single-use reservation token AFTER Welcome succeeds.
                if let Some(rec) = self.ownership.get_mut(&userid) {
                    rec.reservation_token = None;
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
                let err_msg = "expected Join or AttachMigrated as first frame".to_string();
                let _ = write_wire_frame(
                    &mut stream,
                    &ServerWireMessage::Error {
                        message: err_msg.clone(),
                    },
                );
                Err(LuaError::Runtime(err_msg))
            }
        }
    }

    /// Reads one RPC from each requested client (polling non-blocking sockets
    /// up to `wait_budget` so one stalled peer never blocks healthy peers!).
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
        let mut pending: HashSet<u32> = client_ids
            .iter()
            .copied()
            .filter(|id| self.clients.contains_key(id))
            .collect();
        let deadline = Instant::now() + wait_budget;

        while !pending.is_empty() && Instant::now() < deadline {
            let mut progressed = false;
            let ordered: Vec<u32> = {
                let mut v: Vec<u32> = pending.iter().copied().collect();
                v.sort_unstable();
                v
            };
            for cid in ordered {
                let read_res = {
                    let Some(conn) = self.clients.get_mut(&cid) else {
                        pending.remove(&cid);
                        continue;
                    };
                    conn.io.try_read::<ClientWireMessage>(&mut conn.stream)
                };
                match read_res {
                    Ok(None) => continue,
                    Err(err) => {
                        eprintln!("[m45-mp] isolating disconnected client {cid}: {err}");
                        pending.remove(&cid);
                        retire_ids.push(cid);
                        progressed = true;
                    }
                    Ok(Some(msg)) => {
                        pending.remove(&cid);
                        progressed = true;
                        let (guid, gen, userid) = {
                            let c = &self.clients[&cid];
                            (c.player_guid, c.generation, c.userid.clone())
                        };
                        let is_frozen = self
                            .ownership
                            .get(&userid)
                            .is_some_and(|r| r.phase == OwnershipPhase::PendingOut);
                        match msg {
                            ClientWireMessage::Move {
                                client_id,
                                seq: _,
                                dx,
                                dz,
                            } if client_id == cid => {
                                if is_frozen {
                                    if let Some(conn) = self.clients.get_mut(&cid) {
                                        if let Ok(b) = encode_frame_bytes(&ServerWireMessage::Error {
                                            message: "movement blocked while player is PendingOut".to_string(),
                                        }) {
                                            let _ = conn.io.enqueue_frame(b);
                                            let _ = conn.io.flush(&mut conn.stream, Instant::now() + Duration::from_millis(5));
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
                                if is_frozen {
                                    // Preserve PendingOut owner until 2PC completes; drop socket only.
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
            if !progressed && !pending.is_empty() {
                thread::sleep(Duration::from_millis(1));
            }
        }

        for cid in retire_ids {
            if let Some(conn) = self.clients.remove(&cid) {
                let is_pending_out = self
                    .ownership
                    .get(&conn.userid)
                    .is_some_and(|r| r.phase == OwnershipPhase::PendingOut && r.generation == conn.generation);
                if !is_pending_out {
                    let _ = self.despawn_player_scoped(
                        conn.player_guid,
                        &conn.userid,
                        conn.generation,
                    );
                }
            }
        }
        Ok(applied)
    }

    /// Sends a `RedirectToShard` frame and tracks a `PendingRedirect` handoff
    /// until destination attach is confirmed (`confirm_redirect_completed`) or
    /// abandoned (`abandon_pending_redirect`).
    pub fn redirect_and_detach_client(
        &mut self,
        client_id: u32,
        to_shard_id: &str,
        target_addr: SocketAddr,
        transfer_id: u64,
        new_guid: u32,
        generation: u64,
        reservation_token: u64,
    ) -> Result<(), LuaError> {
        let Some(mut conn) = self.clients.remove(&client_id) else {
            return Err(LuaError::Runtime(format!(
                "redirect_and_detach_client: client {client_id} not connected"
            )));
        };
        let framed = encode_frame_bytes(&ServerWireMessage::RedirectToShard {
            to_shard_id: to_shard_id.to_string(),
            target_addr: target_addr.to_string(),
            transfer_id,
            new_guid,
            generation,
            reservation_token,
        })?;
        conn.io.enqueue_frame(framed)?;
        let _ = conn
            .io
            .flush(&mut conn.stream, Instant::now() + Duration::from_secs(2))?;
        self.pending_redirects.insert(
            client_id,
            PendingRedirectRecord {
                client_id,
                userid: conn.userid,
                transfer_id,
                to_shard_id: to_shard_id.to_string(),
                target_addr,
                new_guid,
                generation,
                reservation_token,
            },
        );
        Ok(())
    }

    pub fn confirm_redirect_completed(&mut self, client_id: u32) -> Option<PendingRedirectRecord> {
        self.pending_redirects.remove(&client_id)
    }

    pub fn abandon_pending_redirect(&mut self, client_id: u32) -> Option<PendingRedirectRecord> {
        self.pending_redirects.remove(&client_id)
    }

    /// Collects live [`PlayerNetState`] isolating any corrupt player owner
    /// without aborting healthy broadcasts.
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
            if let Some(conn) = self.clients.remove(&cid) {
                let frozen = self
                    .ownership
                    .get(&conn.userid)
                    .is_some_and(|r| r.phase == OwnershipPhase::PendingOut && r.generation == conn.generation);
                if !frozen {
                    let _ = self.despawn_player_scoped(
                        conn.player_guid,
                        &conn.userid,
                        conn.generation,
                    );
                }
            }
        }
        Ok(out)
    }

    /// Broadcasts per-recipient AOI [`HybridSimFrame`]s via bounded non-blocking
    /// queues with an absolute per-tick I/O deadline so one stalled client never
    /// blocks healthy clients.
    pub fn broadcast_frame(&mut self) -> Result<Vec<PlayerNetState>, LuaError> {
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

        let shared_sounds: Vec<HybridSoundEvent> = {
            let mut store = lock_entities(&self.host.bridge().entities)?;
            store
                .sound_events
                .drain(..)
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

        let tick_deadline = Instant::now() + MAX_TICK_IO_BUDGET;
        let ids = self.connected_client_ids();
        let mut retire_ids = Vec::new();
        for cid in ids {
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
            frame.sound_events = shared_sounds.clone();
            let msg = ServerWireMessage::FrameBroadcast {
                shard_id: self.shard_id.clone(),
                sim_tick,
                frame,
                players: players.clone(),
            };
            let framed = encode_frame_bytes(&msg)?;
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
        for cid in retire_ids {
            if let Some(conn) = self.clients.remove(&cid) {
                let frozen = self
                    .ownership
                    .get(&conn.userid)
                    .is_some_and(|r| r.phase == OwnershipPhase::PendingOut && r.generation == conn.generation);
                if !frozen {
                    let _ = self.despawn_player_scoped(
                        conn.player_guid,
                        &conn.userid,
                        conn.generation,
                    );
                }
            }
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
    /// (including nested carried containers such as backpacks) preserving exact
    /// typed slot keys and `irreplaceable` flags.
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
                local visited = {}
                local function walk_item(owner_guid, container_kind, path_prefix, slot_key, it, depth)
                    if it == nil or not it:IsValid() or it.prefab == nil then return end
                    if visited[it.GUID] then return end
                    visited[it.GUID] = true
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
                    if depth < max_depth and it.components ~= nil and it.components.container ~= nil and type(it.components.container.slots) == "table" then
                        local child_prefix = {}
                        for i, seg in ipairs(full_path) do child_prefix[i] = seg end
                        table.insert(child_prefix, "container")
                        for ck, cit in pairs(it.components.container.slots) do
                            walk_item(it.GUID, "container", child_prefix, ck, cit, depth + 1)
                        end
                    end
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
            let slot_key_val: Value = e.get("slot_key")?;
            let slot_key = TypedSlotKey::from_lua_value(&slot_key_val)?;
            let container_kind: String = e.get("container_kind")?;
            let prefab: String = e.get("prefab")?;
            let stack_size: u32 = e.get("stack_size")?;
            items.push(InventorySnapshotItem {
                parity: InventoryParityEntry {
                    path,
                    container_kind,
                    prefab,
                    stack_size,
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

    /// Stage 1 of outbound 2PC: verifies ownership identity, freezes player as
    /// `PendingOut`, records the recoverable journal BEFORE the first Lua slot
    /// mutation, recursively detaches `irreplaceable` items (including inside
    /// carried containers!), captures `GetSaveRecord()`, and hashes the payload.
    pub fn prepare_outbound_migration(
        &mut self,
        transfer_id: u64,
        to_shard_id: &str,
        target_portal_id: u32,
        guid: u32,
        expected_userid: &str,
    ) -> Result<(MigratePreparePacket, PlayerVitalSnapshot, Vec<String>), LuaError> {
        if self.pending_outbound.contains_key(&transfer_id) {
            return Err(LuaError::Runtime(format!(
                "outbound transfer_id {transfer_id} already active"
            )));
        }
        let before = self.read_player_vitals(guid)?;
        if before.userid != expected_userid {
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

        let generation = match self.ownership.get_mut(&before.userid) {
            Some(rec) if rec.phase == OwnershipPhase::Active && rec.guid == guid => {
                rec.phase = OwnershipPhase::PendingOut;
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
                    },
                );
                gen
            }
        };

        // Build exact recoverable detach list BEFORE mutating any Lua slot.
        let detached_items: Vec<DetachedIrreplaceable> = before
            .items
            .iter()
            .filter(|it| it.irreplaceable)
            .map(|it| DetachedIrreplaceable {
                owner_guid: it.owner_guid,
                container_kind: it.parity.container_kind.clone(),
                slot_key: it.slot_key.clone(),
                guid: it.guid,
                prefab: it.parity.prefab.clone(),
                restored: false,
                dropped: false,
            })
            .collect();
        let detached_guids: HashSet<u32> = detached_items.iter().map(|d| d.guid).collect();
        let mut irrep_prefabs: Vec<String> =
            detached_items.iter().map(|d| d.prefab.clone()).collect();
        irrep_prefabs.sort();

        // Install recoverable journal BEFORE the very first Lua mutation!
        self.pending_outbound.insert(
            transfer_id,
            PendingOutboundJournal {
                userid: before.userid.clone(),
                guid,
                generation,
                payload_hash: String::new(),
                detached_items,
                state: OutboundJournalState::Preparing,
                despawned: false,
            },
        );

        let prep_res = (|| -> Result<TypedLuaValue, LuaError> {
            let lua = self.host.runtime().lua();
            let list = lua.create_table()?;
            if let Some(journal) = self.pending_outbound.get(&transfer_id) {
                for (i, d) in journal.detached_items.iter().enumerate() {
                    let e = lua.create_table()?;
                    e.set("owner_guid", d.owner_guid as i64)?;
                    e.set("container_kind", d.container_kind.as_str())?;
                    e.set("slot_key", d.slot_key.to_lua_value(lua)?)?;
                    e.set("guid", d.guid as i64)?;
                    list.raw_set(i + 1, e)?;
                }
            }
            let record_val: Value = lua
                .load(
                    r#"
                    local guid, userid, list = ...
                    local p = Ents[guid]
                    assert(p ~= nil and p:IsValid() and p.userid == userid, "invalid player during detach")
                    assert(type(p.GetSaveRecord) == "function", "player missing GetSaveRecord")
                    for _, d in ipairs(list) do
                        local owner = Ents[d.owner_guid]
                        if owner ~= nil and owner:IsValid() then
                            if d.container_kind == "inv" and owner.components ~= nil and owner.components.inventory ~= nil then
                                local cur = owner.components.inventory.itemslots[d.slot_key]
                                if cur ~= nil and cur.GUID == d.guid then
                                    owner.components.inventory.itemslots[d.slot_key] = nil
                                end
                            elseif d.container_kind == "equip" and owner.components ~= nil and owner.components.inventory ~= nil then
                                local cur = owner.components.inventory.equipslots[d.slot_key]
                                if cur ~= nil and cur.GUID == d.guid then
                                    owner.components.inventory.equipslots[d.slot_key] = nil
                                end
                            elseif d.container_kind == "active" and owner.components ~= nil and owner.components.inventory ~= nil then
                                local cur = owner.components.inventory.activeitem
                                if cur ~= nil and cur.GUID == d.guid then
                                    owner.components.inventory.activeitem = nil
                                end
                            elseif d.container_kind == "container" and owner.components ~= nil and owner.components.container ~= nil then
                                local cur = owner.components.container.slots[d.slot_key]
                                if cur ~= nil and cur.GUID == d.guid then
                                    owner.components.container.slots[d.slot_key] = nil
                                end
                            end
                        end
                    end
                    return p:GetSaveRecord()
                    "#,
                )
                .call((guid as i64, before.userid.as_str(), list))?;

            if self.inject_outbound_after_detach_error {
                return Err(LuaError::Runtime(
                    "injected outbound failure after detach".to_string(),
                ));
            }
            let mut nodes = 0usize;
            let mut active = HashSet::new();
            encode_lua_value(record_val, 0, &mut nodes, &mut active)
        })();

        let save_record = match prep_res {
            Ok(sr) => sr,
            Err(err) => {
                let _ = self.rollback_outbound_migration(transfer_id);
                return Err(err);
            }
        };

        // Exclude detached items strictly by exact GUID/path identity (NOT prefab name!).
        let mut expected_inventory: Vec<InventoryParityEntry> = before
            .items
            .iter()
            .filter(|it| {
                !detached_guids.contains(&it.guid)
                    && !before
                        .items
                        .iter()
                        .any(|d| detached_guids.contains(&d.guid) && it.parity.path.starts_with(&d.parity.path))
            })
            .map(|it| it.parity.clone())
            .collect();
        expected_inventory.sort();

        let mut hash_input = serde_json::to_vec(&(
            &self.shard_id,
            to_shard_id,
            target_portal_id,
            transfer_id,
            generation,
            &before.userid,
            &before.prefab,
            &expected_inventory,
            &save_record,
        ))
        .map_err(|e| {
            let _ = self.rollback_outbound_migration(transfer_id);
            LuaError::Runtime(format!("payload hash serialize error: {e}"))
        })?;
        hash_input.extend_from_slice(&before.health.to_le_bytes());
        hash_input.extend_from_slice(&before.hunger.to_le_bytes());
        hash_input.extend_from_slice(&before.sanity.to_le_bytes());
        let payload_hash = compute_payload_hash_hex(&hash_input);

        if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
            j.payload_hash = payload_hash.clone();
            j.state = OutboundJournalState::Prepared;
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

    /// Rolls back an outbound migration journal WITHOUT removing it until every
    /// detached `irreplaceable` item is safely verified restored into its exact
    /// original owner slot (never overwriting an unexpectedly occupied slot!).
    pub fn rollback_outbound_migration(&mut self, transfer_id: u64) -> Result<(), LuaError> {
        let (guid, userid, generation, detached_snapshot) = {
            let Some(j) = self.pending_outbound.get_mut(&transfer_id) else {
                return Err(LuaError::Runtime(format!(
                    "rollback_outbound_migration: unknown transfer_id {transfer_id}"
                )));
            };
            j.state = OutboundJournalState::RollingBack;
            (j.guid, j.userid.clone(), j.generation, j.detached_items.clone())
        };

        let lua = self.host.runtime().lua();
        for (idx, d) in detached_snapshot.iter().enumerate() {
            if d.restored {
                continue;
            }
            if d.dropped {
                return Err(LuaError::Runtime(format!(
                    "cannot rollback transfer {transfer_id}: item {} already dropped",
                    d.guid
                )));
            }
            let slot_val = d.slot_key.to_lua_value(lua)?;
            lua.load(
                r#"
                local owner_guid, kind, slot_key, item_guid = ...
                local owner = Ents[owner_guid]
                local it = Ents[item_guid]
                assert(owner ~= nil and owner:IsValid(), "owner invalid during rollback")
                assert(it ~= nil and it:IsValid(), "detached item invalid during rollback")
                if kind == "inv" then
                    assert(owner.components.inventory.itemslots[slot_key] == nil, "rollback refused: inv slot occupied")
                    owner.components.inventory.itemslots[slot_key] = it
                elseif kind == "equip" then
                    assert(owner.components.inventory.equipslots[slot_key] == nil, "rollback refused: equip slot occupied")
                    owner.components.inventory.equipslots[slot_key] = it
                elseif kind == "active" then
                    assert(owner.components.inventory.activeitem == nil, "rollback refused: activeitem occupied")
                    owner.components.inventory.activeitem = it
                elseif kind == "container" then
                    assert(owner.components.container.slots[slot_key] == nil, "rollback refused: container slot occupied")
                    owner.components.container.slots[slot_key] = it
                else
                    error("unknown container kind: " .. tostring(kind))
                end
                "#,
            )
            .call::<()>((d.owner_guid as i64, d.container_kind.as_str(), slot_val, d.guid as i64))?;
            if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                j.detached_items[idx].restored = true;
            }
        }

        if let Some(rec) = self.ownership.get_mut(&userid) {
            if rec.generation == generation && rec.guid == guid {
                rec.phase = OwnershipPhase::Active;
            }
        }
        self.pending_outbound.remove(&transfer_id);
        Ok(())
    }

    /// Commits an outbound migration journal: keeps the journal retained until
    /// every detached `irreplaceable` item is dropped onto source ground AND
    /// the migrated source player is cleanly despawned.
    pub fn commit_outbound_migration(
        &mut self,
        transfer_id: u64,
        ack_userid: &str,
        ack_payload_hash: &str,
        ack_generation: u64,
    ) -> Result<(), LuaError> {
        let (guid, userid, generation, detached_snapshot, already_despawned) = {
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
            j.state = OutboundJournalState::Committing;
            (
                j.guid,
                j.userid.clone(),
                j.generation,
                j.detached_items.clone(),
                j.despawned,
            )
        };

        let lua = self.host.runtime().lua();
        for (idx, d) in detached_snapshot.iter().enumerate() {
            if d.dropped {
                continue;
            }
            lua.load(
                r#"
                local pguid, item_guid = ...
                local p = Ents[pguid]
                local x, y, z = 0, 0, 0
                if p ~= nil and p:IsValid() and p.Transform ~= nil then
                    x, y, z = p.Transform:GetWorldPosition()
                end
                local it = Ents[item_guid]
                assert(it ~= nil and it:IsValid(), "detached irreplaceable missing during commit drop")
                if it.entity ~= nil and it.entity.SetParent ~= nil then
                    it.entity:SetParent(nil)
                end
                if it.ReturnToScene ~= nil then
                    it:ReturnToScene()
                end
                if it.Transform ~= nil then
                    it.Transform:SetPosition(x, 0, z)
                end
                if it.components ~= nil and it.components.inventoryitem ~= nil then
                    if it.components.inventoryitem.RemoveFromOwner ~= nil then
                        it.components.inventoryitem:RemoveFromOwner(true)
                    end
                    if it.components.inventoryitem.OnDropped ~= nil then
                        it.components.inventoryitem:OnDropped(true)
                    end
                end
                "#,
            )
            .call::<()>((guid as i64, d.guid as i64))?;
            if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                j.detached_items[idx].dropped = true;
            }
        }

        if !already_despawned {
            self.despawn_player_scoped(guid, &userid, generation)?;
            if let Some(j) = self.pending_outbound.get_mut(&transfer_id) {
                j.despawned = true;
            }
        }
        self.pending_outbound.remove(&transfer_id);
        Ok(())
    }

    /// Removes a player cleanly scoped to `(guid, userid, generation)`.
    pub fn despawn_player_scoped(
        &mut self,
        guid: u32,
        userid: &str,
        generation: u64,
    ) -> Result<(), LuaError> {
        let should_clear_owner = self
            .ownership
            .get(userid)
            .is_some_and(|r| r.generation == generation);

        self.host
            .runtime()
            .lua()
            .load(
                r#"
                local guid, userid = ...
                local p = Ents[guid]
                if type(AllPlayers) == "table" then
                    for i = #AllPlayers, 1, -1 do
                        local ap = AllPlayers[i]
                        if ap ~= nil and ap.GUID == guid and ap.userid == userid then
                            table.remove(AllPlayers, i)
                        end
                    end
                end
                if p ~= nil and p:IsValid() and (p.userid == nil or p.userid == userid) then
                    if p.components ~= nil and p.components.inventory ~= nil then
                        local inv = p.components.inventory
                        local visited = {}
                        local function remove_item_tree(it)
                            if it == nil or visited[it.GUID] then return end
                            visited[it.GUID] = true
                            if it.components ~= nil and it.components.container ~= nil and type(it.components.container.slots) == "table" then
                                for ck, cit in pairs(it.components.container.slots) do
                                    it.components.container.slots[ck] = nil
                                    remove_item_tree(cit)
                                end
                            end
                            if it:IsValid() then it:Remove() end
                        end
                        if type(inv.itemslots) == "table" then
                            for k, it in pairs(inv.itemslots) do
                                inv.itemslots[k] = nil
                                remove_item_tree(it)
                            end
                        end
                        if type(inv.equipslots) == "table" then
                            for k, it in pairs(inv.equipslots) do
                                inv.equipslots[k] = nil
                                remove_item_tree(it)
                            end
                        end
                        if inv.activeitem ~= nil then
                            local act = inv.activeitem
                            inv.activeitem = nil
                            remove_item_tree(act)
                        end
                    end
                    if p.player_classified ~= nil and p.player_classified:IsValid() then
                        p.player_classified:Remove()
                    end
                    p:Remove()
                end
                "#,
            )
            .call::<()>((guid as i64, userid))?;

        if should_clear_owner {
            if let Some(rec) = self.ownership.get_mut(userid) {
                rec.phase = OwnershipPhase::Retired;
                rec.reservation_token = None;
            }
            let mut st = self
                .host
                .bridge()
                .state
                .lock()
                .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
            st.connected_clients.retain(|c| c.userid != userid);
            st.client_in_world = !st.connected_clients.is_empty();
        }
        Ok(())
    }

    fn rejected_ack(pkt: &MigratePreparePacket, err: String) -> MigrateAck {
        MigrateAck {
            transfer_id: pkt.transfer_id,
            userid: pkt.userid.clone(),
            payload_hash: pkt.payload_hash.clone(),
            ownership_generation: pkt.ownership_generation,
            state: TransferState::Rejected,
            new_guid: 0,
            reservation_token: None,
            prefab: String::new(),
            health: 0.0,
            hunger: 0.0,
            sanity: 0.0,
            has_axe: false,
            inventory: Vec::new(),
            placed_at_portal_id: None,
            error: Some(err),
        }
    }

    /// Handles Phase-1 `MigratePrepare` idempotently with full pre-spawn
    /// snapshot rollback, unique ownership enforcement, `to_shard_id` validation,
    /// and pre-commit canonical recursive inventory + vitals parity verification.
    pub fn handle_inbound_prepare(&mut self, pkt: &MigratePreparePacket) -> MigrateAck {
        if pkt.to_shard_id != self.shard_id {
            return Self::rejected_ack(
                pkt,
                format!(
                    "destination shard mismatch: pkt to_shard_id='{}' != local '{}'",
                    pkt.to_shard_id, self.shard_id
                ),
            );
        }
        let key = (pkt.from_shard_id.clone(), pkt.transfer_id);
        if let Some(existing) = self.inbound_transfers.get(&key) {
            if existing.userid != pkt.userid
                || existing.payload_hash != pkt.payload_hash
                || existing.generation != pkt.ownership_generation
            {
                return Self::rejected_ack(
                    pkt,
                    format!(
                        "conflicting reuse of ({}, {})",
                        pkt.from_shard_id, pkt.transfer_id
                    ),
                );
            }
            // If already committed but player subsequently migrated away/retired,
            // never return a stale authorization that could destroy a live owner.
            if existing.state == TransferState::Committed {
                let still_ours = self.ownership.get(&existing.userid).is_some_and(|r| {
                    r.phase == OwnershipPhase::Active
                        && r.generation == existing.generation
                        && r.guid == existing.ack.new_guid
                });
                if !still_ours {
                    return Self::rejected_ack(
                        pkt,
                        "transfer previously committed but ownership already retired/moved"
                            .to_string(),
                    );
                }
            }
            return existing.ack.clone();
        }

        if let Some(rec) = self.ownership.get(&pkt.userid) {
            if rec.phase != OwnershipPhase::Retired {
                return Self::rejected_ack(
                    pkt,
                    format!(
                        "userid '{}' already active/in-flight on destination (phase={:?})",
                        pkt.userid, rec.phase
                    ),
                );
            }
        }

        let pre_guids = match self.snapshot_ent_guids() {
            Ok(g) => g,
            Err(e) => return Self::rejected_ack(pkt, e.to_string()),
        };
        let pre_all_players = match self.snapshot_all_players_guids() {
            Ok(g) => g,
            Err(e) => return Self::rejected_ack(pkt, e.to_string()),
        };
        let (prev_clients, prev_in_world) = match self.host.bridge().state.lock() {
            Ok(st) => (st.connected_clients.clone(), st.client_in_world),
            Err(_) => {
                return Self::rejected_ack(pkt, "ServerRuntimeState mutex poisoned".to_string());
            }
        };

        let stage_res = (|| -> Result<(PlayerVitalSnapshot, Option<u32>, Vec<u32>), LuaError> {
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

            {
                let mut st = self.host.bridge().state.lock().map_err(|_| {
                    LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string())
                })?;
                st.connected_clients.retain(|c| c.userid != pkt.userid);
                st.connected_clients.push(ConnectedClient {
                    userid: pkt.userid.clone(),
                    name: pkt.display_name.clone(),
                    prefab: pkt.prefab.clone(),
                    admin: true,
                    performance: 0,
                    colour: [1.0, 1.0, 1.0, 1.0],
                });
                st.client_in_world = true;
            }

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
                        if player.Transform ~= nil then
                            x, _, z = player.Transform:GetWorldPosition()
                        end
                        if TheWorld ~= nil and TheWorld.Map ~= nil and not TheWorld.Map:IsPassableAtPoint(x, 0, z) then
                            if TheWorld.components ~= nil and TheWorld.components.playerspawner ~= nil then
                                TheWorld.components.playerspawner:SpawnAtNextLocation(TheWorld, player)
                            else
                                player.Transform:SetPosition(0, 0, 0)
                            end
                        end
                    end
                    TheWorld:PushEvent("ms_playerspawn", player)
                    if type(AllPlayers) == "table" then
                        local found = false
                        for _, p in ipairs(AllPlayers) do
                            if p == player then found = true break end
                        end
                        if not found then
                            table.insert(AllPlayers, player)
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
            if snap.prefab != pkt.prefab {
                return Err(LuaError::Runtime(format!(
                    "restored prefab mismatch: expected '{}', got '{}'",
                    pkt.prefab, snap.prefab
                )));
            }
            // P1-11: validate canonical recursive inventory & vitals BEFORE PendingIn/Commit!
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

            let post_guids = self.snapshot_ent_guids()?;
            let mut spawned_new: Vec<u32> = post_guids.difference(&pre_guids).copied().collect();
            spawned_new.sort_unstable();
            Ok((snap, portal, spawned_new))
        })();

        let (snap, portal, spawned_new_guids) = match stage_res {
            Ok(ok) => ok,
            Err(err) => {
                let _ = self.rollback_new_entities_and_roster(
                    &pre_guids,
                    &pre_all_players,
                    prev_clients,
                    prev_in_world,
                );
                return Self::rejected_ack(pkt, err.to_string());
            }
        };

        let ack = MigrateAck {
            transfer_id: pkt.transfer_id,
            userid: pkt.userid.clone(),
            payload_hash: pkt.payload_hash.clone(),
            ownership_generation: pkt.ownership_generation,
            state: TransferState::PendingIn,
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
            },
        );
        self.inbound_transfers.insert(
            key,
            InboundTransferRecord {
                userid: pkt.userid.clone(),
                payload_hash: pkt.payload_hash.clone(),
                generation: pkt.ownership_generation,
                spawned_new_guids,
                prev_clients,
                prev_in_world,
                prev_all_players_guids: pre_all_players,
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
            return MigrateAck {
                transfer_id,
                userid: userid.to_string(),
                payload_hash: payload_hash.to_string(),
                ownership_generation: generation,
                state: TransferState::Rejected,
                new_guid: 0,
                reservation_token: None,
                prefab: String::new(),
                health: 0.0,
                hunger: 0.0,
                sanity: 0.0,
                has_axe: false,
                inventory: Vec::new(),
                placed_at_portal_id: None,
                error: Some("commit destination shard mismatch".to_string()),
            };
        }
        let key = (from_shard_id.to_string(), transfer_id);
        let needs_token = match self.inbound_transfers.get(&key) {
            Some(rec)
                if rec.userid == userid
                    && rec.payload_hash == payload_hash
                    && rec.generation == generation =>
            {
                if rec.state == TransferState::Committed {
                    return rec.ack.clone();
                }
                if rec.state != TransferState::PendingIn {
                    return rec.ack.clone();
                }
                true
            }
            _ => {
                return MigrateAck {
                    transfer_id,
                    userid: userid.to_string(),
                    payload_hash: payload_hash.to_string(),
                    ownership_generation: generation,
                    state: TransferState::Rejected,
                    new_guid: 0,
                    reservation_token: None,
                    prefab: String::new(),
                    health: 0.0,
                    hunger: 0.0,
                    sanity: 0.0,
                    has_axe: false,
                    inventory: Vec::new(),
                    placed_at_portal_id: None,
                    error: Some("unknown or mismatched pending transfer on commit".to_string()),
                };
            }
        };
        let token = if needs_token {
            Some(self.alloc_reservation_token())
        } else {
            None
        };
        let rec = self.inbound_transfers.get_mut(&key).unwrap();
        rec.state = TransferState::Committed;
        rec.ack.state = TransferState::Committed;
        rec.ack.reservation_token = token;
        if let Some(own) = self.ownership.get_mut(userid) {
            if own.generation == generation {
                own.phase = OwnershipPhase::Active;
                own.reservation_token = token;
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
        let key = (from_shard_id.to_string(), transfer_id);
        let rollback_info = {
            let Some(rec) = self.inbound_transfers.get(&key) else {
                return MigrateAck {
                    transfer_id,
                    userid: userid.to_string(),
                    payload_hash: payload_hash.to_string(),
                    ownership_generation: generation,
                    state: TransferState::Aborted,
                    new_guid: 0,
                    reservation_token: None,
                    prefab: String::new(),
                    health: 0.0,
                    hunger: 0.0,
                    sanity: 0.0,
                    has_axe: false,
                    inventory: Vec::new(),
                    placed_at_portal_id: None,
                    error: None,
                };
            };
            if to_shard_id != self.shard_id
                || rec.userid != userid
                || rec.payload_hash != payload_hash
                || rec.generation != generation
            {
                return MigrateAck {
                    transfer_id,
                    userid: userid.to_string(),
                    payload_hash: payload_hash.to_string(),
                    ownership_generation: generation,
                    state: TransferState::Rejected,
                    new_guid: 0,
                    reservation_token: None,
                    prefab: String::new(),
                    health: 0.0,
                    hunger: 0.0,
                    sanity: 0.0,
                    has_axe: false,
                    inventory: Vec::new(),
                    placed_at_portal_id: None,
                    error: Some("mismatched abort parameters".to_string()),
                };
            }
            if rec.state == TransferState::Committed || rec.state == TransferState::Aborted {
                return rec.ack.clone();
            }
            (
                rec.spawned_new_guids.clone(),
                rec.prev_all_players_guids.clone(),
                rec.prev_clients.clone(),
                rec.prev_in_world,
            )
        };

        let all_cur = self.snapshot_ent_guids().unwrap_or_default();
        let spawned_set: HashSet<u32> = rollback_info.0.into_iter().collect();
        let pre_keep: HashSet<u32> = all_cur.difference(&spawned_set).copied().collect();
        let _ = self.rollback_new_entities_and_roster(
            &pre_keep,
            &rollback_info.1,
            rollback_info.2,
            rollback_info.3,
        );
        if let Some(own) = self.ownership.get_mut(userid) {
            if own.generation == generation && own.phase == OwnershipPhase::PendingIn {
                own.phase = OwnershipPhase::Retired;
                own.reservation_token = None;
            }
        }
        let rec = self.inbound_transfers.get_mut(&key).unwrap();
        rec.state = TransferState::Aborted;
        rec.ack.state = TransferState::Aborted;
        rec.ack.reservation_token = None;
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
        let key = (from_shard_id.to_string(), transfer_id);
        match self.inbound_transfers.get(&key) {
            Some(rec)
                if to_shard_id == self.shard_id
                    && rec.userid == userid
                    && rec.payload_hash == payload_hash
                    && rec.generation == generation =>
            {
                rec.ack.clone()
            }
            Some(_) => MigrateAck {
                transfer_id,
                userid: userid.to_string(),
                payload_hash: payload_hash.to_string(),
                ownership_generation: generation,
                state: TransferState::Rejected,
                new_guid: 0,
                reservation_token: None,
                prefab: String::new(),
                health: 0.0,
                hunger: 0.0,
                sanity: 0.0,
                has_axe: false,
                inventory: Vec::new(),
                placed_at_portal_id: None,
                error: Some("status identity/hash/generation mismatch".to_string()),
            },
            None => MigrateAck {
                transfer_id,
                userid: userid.to_string(),
                payload_hash: payload_hash.to_string(),
                ownership_generation: generation,
                state: TransferState::Aborted,
                new_guid: 0,
                reservation_token: None,
                prefab: String::new(),
                health: 0.0,
                hunger: 0.0,
                sanity: 0.0,
                has_axe: false,
                inventory: Vec::new(),
                placed_at_portal_id: None,
                error: None,
            },
        }
    }

    /// Accepts and handles one 2PC shard-link RPC (`Prepare`, `Commit`, `Abort`,
    /// or `Status`) with bounded accept deadline.
    pub fn accept_one_shard_rpc(&mut self) -> Result<MigrateAck, LuaError> {
        let (mut stream, _) = accept_with_timeout(&self.shard_listener, DEFAULT_IO_TIMEOUT)?;
        let msg: ShardLinkMessage = read_wire_frame(&mut stream)?;
        let ack = match msg {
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
        if self.simulate_lost_commit_ack && ack.state == TransferState::Committed {
            self.simulate_lost_commit_ack = false;
            drop(stream);
            return Ok(ack);
        }
        write_wire_frame(&mut stream, &ShardLinkMessage::Ack(ack.clone()))?;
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
        let mut stream = TcpStream::connect_timeout(&dst_addr, DEFAULT_IO_TIMEOUT)
            .map_err(|e| format!("shard link connect failed: {e}"))?;
        configure_blocking_stream(&stream).map_err(|e| e.to_string())?;
        write_wire_frame(&mut stream, &msg).map_err(|e| e.to_string())?;
        let reply: ShardLinkMessage = read_wire_frame(&mut stream).map_err(|e| e.to_string())?;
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

/// Executes a full 2PC migration (`Prepare` -> `Commit` / `Abort` with
/// `Status` reconciliation on lost/uncertain ACK) over loopback TCP.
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

    // Phase 1: Prepare on destination.
    let (_ps_res, pc_res) =
        send_shard_rpc_blocking(dst_addr, dst, ShardLinkMessage::Prepare(pkt));
    let prep_ack = match pc_res {
        Ok(ack)
            if ack.state == TransferState::PendingIn
                && ack.transfer_id == transfer_id
                && ack.userid == before.userid
                && ack.payload_hash == payload_hash
                && ack.ownership_generation == generation =>
        {
            ack
        }
        Ok(ack) => {
            let _ = src.rollback_outbound_migration(transfer_id);
            return Err(LuaError::Runtime(format!(
                "migration prepare rejected ({:?}): {:?}",
                ack.state, ack.error
            )));
        }
        Err(err) => {
            let _ = src.rollback_outbound_migration(transfer_id);
            return Err(LuaError::Runtime(format!("migration prepare transport error: {err}")));
        }
    };

    // Phase 2: Commit on destination (with Status reconciliation on lost ACK).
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
        Ok(ack)
            if ack.state == TransferState::Committed
                && ack.transfer_id == transfer_id
                && ack.userid == before.userid
                && ack.payload_hash == payload_hash
                && ack.ownership_generation == generation =>
        {
            ack
        }
        Err(_lost_err) => {
            reconciled_lost_ack = true;
            if let Some(j) = src.pending_outbound.get_mut(&transfer_id) {
                j.state = OutboundJournalState::CommitUncertain;
            }
            let status_msg = ShardLinkMessage::Status {
                from_shard_id: src.shard_id.clone(),
                to_shard_id: dst.shard_id.clone(),
                transfer_id,
                userid: before.userid.clone(),
                payload_hash: payload_hash.clone(),
                ownership_generation: generation,
            };
            let (_ss_res, sc_res) = send_shard_rpc_blocking(dst_addr, dst, status_msg);
            match sc_res {
                Ok(ack) if ack.state == TransferState::Committed => ack,
                Ok(ack) if ack.state == TransferState::PendingIn => {
                    let abort_msg = ShardLinkMessage::Abort {
                        from_shard_id: src.shard_id.clone(),
                        to_shard_id: dst.shard_id.clone(),
                        transfer_id,
                        userid: before.userid.clone(),
                        payload_hash: payload_hash.clone(),
                        ownership_generation: generation,
                    };
                    let _ = send_shard_rpc_blocking(dst_addr, dst, abort_msg);
                    let _ = src.rollback_outbound_migration(transfer_id);
                    return Err(LuaError::Runtime(
                        "migration commit uncertain, destination aborted cleanly".to_string(),
                    ));
                }
                Ok(ack) => {
                    let _ = src.rollback_outbound_migration(transfer_id);
                    return Err(LuaError::Runtime(format!(
                        "migration reconciled non-committed state: {:?}",
                        ack.state
                    )));
                }
                Err(status_err) => {
                    // Retain pending_outbound journal intact — NEVER blindly destroy or unlock!
                    return Err(LuaError::Runtime(format!(
                        "migration outcome uncertain (journal retained): {status_err}"
                    )));
                }
            }
        }
        Ok(ack) => {
            let _ = src.rollback_outbound_migration(transfer_id);
            return Err(LuaError::Runtime(format!(
                "migration commit rejected ({:?}): {:?}",
                ack.state, ack.error
            )));
        }
    };

    let reservation_token = final_ack.reservation_token.ok_or_else(|| {
        LuaError::Runtime("committed MigrateAck missing reservation_token".to_string())
    })?;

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
/// Forest <-> Caves (with verified `RedirectToShard` + live Caves movement) <->
/// Forest E2E on real Steam `scripts.zip`.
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
    if !client1_saw_client2 || !client2_saw_client1 {
        return Err(LuaError::Runtime(
            "cross-client visibility parity failed".to_string(),
        ));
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

    // P2-05: parse & validate RedirectToShard strictly from the Forest socket.
    forest.redirect_and_detach_client(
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
                if transfer_id != 1 || to_shard_id != "2" {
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
    let (mut caves_c1_stream, _, caves_welcome_shard, caves_welcome_guid, caves_welcome_gen, caves_pos0) =
        caves_c1_join
            .join()
            .map_err(|_| LuaError::Runtime("caves c1 attach thread panicked".to_string()))?
            .map_err(LuaError::Runtime)?;
    if caves_welcome_shard != r1_shard
        || caves_welcome_guid != r1_guid
        || caves_welcome_gen != r1_gen
    {
        return Err(LuaError::Runtime("Caves Welcome identity mismatch".to_string()));
    }
    forest.confirm_redirect_completed(c1_id);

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
                if shard_id == "2" && frame.total_world_entities > 500 {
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

    // P2-05: parse & validate RedirectToShard strictly from Caves socket.
    caves.redirect_and_detach_client(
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
                if transfer_id != 2 || to_shard_id != "1" {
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
    let (_back_c1_id, back_wilson_guid) = forest.accept_and_join_client()?;
    let (mut back_c1_stream, _, back_welcome_shard, back_welcome_guid, back_welcome_gen, _) =
        back_join
            .join()
            .map_err(|_| LuaError::Runtime("forest return c1 attach panicked".to_string()))?
            .map_err(LuaError::Runtime)?;
    if back_welcome_shard != r2_shard
        || back_welcome_guid != r2_guid
        || back_welcome_gen != r2_gen
    {
        return Err(LuaError::Runtime("Forest return Welcome identity mismatch".to_string()));
    }
    caves.confirm_redirect_completed(caves_c1_id);
    assert_eq!(back_wilson_guid, caves_to_forest.dst_guid_after);

    // If the real Forest cave-entrance portal (`worldmigrator.id == 1`) is beyond
    // Willow's 64-unit AOI radius, verify AOI culling first, then bring Willow to
    // the portal so we verify returned Wilson inside Willow's recipient frame.entities!
    let (wilson_ret_pos, willow_cur_pos) = (
        forest.read_player_vitals(back_wilson_guid)?.pos,
        forest.read_player_vitals(willow_guid)?.pos,
    );
    let arrival_dist = ((wilson_ret_pos[0] - willow_cur_pos[0]).powi(2)
        + (wilson_ret_pos[2] - willow_cur_pos[2]).powi(2))
    .sqrt();
    if arrival_dist > DEFAULT_MP_CULL_RADIUS {
        forest.broadcast_frame()?;
        let _c1_far = read_wire_frame::<ServerWireMessage>(&mut back_c1_stream)?;
        let willow_far_sees = match read_wire_frame::<ServerWireMessage>(&mut c2_stream)? {
            ServerWireMessage::FrameBroadcast { frame, .. } => frame
                .entities
                .iter()
                .any(|e| e.guid == caves_to_forest.dst_guid_after),
            _ => false,
        };
        if willow_far_sees {
            return Err(LuaError::Runtime(format!(
                "AOI cull violated: Willow saw Wilson at distance {arrival_dist:.1} > {DEFAULT_MP_CULL_RADIUS}"
            )));
        }
        forest
            .host
            .runtime()
            .lua()
            .load("local g, x, z = ...; Ents[g].Transform:SetPosition(x + 3.0, 0, z)")
            .call::<()>((willow_guid as i64, wilson_ret_pos[0] as f64, wilson_ret_pos[2] as f64))?;
    }

    forest.broadcast_frame()?;
    let _c1_post = read_wire_frame::<ServerWireMessage>(&mut back_c1_stream)?;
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
            _ => (false, false),
        };
    if !wilson_returned_visible_to_willow || !wilson_returned_in_willow_frame_ents {
        return Err(LuaError::Runtime(format!(
            "Willow return visibility failed (arrival_dist={arrival_dist:.1}): roster={wilson_returned_visible_to_willow} frame_ents={wilson_returned_in_willow_frame_ents}"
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
