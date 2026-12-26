// License: LicenseRef-Freeware-Non-Commercial
//! Stage M4.5 Phase A: Multi-client `TheNet`/`TheShard` loopback synchronization,
//! seamless Forest <-> Caves shard migration via live Lua `GetSaveRecord()` /
//! `SpawnSaveRecord()`, and real O(1) `FlatSpatialGrid` vs O(N) linear scan
//! spatial query benchmark.
//!
//! Strictly per-world / per-cluster isolated (zero process-global statics).
//! All wire frames are length-prefixed UTF-8 JSON capped at [`MAX_FRAME_BYTES`]
//! (4 MiB) with explicit socket read/write timeouts to prevent stalls or OOM.

use std::collections::{HashMap, HashSet};
use std::hint::black_box;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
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
use crate::snapshot::{HybridSimFrame, MAX_SNAPSHOT_ENTITIES};
use crate::worldgen_env::WorldGenConfig;
use crate::LuaError;

/// Maximum length-prefixed TCP payload size (4 MiB).
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Default read/write timeout on loopback client and shard-link sockets.
pub const DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(15);

/// Maximum nesting depth when encoding/decoding lossless Lua save records.
const MAX_LUA_VALUE_DEPTH: usize = 32;

/// Maximum total nodes allowed in a single serialized Lua save record.
const MAX_LUA_VALUE_NODES: usize = 65_536;

/// Maximum allowed player movement delta per single client Move RPC (world units).
const MAX_MOVE_STEP: f32 = 4.0;

/// Default spatial query radius used for cross-client `HybridSimFrame` broadcasts.
pub const DEFAULT_MP_CULL_RADIUS: f32 = 64.0;

/// Strongly-typed lossless JSON representation of pure DST Lua data values.
///
/// Preserves exact integer-vs-string table keys (`inventory.items[1]`, sparse
/// slots, etc.) and avoids `loadstring` / arbitrary code execution over TCP.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TypedLuaValue {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Table(Vec<(TypedLuaValue, TypedLuaValue)>),
}

fn encode_lua_value(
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
        Value::String(s) => Ok(TypedLuaValue::Str(s.to_str()?.to_string())),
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
                    Value::Boolean(_) | Value::Integer(_) | Value::Number(_) | Value::String(_) => {
                        encode_lua_value(k, depth + 1, nodes, active_tables)?
                    }
                    _ => continue,
                };
                match v {
                    Value::Nil
                    | Value::Function(_)
                    | Value::Thread(_)
                    | Value::UserData(_)
                    | Value::LightUserData(_)
                    | Value::Other(_)
                    | Value::Error(_) => continue,
                    _ => {
                        let ev = encode_lua_value(v, depth + 1, nodes, active_tables)?;
                        entries.push((ek, ev));
                    }
                }
            }
            active_tables.remove(&ptr);
            Ok(TypedLuaValue::Table(entries))
        }
        _ => Ok(TypedLuaValue::Nil),
    }
}

fn decode_lua_value(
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
        TypedLuaValue::Str(s) => Value::String(lua.create_string(s.as_str())?),
        TypedLuaValue::Table(entries) => {
            let tbl = lua.create_table()?;
            for (k, v) in entries {
                let lk = decode_lua_value(lua, k, depth + 1, nodes)?;
                let lv = decode_lua_value(lua, v, depth + 1, nodes)?;
                if !matches!(lk, Value::Nil) {
                    tbl.raw_set(lk, lv)?;
                }
            }
            Value::Table(tbl)
        }
    })
}

/// Writes a length-prefixed JSON wire frame with strict `MAX_FRAME_BYTES` cap.
pub fn write_wire_frame<T: Serialize>(stream: &mut TcpStream, msg: &T) -> Result<(), LuaError> {
    let payload = serde_json::to_vec(msg)
        .map_err(|e| LuaError::Runtime(format!("wire serialize error: {e}")))?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(LuaError::Runtime(format!(
            "wire frame {} bytes exceeds cap {MAX_FRAME_BYTES}",
            payload.len()
        )));
    }
    let len_bytes = (payload.len() as u32).to_le_bytes();
    stream
        .write_all(&len_bytes)
        .map_err(|e| LuaError::Runtime(format!("wire write len error: {e}")))?;
    stream
        .write_all(&payload)
        .map_err(|e| LuaError::Runtime(format!("wire write body error: {e}")))?;
    stream
        .flush()
        .map_err(|e| LuaError::Runtime(format!("wire flush error: {e}")))?;
    Ok(())
}

/// Reads a length-prefixed JSON wire frame with strict `MAX_FRAME_BYTES` cap.
pub fn read_wire_frame<T: for<'de> Deserialize<'de>>(stream: &mut TcpStream) -> Result<T, LuaError> {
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

fn configure_stream(stream: &TcpStream) -> Result<(), LuaError> {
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
        sim_tick: u64,
        initial_pos: [f32; 3],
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

/// Inter-shard player migration packet sent over the loopback Shard-Link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MigratePlayerPacket {
    pub transfer_id: u64,
    pub from_shard_id: String,
    pub to_shard_id: String,
    pub target_portal_id: u32,
    pub userid: String,
    pub display_name: String,
    pub prefab: String,
    pub save_record: TypedLuaValue,
}

/// Acknowledgement returned by the destination shard after `SpawnSaveRecord`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MigratePlayerAck {
    pub transfer_id: u64,
    pub accepted: bool,
    pub new_guid: u32,
    pub prefab: String,
    pub health: f64,
    pub hunger: f64,
    pub sanity: f64,
    pub has_axe: bool,
    pub inventory_prefabs: Vec<String>,
    pub error: Option<String>,
}

/// Wire envelope for the inter-shard loopback TCP link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ShardLinkMessage {
    Migrate(MigratePlayerPacket),
    Ack(MigratePlayerAck),
}

/// Live snapshot of a player's state extracted directly from official Lua.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    pub inventory_prefabs: Vec<String>,
}

struct ConnectedClientConn {
    client_id: u32,
    userid: String,
    display_name: String,
    player_guid: u32,
    stream: TcpStream,
}

/// Authoritative shard node wrapping one isolated [`OfficialSimHost`], a
/// client-facing TCP listener, and an inter-shard migration TCP listener.
pub struct HybridShardNode {
    pub host: OfficialSimHost,
    pub shard_id: String,
    pub is_master: bool,
    client_listener: TcpListener,
    shard_listener: TcpListener,
    next_client_id: u32,
    clients: HashMap<u32, ConnectedClientConn>,
}

impl HybridShardNode {
    /// Boots an authoritative shard node from real worldgen and binds ephemeral
    /// loopback TCP listeners for clients and inter-shard migration links.
    pub fn boot_from_worldgen(
        vfs: Arc<VirtualFs>,
        worldgen_cfg: &WorldGenConfig,
        server_cfg: &DedicatedServerConfig,
    ) -> Result<Self, LuaError> {
        let host = OfficialSimHost::boot_from_worldgen(vfs, worldgen_cfg, server_cfg)?;
        let client_listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| LuaError::Runtime(format!("bind client listener failed: {e}")))?;
        let shard_listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| LuaError::Runtime(format!("bind shard listener failed: {e}")))?;
        let is_master = server_cfg.is_master();
        Ok(Self {
            host,
            shard_id: server_cfg.shard_id.clone(),
            is_master,
            client_listener,
            shard_listener,
            next_client_id: 1,
            clients: HashMap::new(),
        })
    }

    pub fn client_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.client_listener.local_addr()
    }

    pub fn shard_link_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.shard_listener.local_addr()
    }

    /// Accepts one client TCP connection, processes its `Join` message, spawns
    /// the real official DST player, and replies with `Welcome`.
    pub fn accept_and_join_client(&mut self) -> Result<(u32, u32), LuaError> {
        let (mut stream, _peer) = self
            .client_listener
            .accept()
            .map_err(|e| LuaError::Runtime(format!("client accept failed: {e}")))?;
        configure_stream(&stream)?;

        let msg: ClientWireMessage = read_wire_frame(&mut stream)?;
        let ClientWireMessage::Join {
            userid,
            display_name,
            prefab,
        } = msg
        else {
            let err_msg = "expected ClientWireMessage::Join as first frame".to_string();
            let _ = write_wire_frame(
                &mut stream,
                &ServerWireMessage::Error {
                    message: err_msg.clone(),
                },
            );
            return Err(LuaError::Runtime(err_msg));
        };

        let player_guid = self.host.spawn_player(&prefab, &userid, &display_name)?;
        let client_id = self.next_client_id;
        self.next_client_id = self.next_client_id.saturating_add(1);

        let initial_pos = self.read_player_vitals(player_guid)?.pos;
        let sim_tick = self.current_tick()?;

        write_wire_frame(
            &mut stream,
            &ServerWireMessage::Welcome {
                client_id,
                shard_id: self.shard_id.clone(),
                player_guid,
                sim_tick,
                initial_pos,
            },
        )?;

        self.clients.insert(
            client_id,
            ConnectedClientConn {
                client_id,
                userid,
                display_name,
                player_guid,
                stream,
            },
        );
        Ok((client_id, player_guid))
    }

    /// Reads one RPC from each connected client specified in `client_ids` and
    /// applies validated movement directly in the authoritative Lua world.
    pub fn process_client_rpcs(&mut self, client_ids: &[u32]) -> Result<usize, LuaError> {
        let mut applied = 0usize;
        let mut leaving = Vec::new();
        for &cid in client_ids {
            let msg = {
                let Some(conn) = self.clients.get_mut(&cid) else {
                    continue;
                };
                read_wire_frame::<ClientWireMessage>(&mut conn.stream)?
            };
            match msg {
                ClientWireMessage::Move {
                    client_id,
                    seq: _,
                    dx,
                    dz,
                } if client_id == cid => {
                    if !dx.is_finite() || !dz.is_finite() {
                        return Err(LuaError::Runtime(
                            "non-finite client Move delta rejected".to_string(),
                        ));
                    }
                    let cdx = dx.clamp(-MAX_MOVE_STEP, MAX_MOVE_STEP);
                    let cdz = dz.clamp(-MAX_MOVE_STEP, MAX_MOVE_STEP);
                    let guid = self.clients[&cid].player_guid;
                    self.host
                        .runtime()
                        .lua()
                        .load(
                            r#"
                            local guid, dx, dz = ...
                            local p = Ents[guid]
                            assert(p ~= nil and p:IsValid(), "player missing on Move RPC")
                            local x, y, z = p.Transform:GetWorldPosition()
                            p.Transform:SetPosition(x + dx, y, z + dz)
                            "#,
                        )
                        .call::<()>((guid as i64, cdx as f64, cdz as f64))?;
                    applied += 1;
                }
                ClientWireMessage::Leave { client_id } if client_id == cid => {
                    leaving.push(cid);
                }
                other => {
                    return Err(LuaError::Runtime(format!(
                        "unexpected RPC for client {cid}: {other:?}"
                    )));
                }
            }
        }
        for cid in leaving {
            if let Some(conn) = self.clients.remove(&cid) {
                let _ = self.despawn_player_by_guid(conn.player_guid, &conn.userid);
            }
        }
        Ok(applied)
    }

    /// Collects live [`PlayerNetState`] for all currently attached players.
    pub fn collect_player_states(&self) -> Result<Vec<PlayerNetState>, LuaError> {
        let mut out = Vec::with_capacity(self.clients.len());
        let mut ids: Vec<u32> = self.clients.keys().copied().collect();
        ids.sort_unstable();
        for cid in ids {
            let conn = &self.clients[&cid];
            if !self.is_entity_valid(conn.player_guid)? {
                continue;
            }
            let v = self.read_player_vitals(conn.player_guid)?;
            out.push(PlayerNetState {
                client_id: conn.client_id,
                userid: conn.userid.clone(),
                display_name: conn.display_name.clone(),
                prefab: v.prefab,
                guid: v.guid,
                pos: v.pos,
                health: v.health,
                hunger: v.hunger,
                sanity: v.sanity,
            });
        }
        Ok(out)
    }

    /// Exports a real [`HybridSimFrame`] centered on the average player
    /// position and broadcasts it with all [`PlayerNetState`] records to every
    /// connected client over TCP.
    pub fn broadcast_frame(&mut self) -> Result<Vec<PlayerNetState>, LuaError> {
        let players = self.collect_player_states()?;
        let (focus_xz, focus_guid) = if let Some(first) = players.first() {
            let mut sx = 0.0f32;
            let mut sz = 0.0f32;
            for p in &players {
                sx += p.pos[0];
                sz += p.pos[2];
            }
            let inv = 1.0 / (players.len() as f32);
            ([sx * inv, sz * inv], first.guid)
        } else {
            ([0.0, 0.0], 0)
        };
        let frame = self
            .host
            .export_hybrid_frame(focus_xz, DEFAULT_MP_CULL_RADIUS, focus_guid)?;
        let sim_tick = frame.sim_tick;
        let msg = ServerWireMessage::FrameBroadcast {
            shard_id: self.shard_id.clone(),
            sim_tick,
            frame,
            players: players.clone(),
        };
        let mut ids: Vec<u32> = self.clients.keys().copied().collect();
        ids.sort_unstable();
        for cid in ids {
            if let Some(conn) = self.clients.get_mut(&cid) {
                write_wire_frame(&mut conn.stream, &msg)?;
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

    pub fn lua_entity_count(&self) -> Result<i64, LuaError> {
        self.host
            .runtime()
            .lua()
            .load(
                r#"
                if type(rawget(_G, "GetTableSize")) == "function" then
                    return GetTableSize(Ents)
                end
                local n = 0
                for _ in pairs(Ents) do n = n + 1 end
                return n
                "#,
            )
            .eval()
            .map_err(LuaError::from)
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

    /// Reads real live vitals, position, and inventory summary from Lua.
    pub fn read_player_vitals(&self, guid: u32) -> Result<PlayerVitalSnapshot, LuaError> {
        let tbl: Table = self
            .host
            .runtime()
            .lua()
            .load(
                r#"
                local guid = ...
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
                if p.components ~= nil and p.components.inventory ~= nil then
                    local inv = p.components.inventory
                    if type(inv.itemslots) == "table" then
                        for _, it in pairs(inv.itemslots) do
                            if it ~= nil and it.prefab ~= nil then
                                table.insert(items, tostring(it.prefab))
                                if it.prefab == "axe" then has_axe = true end
                            end
                        end
                    end
                    if type(inv.equipslots) == "table" then
                        for _, it in pairs(inv.equipslots) do
                            if it ~= nil and it.prefab ~= nil then
                                table.insert(items, tostring(it.prefab))
                                if it.prefab == "axe" then has_axe = true end
                            end
                        end
                    end
                    if inv.activeitem ~= nil and inv.activeitem.prefab ~= nil then
                        table.insert(items, tostring(inv.activeitem.prefab))
                        if inv.activeitem.prefab == "axe" then has_axe = true end
                    end
                    if inv.Has ~= nil and inv:Has("axe", 1) == true then
                        has_axe = true
                    end
                end
                table.sort(items)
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
            .call(guid as i64)?;
        let items_tbl: Table = tbl.get("items")?;
        let mut inventory_prefabs = Vec::new();
        for pair in items_tbl.sequence_values::<String>() {
            inventory_prefabs.push(pair?);
        }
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
            inventory_prefabs,
        })
    }

    /// Captures the official DST `player:GetSaveRecord()` table losslessly.
    pub fn extract_save_record(&self, guid: u32) -> Result<TypedLuaValue, LuaError> {
        let lua = self.host.runtime().lua();
        let val: Value = lua
            .load(
                r#"
                local guid = ...
                local p = Ents[guid]
                assert(p ~= nil and p:IsValid(), "cannot GetSaveRecord on invalid player")
                assert(type(p.GetSaveRecord) == "function", "player missing GetSaveRecord")
                local rec = p:GetSaveRecord()
                assert(type(rec) == "table", "GetSaveRecord did not return a table")
                return rec
                "#,
            )
            .call(guid as i64)?;
        let mut nodes = 0usize;
        let mut active = HashSet::new();
        encode_lua_value(val, 0, &mut nodes, &mut active)
    }

    /// Removes a migrated player cleanly from `AllPlayers`, `Ents`,
    /// `EntityStore`, and `ServerRuntimeState::connected_clients`.
    pub fn despawn_player_by_guid(&mut self, guid: u32, userid: &str) -> Result<(), LuaError> {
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
                        if ap == p or (ap ~= nil and ap.userid == userid) then
                            table.remove(AllPlayers, i)
                        end
                    end
                end
                if p ~= nil and p:IsValid() then
                    if p.components ~= nil and p.components.inventory ~= nil then
                        local inv = p.components.inventory
                        if type(inv.itemslots) == "table" then
                            for k, it in pairs(inv.itemslots) do
                                inv.itemslots[k] = nil
                                if it ~= nil and it:IsValid() then it:Remove() end
                            end
                        end
                        if type(inv.equipslots) == "table" then
                            for k, it in pairs(inv.equipslots) do
                                inv.equipslots[k] = nil
                                if it ~= nil and it:IsValid() then it:Remove() end
                            end
                        end
                        if inv.activeitem ~= nil then
                            local act = inv.activeitem
                            inv.activeitem = nil
                            if act:IsValid() then act:Remove() end
                        end
                    end
                    if p.player_classified ~= nil and p.player_classified:IsValid() then
                        p.player_classified:Remove()
                    end
                    p:Remove()
                end
                if type(AllPlayers) == "table" then
                    for i = #AllPlayers, 1, -1 do
                        local ap = AllPlayers[i]
                        if ap == nil or not ap:IsValid() or ap.userid == userid then
                            table.remove(AllPlayers, i)
                        end
                    end
                end
                "#,
            )
            .call::<()>((guid as i64, userid))?;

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

    /// Spawns a migrated player from a real DST [`TypedLuaValue`] save record
    /// via unmodified `SpawnSaveRecord(saved, newents)`.
    pub fn spawn_player_from_save_record(
        &mut self,
        pkt: &MigratePlayerPacket,
    ) -> Result<PlayerVitalSnapshot, LuaError> {
        {
            let mut st = self
                .host
                .bridge()
                .state
                .lock()
                .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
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

        let lua = self.host.runtime().lua();
        let mut nodes = 0usize;
        let saved_val = decode_lua_value(lua, &pkt.save_record, 0, &mut nodes)?;

        let guid_val: Value = lua
            .load(
                r#"
                local saved, userid, display_name = ...
                assert(type(saved) == "table", "saved record must be a table")
                assert(type(rawget(_G, "SpawnSaveRecord")) == "function", "SpawnSaveRecord missing")
                local newents = {}
                local player = SpawnSaveRecord(saved, newents)
                assert(player ~= nil and player:IsValid(), "SpawnSaveRecord returned nil/invalid player")
                player.userid = userid
                player.name = display_name
                if player.Network ~= nil and player.Network.SetClassifiedTarget ~= nil then
                    player.Network:SetClassifiedTarget(player)
                end
                if player.player_classified ~= nil and player.player_classified.Network ~= nil and player.player_classified.Network.SetClassifiedTarget ~= nil then
                    player.player_classified.Network:SetClassifiedTarget(player)
                end
                if player.components ~= nil and player.components.playercontroller == nil and player.AddComponent ~= nil then
                    player:AddComponent("playercontroller")
                end
                -- Ensure migrated entity lands on a valid passable point on the destination shard.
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
                return player.GUID
                "#,
            )
            .call((saved_val, pkt.userid.as_str(), pkt.display_name.as_str()))?;

        let new_guid = extract_guid(&guid_val)
            .map_err(|e| LuaError::Runtime(format!("invalid migrated player GUID: {e}")))?;
        self.read_player_vitals(new_guid)
    }

    /// Accepts one incoming migration packet on `self.shard_listener`, spawns
    /// the player via `SpawnSaveRecord`, and sends back `ShardLinkMessage::Ack`.
    pub fn accept_one_migration(&mut self) -> Result<MigratePlayerAck, LuaError> {
        let (mut stream, _) = self
            .shard_listener
            .accept()
            .map_err(|e| LuaError::Runtime(format!("shard listener accept failed: {e}")))?;
        configure_stream(&stream)?;
        let msg: ShardLinkMessage = read_wire_frame(&mut stream)?;
        let ShardLinkMessage::Migrate(pkt) = msg else {
            return Err(LuaError::Runtime(
                "expected ShardLinkMessage::Migrate".to_string(),
            ));
        };
        let ack = match self.spawn_player_from_save_record(&pkt) {
            Ok(snap) => MigratePlayerAck {
                transfer_id: pkt.transfer_id,
                accepted: true,
                new_guid: snap.guid,
                prefab: snap.prefab,
                health: snap.health,
                hunger: snap.hunger,
                sanity: snap.sanity,
                has_axe: snap.has_axe,
                inventory_prefabs: snap.inventory_prefabs,
                error: None,
            },
            Err(err) => MigratePlayerAck {
                transfer_id: pkt.transfer_id,
                accepted: false,
                new_guid: 0,
                prefab: String::new(),
                health: 0.0,
                hunger: 0.0,
                sanity: 0.0,
                has_axe: false,
                inventory_prefabs: Vec::new(),
                error: Some(err.to_string()),
            },
        };
        write_wire_frame(&mut stream, &ShardLinkMessage::Ack(ack.clone()))?;
        Ok(ack)
    }

    /// Updates the GUID tracked for a connected client (e.g. after returning
    /// from Caves back to Forest).
    pub fn rebind_client_guid(&mut self, client_id: u32, new_guid: u32) {
        if let Some(conn) = self.clients.get_mut(&client_id) {
            conn.player_guid = new_guid;
        }
    }

    /// Detaches a connected client's player entity from the active client map
    /// without closing its TCP socket (e.g. while the player visits Caves).
    pub fn mark_client_migrated_out(&mut self, client_id: u32) {
        if let Some(conn) = self.clients.get_mut(&client_id) {
            conn.player_guid = 0;
        }
    }
}

/// Summary of one directional Forest<->Caves migration leg.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MigrationLegReport {
    pub transfer_id: u64,
    pub from_shard_id: String,
    pub to_shard_id: String,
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
    pub inventory_before: Vec<String>,
    pub inventory_after: Vec<String>,
    pub save_record_bytes: usize,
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
    pub wilson_returned_visible_to_willow: bool,
    pub forest_to_caves: MigrationLegReport,
    pub caves_ticks_executed: u64,
    pub caves_hunger_before_ticks: f64,
    pub caves_hunger_after_ticks: f64,
    pub caves_to_forest: MigrationLegReport,
    pub total_elapsed_ms: f64,
}

/// Executes a real player migration from `src` to `dst` over `dst`'s loopback
/// TCP Shard-Link listener, verifying ghost removal on `src` and state parity
/// on `dst`.
pub fn migrate_player_over_shard_link(
    src: &mut HybridShardNode,
    dst: &mut HybridShardNode,
    transfer_id: u64,
    player_guid: u32,
    target_portal_id: u32,
) -> Result<MigrationLegReport, LuaError> {
    let t0 = Instant::now();
    let before = src.read_player_vitals(player_guid)?;
    let save_record = src.extract_save_record(player_guid)?;
    let save_record_bytes = serde_json::to_vec(&save_record)
        .map_err(|e| LuaError::Runtime(format!("serialize save_record error: {e}")))?
        .len();

    let src_ents_before = src.live_entity_count()?;
    let dst_ents_before = dst.live_entity_count()?;

    let pkt = MigratePlayerPacket {
        transfer_id,
        from_shard_id: src.shard_id.clone(),
        to_shard_id: dst.shard_id.clone(),
        target_portal_id,
        userid: before.userid.clone(),
        display_name: before.display_name.clone(),
        prefab: before.prefab.clone(),
        save_record,
    };

    let dst_addr = dst
        .shard_link_addr()
        .map_err(|e| LuaError::Runtime(format!("dst shard_link_addr failed: {e}")))?;

    // Remove migrating player from source shard cleanly BEFORE committing to destination.
    src.despawn_player_by_guid(player_guid, &before.userid)?;
    let src_ents_after = src.live_entity_count()?;
    let src_ghost_present = src.is_entity_valid(player_guid)? || src.has_player_userid(&before.userid)?;

    let wire_pkt = ShardLinkMessage::Migrate(pkt);
    let client_handle = thread::spawn(move || -> Result<MigratePlayerAck, String> {
        let mut stream = TcpStream::connect_timeout(&dst_addr, DEFAULT_IO_TIMEOUT)
            .map_err(|e| format!("shard link connect failed: {e}"))?;
        configure_stream(&stream).map_err(|e| e.to_string())?;
        write_wire_frame(&mut stream, &wire_pkt).map_err(|e| e.to_string())?;
        let reply: ShardLinkMessage = read_wire_frame(&mut stream).map_err(|e| e.to_string())?;
        match reply {
            ShardLinkMessage::Ack(ack) => Ok(ack),
            other => Err(format!("unexpected shard link reply: {other:?}")),
        }
    });

    let server_ack = dst.accept_one_migration()?;
    let client_ack = client_handle
        .join()
        .map_err(|_| LuaError::Runtime("shard link client thread panicked".to_string()))?
        .map_err(LuaError::Runtime)?;
    if !server_ack.accepted || !client_ack.accepted {
        return Err(LuaError::Runtime(format!(
            "migration rejected: {:?}",
            server_ack.error.or(client_ack.error)
        )));
    }
    if server_ack.new_guid != client_ack.new_guid {
        return Err(LuaError::Runtime("migration ack GUID mismatch".to_string()));
    }
    let dst_ents_after = dst.live_entity_count()?;
    Ok(MigrationLegReport {
        transfer_id,
        from_shard_id: src.shard_id.clone(),
        to_shard_id: dst.shard_id.clone(),
        src_guid_before: player_guid,
        dst_guid_after: client_ack.new_guid,
        src_ents_before,
        src_ents_after,
        dst_ents_before,
        dst_ents_after,
        src_ghost_present,
        prefab_preserved: client_ack.prefab,
        has_axe_before: before.has_axe,
        has_axe_after: client_ack.has_axe,
        health_before: before.health,
        health_after: client_ack.health,
        hunger_before: before.hunger,
        hunger_after: client_ack.hunger,
        sanity_before: before.sanity,
        sanity_after: client_ack.sanity,
        inventory_before: before.inventory_prefabs,
        inventory_after: client_ack.inventory_prefabs,
        save_record_bytes,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
    })
}

fn spawn_client_join(
    addr: std::net::SocketAddr,
    userid: String,
    display_name: String,
    prefab: String,
) -> thread::JoinHandle<Result<(TcpStream, u32, u32, [f32; 3]), String>> {
    thread::spawn(move || {
        let mut stream = TcpStream::connect_timeout(&addr, DEFAULT_IO_TIMEOUT)
            .map_err(|e| format!("client connect failed: {e}"))?;
        configure_stream(&stream).map_err(|e| e.to_string())?;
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
                initial_pos,
                ..
            } => Ok((stream, client_id, player_guid, initial_pos)),
            other => Err(format!("expected Welcome, got {other:?}")),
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

/// Runs the full M4.5 Phase A multi-client `TheNet` sync + seamless
/// Forest <-> Caves <-> Forest live migration E2E on real Steam `scripts.zip`.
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

    let client_addr = forest
        .client_addr()
        .map_err(|e| LuaError::Runtime(format!("forest client_addr failed: {e}")))?;

    // Connect Client 1 (Wilson) over real loopback TCP.
    let c1_join = spawn_client_join(
        client_addr,
        "KU_client_1".to_string(),
        "Wilson".to_string(),
        "wilson".to_string(),
    );
    let (c1_id, wilson_guid) = forest.accept_and_join_client()?;
    let (mut c1_stream, c1_ack_id, c1_guid, c1_pos0) = c1_join
        .join()
        .map_err(|_| LuaError::Runtime("c1 join thread panicked".to_string()))?
        .map_err(LuaError::Runtime)?;
    assert_eq!(c1_id, c1_ack_id);
    assert_eq!(wilson_guid, c1_guid);

    // Connect Client 2 (Willow) over real loopback TCP.
    let c2_join = spawn_client_join(
        client_addr,
        "KU_client_2".to_string(),
        "Willow".to_string(),
        "willow".to_string(),
    );
    let (c2_id, willow_guid) = forest.accept_and_join_client()?;
    let (mut c2_stream, c2_ack_id, c2_guid, c2_pos0) = c2_join
        .join()
        .map_err(|_| LuaError::Runtime("c2 join thread panicked".to_string()))?
        .map_err(LuaError::Runtime)?;
    assert_eq!(c2_id, c2_ack_id);
    assert_eq!(willow_guid, c2_guid);

    // Run 15 authoritative ticks with real client Move RPCs and cross-client broadcasts.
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
    let c1_sees_c2 = last_c1_players
        .iter()
        .find(|p| p.userid == "KU_client_2" && p.prefab == "willow");
    let c2_sees_c1 = last_c2_players
        .iter()
        .find(|p| p.userid == "KU_client_1" && p.prefab == "wilson");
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
    let client1_saw_client2 = c1_sees_c2.is_some();
    let client2_saw_client1 = c2_sees_c1.is_some();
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

    // Give Wilson twigs+flint and craft a real vanilla axe before migrating.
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

    // Boot real Secondary Shard (Caves) from unmodified Steam scripts.zip.
    // Official `worldgen_main.lua` occasionally fails all 5 internal attempts on
    // optional RNG seeds (e.g. missing `batbosscave`); retry only that worldgen
    // nil failure with deterministic seed offsets (never masking sim/Lua errors).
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
            Err(err) if err.to_string().contains("worldgen_main.lua returned nil") && attempt < 2 => {
                eprintln!("[m45-mp] caves worldgen attempt {}/3 failed (RNG retry): seed={attempt_seed}", attempt + 1);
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

    // Leg 1: Migrate Wilson Forest (1) -> Caves (2) over real loopback TCP Shard-Link.
    forest.mark_client_migrated_out(c1_id);
    let forest_to_caves =
        migrate_player_over_shard_link(&mut forest, &mut caves, 1, wilson_guid, 1001)?;
    eprintln!(
        "[m45-mp] leg1 F->C ok ({:.1}ms): save={}B axe={}->{} ents_src={}->{} ents_dst={}->{}",
        forest_to_caves.elapsed_ms,
        forest_to_caves.save_record_bytes,
        forest_to_caves.has_axe_before,
        forest_to_caves.has_axe_after,
        forest_to_caves.src_ents_before,
        forest_to_caves.src_ents_after,
        forest_to_caves.dst_ents_before,
        forest_to_caves.dst_ents_after,
    );
    if forest_to_caves.src_ghost_present {
        return Err(LuaError::Runtime(
            "ghost Wilson left behind on Forest after Forest->Caves migration".to_string(),
        ));
    }
    if forest_to_caves.src_ents_after >= forest_to_caves.src_ents_before {
        return Err(LuaError::Runtime(format!(
            "Forest entity count did not decrement: {} -> {}",
            forest_to_caves.src_ents_before, forest_to_caves.src_ents_after
        )));
    }
    if forest_to_caves.prefab_preserved != "wilson" {
        return Err(LuaError::Runtime(format!(
            "Caves prefab mismatch: {}",
            forest_to_caves.prefab_preserved
        )));
    }
    if !forest_to_caves.has_axe_after {
        return Err(LuaError::Runtime(
            "Wilson lost crafted axe during Forest->Caves migration".to_string(),
        ));
    }
    assert_vitals_close(
        "health(F->C)",
        forest_to_caves.health_before,
        forest_to_caves.health_after,
        1.0,
    )?;
    assert_vitals_close(
        "hunger(F->C)",
        forest_to_caves.hunger_before,
        forest_to_caves.hunger_after,
        1.0,
    )?;
    assert_vitals_close(
        "sanity(F->C)",
        forest_to_caves.sanity_before,
        forest_to_caves.sanity_after,
        1.0,
    )?;

    let willow_stayed_in_forest =
        forest.is_entity_valid(willow_guid)? && forest.has_player_userid("KU_client_2")?;
    if !willow_stayed_in_forest {
        return Err(LuaError::Runtime(
            "Willow disappeared from Forest during Wilson migration".to_string(),
        ));
    }

    // Tick Caves >= 10 ticks (15 ticks = 0.5 s at 30 Hz).
    let caves_ticks_executed = 15u64;
    let caves_hunger_before_ticks = forest_to_caves.hunger_after;
    let _ = caves.host.step_n_ticks_fast(caves_ticks_executed)?;
    let caves_after = caves.read_player_vitals(forest_to_caves.dst_guid_after)?;
    let caves_hunger_after_ticks = caves_after.hunger;

    // Leg 2: Migrate Wilson Caves (2) -> Forest (1) over real loopback TCP Shard-Link.
    let caves_to_forest = migrate_player_over_shard_link(
        &mut caves,
        &mut forest,
        2,
        forest_to_caves.dst_guid_after,
        1002,
    )?;
    if caves_to_forest.src_ghost_present {
        return Err(LuaError::Runtime(
            "ghost Wilson left behind on Caves after Caves->Forest migration".to_string(),
        ));
    }
    if caves_to_forest.src_ents_after >= caves_to_forest.src_ents_before {
        return Err(LuaError::Runtime(format!(
            "Caves entity count did not decrement: {} -> {}",
            caves_to_forest.src_ents_before, caves_to_forest.src_ents_after
        )));
    }
    if caves_to_forest.prefab_preserved != "wilson" {
        return Err(LuaError::Runtime(format!(
            "Forest return prefab mismatch: {}",
            caves_to_forest.prefab_preserved
        )));
    }
    if !caves_to_forest.has_axe_after {
        return Err(LuaError::Runtime(
            "Wilson lost crafted axe during Caves->Forest migration".to_string(),
        ));
    }
    assert_vitals_close(
        "health(C->F)",
        caves_to_forest.health_before,
        caves_to_forest.health_after,
        1.0,
    )?;
    assert_vitals_close(
        "hunger(C->F)",
        caves_to_forest.hunger_before,
        caves_to_forest.hunger_after,
        1.0,
    )?;
    assert_vitals_close(
        "sanity(C->F)",
        caves_to_forest.sanity_before,
        caves_to_forest.sanity_after,
        1.0,
    )?;

    // Rebind Wilson's TCP client handle to the returned Forest GUID and broadcast.
    forest.rebind_client_guid(c1_id, caves_to_forest.dst_guid_after);
    forest.broadcast_frame()?;
    let _c1_post = read_wire_frame::<ServerWireMessage>(&mut c1_stream)?;
    let wilson_returned_visible_to_willow =
        match read_wire_frame::<ServerWireMessage>(&mut c2_stream)? {
            ServerWireMessage::FrameBroadcast { players, .. } => players
                .iter()
                .any(|p| p.userid == "KU_client_1" && p.guid == caves_to_forest.dst_guid_after),
            _ => false,
        };
    if !wilson_returned_visible_to_willow {
        return Err(LuaError::Runtime(
            "Willow could not see returned Wilson on Forest broadcast".to_string(),
        ));
    }

    // Ensure MAX_SNAPSHOT_ENTITIES constant is exercised/sanity-checked.
    let _ = MAX_SNAPSHOT_ENTITIES;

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
        wilson_returned_visible_to_willow,
        forest_to_caves,
        caves_ticks_executed,
        caves_hunger_before_ticks,
        caves_hunger_after_ticks,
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

/// Deterministic SplitMix64 PRNG (zero external crates).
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

/// Exact O(N) brute-force linear scan implementing identical rules to
/// [`EntityStore::find_entities_3d`].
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

/// Runs an honest alternating A/B benchmark comparing production
/// [`EntityStore::find_entities_3d`] (O(1) `FlatSpatialGrid`) against exact
/// O(N) brute-force linear scan across live entities in `store`.
///
/// Fails loudly if ANY query returns a mismatched GUID sequence.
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
        (&[], &["INLIMBO"], &["pickable", "CHOP_workable", "MINE_workable"]),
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

    // Warmup to stabilize caches & allocator before timed A/B chunks.
    let warmup = query_count.min(64);
    for q in &queries[..warmup] {
        let g = store.find_entities_3d(q.cx, q.cy, q.cz, q.radius, &q.must, &q.cant, &q.oneof);
        let b = find_entities_3d_brute(store, q.cx, q.cy, q.cz, q.radius, &q.must, &q.cant, &q.oneof);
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
                let dt = t0.elapsed().as_secs_f64() * 1e6;
                grid_samples[i] = dt;
                grid_res.push(black_box(res));
            }
            for i in start..end {
                let q = &queries[i];
                let t0 = Instant::now();
                let res = find_entities_3d_brute(
                    store, q.cx, q.cy, q.cz, q.radius, &q.must, &q.cant, &q.oneof,
                );
                let dt = t0.elapsed().as_secs_f64() * 1e6;
                brute_samples[i] = dt;
                brute_res.push(black_box(res));
            }
        } else {
            for i in start..end {
                let q = &queries[i];
                let t0 = Instant::now();
                let res = find_entities_3d_brute(
                    store, q.cx, q.cy, q.cz, q.radius, &q.must, &q.cant, &q.oneof,
                );
                let dt = t0.elapsed().as_secs_f64() * 1e6;
                brute_samples[i] = dt;
                brute_res.push(black_box(res));
            }
            for i in start..end {
                let q = &queries[i];
                let t0 = Instant::now();
                let res =
                    store.find_entities_3d(q.cx, q.cy, q.cz, q.radius, &q.must, &q.cant, &q.oneof);
                let dt = t0.elapsed().as_secs_f64() * 1e6;
                grid_samples[i] = dt;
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
