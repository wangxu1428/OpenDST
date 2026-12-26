//! Pure-Rust, zero-unsafe UDP LAN server discovery protocol and lobby beacons.
//!
//! Wire format (`ODSD` magic, v1, strict CRC32, max 512 B MTU):
//! `magic(4) + version(1) + kind(1) + crc32(4) + payload(...)`.
//! CRC32 covers `[magic, version, kind, payload]`.

use crc32fast::Hasher;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};
use thiserror::Error;

pub const LAN_DISCOVERY_MAGIC: [u8; 4] = *b"ODSD";
pub const LAN_DISCOVERY_VERSION: u8 = 1;
pub const LAN_DISCOVERY_DEFAULT_PORT: u16 = 11_009;
pub const LAN_DISCOVERY_MAX_PACKET: usize = 512;
pub const LAN_DISCOVERY_HEADER_SIZE: usize = 10;
pub const LAN_MAX_SERVER_NAME_BYTES: usize = 48;
pub const LAN_MAX_SCENARIO_NAME_BYTES: usize = 24;
pub const LAN_PROBE_PAYLOAD_SIZE: usize = 9;
pub const LAN_ANNOUNCE_FIXED_PAYLOAD_SIZE: usize = 22;

pub const LAN_DEFAULT_TTL: Duration = Duration::from_secs(10);
pub const LAN_DEFAULT_RATE_WINDOW: Duration = Duration::from_secs(1);
pub const LAN_DEFAULT_MAX_REPLIES_PER_WINDOW: u32 = 32;
pub const LAN_DEFAULT_MAX_REPLIES_PER_IP: u32 = 4;

const KIND_PROBE: u8 = 1;
const KIND_ANNOUNCE: u8 = 2;
const FLAG_CAVES_LINKED: u8 = 1 << 0;
const FLAG_HAS_PASSWORD: u8 = 1 << 1;
const ALLOWED_FLAGS_MASK: u8 = FLAG_CAVES_LINKED | FLAG_HAS_PASSWORD;
const LAN_MAX_TRACKED_IPS: usize = 256;
const LAN_MAX_PENDING_PROBES: usize = 64;
const LAN_MAX_POLL_DATAGRAMS: usize = 64;
pub const LAN_MAX_DISCOVERED_SERVERS: usize = 256;
pub const LAN_MAX_SERVERS_PER_IP: usize = 8;
const WSAEMSGSIZE: i32 = 10_040;
const WSAECONNRESET: i32 = 10_054;
const WSAEADDRNOTAVAIL: i32 = 10_049;
const WSAENETUNREACH: i32 = 10_051;
const WSAEHOSTUNREACH: i32 = 10_065;
const LINUX_EADDRNOTAVAIL: i32 = 99;
const LINUX_ENETUNREACH: i32 = 101;
const LINUX_EHOSTUNREACH: i32 = 113;

/// Return `true` for transient/recoverable UDP errors (`WouldBlock`, `Interrupted`,
/// `ConnectionReset`, and Windows ICMP port-unreachable `WSAECONNRESET = 10054`).
pub fn is_recoverable_udp_err(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        ErrorKind::WouldBlock | ErrorKind::Interrupted | ErrorKind::ConnectionReset
    ) || err.raw_os_error() == Some(WSAECONNRESET)
}

fn is_non_fatal_send_err(err: &std::io::Error) -> bool {
    is_recoverable_udp_err(err)
        || err.kind() == ErrorKind::AddrNotAvailable
        || matches!(
            err.raw_os_error(),
            Some(
                WSAEADDRNOTAVAIL
                    | WSAENETUNREACH
                    | WSAEHOSTUNREACH
                    | LINUX_EADDRNOTAVAIL
                    | LINUX_ENETUNREACH
                    | LINUX_EHOSTUNREACH
            )
        )
}

#[derive(Debug, Error)]
pub enum LanDiscoveryError {
    #[error("LAN discovery IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("discovery packet too short ({0} < {LAN_DISCOVERY_HEADER_SIZE})")]
    PacketTooShort(usize),
    #[error("discovery packet exceeds max MTU ({0} > {LAN_DISCOVERY_MAX_PACKET})")]
    PacketTooLarge(usize),
    #[error("invalid discovery magic")]
    BadMagic,
    #[error("unsupported discovery version: {0}")]
    BadVersion(u8),
    #[error("unknown discovery packet kind: {0}")]
    UnknownKind(u8),
    #[error("discovery CRC32 mismatch (got={got:#010x}, want={want:#010x})")]
    CrcMismatch { got: u32, want: u32 },
    #[error("invalid discovery payload: {0}")]
    BadPayload(String),
}

/// Client discovery probe query sent over LAN broadcast or unicast UDP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanProbePacket {
    pub nonce: u64,
    pub protocol_version: u8,
}

impl LanProbePacket {
    /// Create a probe packet using the current discovery protocol version.
    pub const fn new(nonce: u64) -> Self {
        Self {
            nonce,
            protocol_version: LAN_DISCOVERY_VERSION,
        }
    }

    /// Encode this probe into a CRC32-protected `ODSD` UDP datagram.
    pub fn encode(&self) -> Vec<u8> {
        let mut payload = [0u8; LAN_PROBE_PAYLOAD_SIZE];
        payload[0..8].copy_from_slice(&self.nonce.to_le_bytes());
        payload[8] = self.protocol_version;
        frame_packet(KIND_PROBE, &payload)
    }

    /// Strictly decode and verify a `LanProbePacket` datagram.
    pub fn decode(bytes: &[u8]) -> Result<Self, LanDiscoveryError> {
        let (kind, payload) = unframe_packet(bytes)?;
        if kind != KIND_PROBE {
            return Err(LanDiscoveryError::UnknownKind(kind));
        }
        Self::decode_payload(payload)
    }

    fn decode_payload(payload: &[u8]) -> Result<Self, LanDiscoveryError> {
        if payload.len() != LAN_PROBE_PAYLOAD_SIZE {
            return Err(LanDiscoveryError::BadPayload(format!(
                "expected probe payload {LAN_PROBE_PAYLOAD_SIZE} bytes, got {}",
                payload.len()
            )));
        }
        let mut nonce_bytes = [0u8; 8];
        nonce_bytes.copy_from_slice(&payload[0..8]);
        Ok(Self {
            nonce: u64::from_le_bytes(nonce_bytes),
            protocol_version: payload[8],
        })
    }
}

/// Server discovery reply or unsolicited LAN lobby beacon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanAnnouncePacket {
    pub nonce: u64,
    pub game_port: u16,
    pub server_name: String,
    pub scenario_name: String,
    pub players_online: u16,
    pub max_players: u16,
    pub world_day: u32,
    pub season_id: u8,
    pub caves_linked: bool,
    pub has_password: bool,
}

impl LanAnnouncePacket {
    /// Encode this announcement into a CRC32-protected `ODSD` datagram (<= 512 B).
    ///
    /// `server_name` and `scenario_name` are safely truncated on UTF-8 char boundaries
    /// to 48 bytes and 24 bytes respectively.
    pub fn encode(&self) -> Result<Vec<u8>, LanDiscoveryError> {
        if self.game_port == 0 {
            return Err(LanDiscoveryError::BadPayload(
                "game_port must be nonzero".to_string(),
            ));
        }
        if self.season_id > 3 {
            return Err(LanDiscoveryError::BadPayload(format!(
                "season_id out of range: {}",
                self.season_id
            )));
        }

        let name = truncate_utf8_bytes(&self.server_name, LAN_MAX_SERVER_NAME_BYTES);
        let scenario = truncate_utf8_bytes(&self.scenario_name, LAN_MAX_SCENARIO_NAME_BYTES);
        let mut flags = 0u8;
        if self.caves_linked {
            flags |= FLAG_CAVES_LINKED;
        }
        if self.has_password {
            flags |= FLAG_HAS_PASSWORD;
        }

        let mut payload =
            Vec::with_capacity(LAN_ANNOUNCE_FIXED_PAYLOAD_SIZE + name.len() + scenario.len());
        payload.extend_from_slice(&self.nonce.to_le_bytes());
        payload.extend_from_slice(&self.game_port.to_le_bytes());
        payload.extend_from_slice(&self.players_online.to_le_bytes());
        payload.extend_from_slice(&self.max_players.to_le_bytes());
        payload.extend_from_slice(&self.world_day.to_le_bytes());
        payload.push(self.season_id);
        payload.push(flags);
        payload.push(name.len() as u8);
        payload.extend_from_slice(name.as_bytes());
        payload.push(scenario.len() as u8);
        payload.extend_from_slice(scenario.as_bytes());

        let pkt = frame_packet(KIND_ANNOUNCE, &payload);
        if pkt.len() > LAN_DISCOVERY_MAX_PACKET {
            return Err(LanDiscoveryError::PacketTooLarge(pkt.len()));
        }
        Ok(pkt)
    }

    /// Strictly decode and verify a `LanAnnouncePacket` datagram.
    pub fn decode(bytes: &[u8]) -> Result<Self, LanDiscoveryError> {
        let (kind, payload) = unframe_packet(bytes)?;
        if kind != KIND_ANNOUNCE {
            return Err(LanDiscoveryError::UnknownKind(kind));
        }
        Self::decode_payload(payload)
    }

    fn decode_payload(payload: &[u8]) -> Result<Self, LanDiscoveryError> {
        if payload.len() < LAN_ANNOUNCE_FIXED_PAYLOAD_SIZE {
            return Err(LanDiscoveryError::BadPayload(format!(
                "announce payload too short: {} < {LAN_ANNOUNCE_FIXED_PAYLOAD_SIZE}",
                payload.len()
            )));
        }

        let nonce = u64::from_le_bytes(payload[0..8].try_into().expect("slice len 8"));
        let game_port = u16::from_le_bytes(payload[8..10].try_into().expect("slice len 2"));
        let players_online = u16::from_le_bytes(payload[10..12].try_into().expect("slice len 2"));
        let max_players = u16::from_le_bytes(payload[12..14].try_into().expect("slice len 2"));
        let world_day = u32::from_le_bytes(payload[14..18].try_into().expect("slice len 4"));
        let season_id = payload[18];
        let flags = payload[19];

        if game_port == 0 {
            return Err(LanDiscoveryError::BadPayload(
                "game_port must be nonzero".to_string(),
            ));
        }
        if season_id > 3 {
            return Err(LanDiscoveryError::BadPayload(format!(
                "season_id out of range: {season_id}"
            )));
        }
        if flags & !ALLOWED_FLAGS_MASK != 0 {
            return Err(LanDiscoveryError::BadPayload(format!(
                "unknown announce flag bits: {flags:#04x}"
            )));
        }

        let name_len = payload[20] as usize;
        if name_len > LAN_MAX_SERVER_NAME_BYTES {
            return Err(LanDiscoveryError::BadPayload(format!(
                "server_name exceeds {LAN_MAX_SERVER_NAME_BYTES} bytes: {name_len}"
            )));
        }
        let name_start = 21;
        let name_end = name_start + name_len;
        if name_end >= payload.len() {
            return Err(LanDiscoveryError::BadPayload(
                "truncated server_name or missing scenario_name length".to_string(),
            ));
        }
        let server_name = std::str::from_utf8(&payload[name_start..name_end])
            .map_err(|e| LanDiscoveryError::BadPayload(format!("invalid server_name utf8: {e}")))?
            .to_string();

        let scenario_len = payload[name_end] as usize;
        if scenario_len > LAN_MAX_SCENARIO_NAME_BYTES {
            return Err(LanDiscoveryError::BadPayload(format!(
                "scenario_name exceeds {LAN_MAX_SCENARIO_NAME_BYTES} bytes: {scenario_len}"
            )));
        }
        let scenario_start = name_end + 1;
        let scenario_end = scenario_start + scenario_len;
        if scenario_end != payload.len() {
            return Err(LanDiscoveryError::BadPayload(format!(
                "announce length mismatch: expected {scenario_end}, got {}",
                payload.len()
            )));
        }
        let scenario_name = std::str::from_utf8(&payload[scenario_start..scenario_end])
            .map_err(|e| LanDiscoveryError::BadPayload(format!("invalid scenario_name utf8: {e}")))?
            .to_string();

        Ok(Self {
            nonce,
            game_port,
            server_name,
            scenario_name,
            players_online,
            max_players,
            world_day,
            season_id,
            caves_linked: (flags & FLAG_CAVES_LINKED) != 0,
            has_password: (flags & FLAG_HAS_PASSWORD) != 0,
        })
    }
}

/// Decoded union of LAN discovery frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanDiscoveryPacket {
    Probe(LanProbePacket),
    Announce(LanAnnouncePacket),
}

impl LanDiscoveryPacket {
    /// Strictly decode any valid `ODSD` discovery frame.
    pub fn decode(bytes: &[u8]) -> Result<Self, LanDiscoveryError> {
        let (kind, payload) = unframe_packet(bytes)?;
        match kind {
            KIND_PROBE => Ok(Self::Probe(LanProbePacket::decode_payload(payload)?)),
            KIND_ANNOUNCE => Ok(Self::Announce(LanAnnouncePacket::decode_payload(payload)?)),
            other => Err(LanDiscoveryError::UnknownKind(other)),
        }
    }
}

/// Server metadata advertised by [`LanBeaconResponder`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanBeaconInfo {
    pub game_port: u16,
    pub server_name: String,
    pub scenario_name: String,
    pub players_online: u16,
    pub max_players: u16,
    pub world_day: u32,
    pub season_id: u8,
    pub caves_linked: bool,
    pub has_password: bool,
}

impl LanBeaconInfo {
    /// Build a reply or beacon announcement carrying the supplied nonce.
    pub fn to_announce(&self, nonce: u64) -> LanAnnouncePacket {
        LanAnnouncePacket {
            nonce,
            game_port: self.game_port,
            server_name: self.server_name.clone(),
            scenario_name: self.scenario_name.clone(),
            players_online: self.players_online,
            max_players: self.max_players,
            world_day: self.world_day,
            season_id: self.season_id,
            caves_linked: self.caves_linked,
            has_password: self.has_password,
        }
    }
}

/// Diagnostic counters for [`LanBeaconResponder`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LanResponderStats {
    pub probes_received: u64,
    pub replies_sent: u64,
    pub beacons_sent: u64,
    pub malformed_dropped: u64,
    pub oversized_dropped: u64,
    pub version_mismatch_dropped: u64,
    pub rate_limited_dropped: u64,
    pub send_errors: u64,
}

#[derive(Debug, Clone, Copy)]
struct RateBucket {
    window_start: Instant,
    count: u32,
}

/// Non-blocking UDP server responder with strict validation and anti-amplification rate limiting.
pub struct LanBeaconResponder {
    socket: UdpSocket,
    info: LanBeaconInfo,
    rate_window: Duration,
    max_replies_per_window: u32,
    max_replies_per_ip: u32,
    global_bucket: Option<RateBucket>,
    per_ip_buckets: HashMap<IpAddr, RateBucket>,
    stats: LanResponderStats,
}

impl LanBeaconResponder {
    /// Bind a non-blocking LAN discovery responder socket.
    pub fn bind<A: ToSocketAddrs>(addr: A, info: LanBeaconInfo) -> Result<Self, LanDiscoveryError> {
        let socket = UdpSocket::bind(addr)?;
        socket.set_nonblocking(true)?;
        let _ = socket.set_broadcast(true);
        Ok(Self {
            socket,
            info,
            rate_window: LAN_DEFAULT_RATE_WINDOW,
            max_replies_per_window: LAN_DEFAULT_MAX_REPLIES_PER_WINDOW,
            max_replies_per_ip: LAN_DEFAULT_MAX_REPLIES_PER_IP,
            global_bucket: None,
            per_ip_buckets: HashMap::with_capacity(32),
            stats: LanResponderStats::default(),
        })
    }

    /// Override rate-limiting window and global/per-IP reply budgets.
    pub fn with_rate_limit(
        mut self,
        window: Duration,
        max_replies_per_window: u32,
        max_replies_per_ip: u32,
    ) -> Self {
        self.rate_window = window.max(Duration::from_millis(1));
        self.max_replies_per_window = max_replies_per_window;
        self.max_replies_per_ip = max_replies_per_ip;
        self
    }

    /// Update the advertised server metadata.
    pub fn set_info(&mut self, info: LanBeaconInfo) {
        self.info = info;
    }

    /// Return the bound local UDP address.
    pub fn local_addr(&self) -> Result<SocketAddr, LanDiscoveryError> {
        Ok(self.socket.local_addr()?)
    }

    /// Return cumulative responder diagnostics.
    pub fn stats(&self) -> LanResponderStats {
        self.stats
    }

    /// Poll up to a bounded batch of incoming UDP probes and answer valid ones.
    pub fn poll_and_respond(&mut self) -> Result<usize, LanDiscoveryError> {
        self.poll_and_respond_at(Instant::now())
    }

    /// Deterministic clock variant of [`Self::poll_and_respond`] for rate-limit testing.
    pub fn poll_and_respond_at(&mut self, now: Instant) -> Result<usize, LanDiscoveryError> {
        let mut buf = [0u8; LAN_DISCOVERY_MAX_PACKET + 1];
        let mut sent = 0usize;

        for _ in 0..LAN_MAX_POLL_DATAGRAMS {
            match self.socket.recv_from(&mut buf) {
                Ok((len, src)) => {
                    if len > LAN_DISCOVERY_MAX_PACKET {
                        self.stats.oversized_dropped =
                            self.stats.oversized_dropped.saturating_add(1);
                        continue;
                    }
                    let probe = match LanProbePacket::decode(&buf[..len]) {
                        Ok(p) => p,
                        Err(_) => {
                            self.stats.malformed_dropped =
                                self.stats.malformed_dropped.saturating_add(1);
                            continue;
                        }
                    };
                    self.stats.probes_received = self.stats.probes_received.saturating_add(1);
                    if probe.protocol_version != LAN_DISCOVERY_VERSION {
                        self.stats.version_mismatch_dropped =
                            self.stats.version_mismatch_dropped.saturating_add(1);
                        continue;
                    }
                    if !self.allow_reply(src.ip(), now) {
                        self.stats.rate_limited_dropped =
                            self.stats.rate_limited_dropped.saturating_add(1);
                        continue;
                    }
                    let encoded = match self.info.to_announce(probe.nonce).encode() {
                        Ok(bytes) => bytes,
                        Err(e) => return Err(e),
                    };
                    match self.socket.send_to(&encoded, src) {
                        Ok(_) => {
                            self.stats.replies_sent = self.stats.replies_sent.saturating_add(1);
                            sent += 1;
                        }
                        Err(e) if is_non_fatal_send_err(&e) => {
                            self.stats.send_errors = self.stats.send_errors.saturating_add(1);
                            continue;
                        }
                        Err(e) => return Err(LanDiscoveryError::Io(e)),
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.raw_os_error() == Some(WSAEMSGSIZE) => {
                    self.stats.oversized_dropped = self.stats.oversized_dropped.saturating_add(1);
                }
                Err(e) if is_recoverable_udp_err(&e) => continue,
                Err(e) => return Err(LanDiscoveryError::Io(e)),
            }
        }

        Ok(sent)
    }

    /// Emit an unsolicited LAN beacon (`nonce = 0`) if allowed by the global rate budget.
    pub fn broadcast_beacon(&mut self, target: SocketAddr) -> Result<bool, LanDiscoveryError> {
        self.broadcast_beacon_at(target, Instant::now())
    }

    /// Deterministic clock variant of [`Self::broadcast_beacon`].
    pub fn broadcast_beacon_at(
        &mut self,
        target: SocketAddr,
        now: Instant,
    ) -> Result<bool, LanDiscoveryError> {
        if !self.allow_global_only(now) {
            self.stats.rate_limited_dropped = self.stats.rate_limited_dropped.saturating_add(1);
            return Ok(false);
        }
        let encoded = self.info.to_announce(0).encode()?;
        self.socket.send_to(&encoded, target)?;
        self.stats.beacons_sent = self.stats.beacons_sent.saturating_add(1);
        Ok(true)
    }

    fn allow_global_only(&mut self, now: Instant) -> bool {
        if self.max_replies_per_window == 0 {
            return false;
        }
        match self.global_bucket {
            Some(ref mut b) if now.duration_since(b.window_start) < self.rate_window => {
                if b.count >= self.max_replies_per_window {
                    return false;
                }
                b.count += 1;
                true
            }
            _ => {
                self.global_bucket = Some(RateBucket {
                    window_start: now,
                    count: 1,
                });
                true
            }
        }
    }

    fn allow_reply(&mut self, ip: IpAddr, now: Instant) -> bool {
        if self.max_replies_per_window == 0 || self.max_replies_per_ip == 0 {
            return false;
        }

        // Check global window without consuming until per-IP also passes.
        let global_count = match self.global_bucket {
            Some(b) if now.duration_since(b.window_start) < self.rate_window => b.count,
            _ => 0,
        };
        if global_count >= self.max_replies_per_window {
            return false;
        }

        let ip_count = match self.per_ip_buckets.get(&ip) {
            Some(b) if now.duration_since(b.window_start) < self.rate_window => b.count,
            _ => 0,
        };
        if ip_count >= self.max_replies_per_ip {
            return false;
        }

        if !self.per_ip_buckets.contains_key(&ip) && self.per_ip_buckets.len() >= LAN_MAX_TRACKED_IPS
        {
            let window = self.rate_window;
            self.per_ip_buckets
                .retain(|_, b| now.duration_since(b.window_start) < window);
            if self.per_ip_buckets.len() >= LAN_MAX_TRACKED_IPS {
                if let Some(oldest_ip) = self
                    .per_ip_buckets
                    .iter()
                    .min_by_key(|(_, b)| b.window_start)
                    .map(|(k, _)| *k)
                {
                    self.per_ip_buckets.remove(&oldest_ip);
                }
            }
        }

        // Commit both counters.
        if global_count == 0 {
            self.global_bucket = Some(RateBucket {
                window_start: now,
                count: 1,
            });
        } else if let Some(ref mut b) = self.global_bucket {
            b.count += 1;
        }

        if ip_count == 0 {
            self.per_ip_buckets.insert(
                ip,
                RateBucket {
                    window_start: now,
                    count: 1,
                },
            );
        } else if let Some(b) = self.per_ip_buckets.get_mut(&ip) {
            b.count += 1;
        }

        true
    }
}

/// A live LAN server discovered by [`LanServerBrowser`].
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredLanServer {
    pub source_addr: SocketAddr,
    pub game_addr: SocketAddr,
    pub info: LanAnnouncePacket,
    pub ping_ms: f32,
    pub last_seen: Instant,
}

/// Diagnostic counters for [`LanServerBrowser`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LanBrowserStats {
    pub probes_sent: u64,
    pub announces_received: u64,
    pub malformed_dropped: u64,
    pub oversized_dropped: u64,
    pub expired_pruned: u64,
    pub dropped_capacity_packets: u64,
}

/// Non-blocking UDP client browser that probes LAN servers, measures RTT, deduplicates, and expires entries.
pub struct LanServerBrowser {
    socket: UdpSocket,
    ttl: Duration,
    next_nonce_seq: u64,
    nonce_seed: u64,
    pending_probes: HashMap<u64, Instant>,
    servers: HashMap<SocketAddr, DiscoveredLanServer>,
    probe_matched_servers: HashSet<SocketAddr>,
    stats: LanBrowserStats,
}

impl LanServerBrowser {
    /// Bind a non-blocking LAN server browser socket (e.g. `"0.0.0.0:0"` or `"127.0.0.1:0"`).
    pub fn bind<A: ToSocketAddrs>(addr: A) -> Result<Self, LanDiscoveryError> {
        let socket = UdpSocket::bind(addr)?;
        socket.set_nonblocking(true)?;
        let _ = socket.set_broadcast(true);
        let port = socket.local_addr().map(|a| a.port()).unwrap_or(0) as u64;
        let addr_hash = port.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
        Ok(Self {
            socket,
            ttl: LAN_DEFAULT_TTL,
            next_nonce_seq: 1,
            nonce_seed: splitmix64(addr_hash ^ (std::process::id() as u64)),
            pending_probes: HashMap::with_capacity(16),
            servers: HashMap::new(),
            probe_matched_servers: HashSet::new(),
            stats: LanBrowserStats::default(),
        })
    }

    /// Configure entry TTL expiry duration.
    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl.max(Duration::from_millis(1));
        self
    }

    /// Return the bound local UDP address.
    pub fn local_addr(&self) -> Result<SocketAddr, LanDiscoveryError> {
        Ok(self.socket.local_addr()?)
    }

    /// Return cumulative browser diagnostics.
    pub fn stats(&self) -> LanBrowserStats {
        self.stats
    }

    /// Send a probe packet to a specific IPv4/IPv6 unicast or broadcast address.
    pub fn send_probe_to(&mut self, target: SocketAddr) -> Result<u64, LanDiscoveryError> {
        self.send_probe_to_at(target, Instant::now())
    }

    /// Deterministic clock variant of [`Self::send_probe_to`].
    pub fn send_probe_to_at(
        &mut self,
        target: SocketAddr,
        now: Instant,
    ) -> Result<u64, LanDiscoveryError> {
        let nonce = self.allocate_nonce();
        let pkt = LanProbePacket::new(nonce).encode();
        self.socket.send_to(&pkt, target)?;

        self.pending_probes
            .retain(|_, sent_at| now.duration_since(*sent_at) < self.ttl);
        if self.pending_probes.len() >= LAN_MAX_PENDING_PROBES {
            if let Some(oldest) = self
                .pending_probes
                .iter()
                .min_by_key(|(_, sent_at)| **sent_at)
                .map(|(k, _)| *k)
            {
                self.pending_probes.remove(&oldest);
            }
        }
        self.pending_probes.insert(nonce, now);
        self.stats.probes_sent = self.stats.probes_sent.saturating_add(1);
        Ok(nonce)
    }

    /// Send a LAN-wide IPv4 broadcast probe to `255.255.255.255:port`.
    pub fn send_broadcast_probe(&mut self, port: u16) -> Result<u64, LanDiscoveryError> {
        self.send_probe_to(SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), port))
    }

    /// Poll incoming announcements, update RTT/deduplicated entries, and prune expired servers.
    pub fn poll(&mut self) -> Result<usize, LanDiscoveryError> {
        self.poll_at(Instant::now())
    }

    /// Deterministic clock variant of [`Self::poll`].
    pub fn poll_at(&mut self, now: Instant) -> Result<usize, LanDiscoveryError> {
        let mut buf = [0u8; LAN_DISCOVERY_MAX_PACKET + 1];
        let mut accepted = 0usize;

        for _ in 0..LAN_MAX_POLL_DATAGRAMS {
            match self.socket.recv_from(&mut buf) {
                Ok((len, src)) => {
                    if len > LAN_DISCOVERY_MAX_PACKET {
                        self.stats.oversized_dropped =
                            self.stats.oversized_dropped.saturating_add(1);
                        continue;
                    }
                    let announce = match LanAnnouncePacket::decode(&buf[..len]) {
                        Ok(a) => a,
                        Err(_) => {
                            self.stats.malformed_dropped =
                                self.stats.malformed_dropped.saturating_add(1);
                            continue;
                        }
                    };
                    self.stats.announces_received = self.stats.announces_received.saturating_add(1);
                    let game_addr = SocketAddr::new(src.ip(), announce.game_port);
                    let measured_rtt = (announce.nonce != 0)
                        .then(|| self.pending_probes.get(&announce.nonce))
                        .flatten()
                        .map(|sent_at| now.duration_since(*sent_at).as_secs_f32() * 1000.0)
                        .filter(|rtt| rtt.is_finite());
                    let matched_probe = measured_rtt.is_some();
                    let ping_ms = match (measured_rtt, self.servers.get(&game_addr)) {
                        (Some(rtt), _) => rtt.max(0.0),
                        (None, Some(prev)) => prev.ping_ms,
                        _ => 0.0,
                    };
                    if self.insert_discovered_server(
                        DiscoveredLanServer {
                            source_addr: src,
                            game_addr,
                            info: announce,
                            ping_ms,
                            last_seen: now,
                        },
                        matched_probe,
                    ) {
                        accepted += 1;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.raw_os_error() == Some(WSAEMSGSIZE) => {
                    self.stats.oversized_dropped = self.stats.oversized_dropped.saturating_add(1);
                }
                Err(e) if is_recoverable_udp_err(&e) => continue,
                Err(e) => return Err(LanDiscoveryError::Io(e)),
            }
        }

        self.prune_expired(now);
        Ok(accepted)
    }

    fn pick_eviction_victim(
        &self,
        filter_ip: Option<IpAddr>,
        incoming_matched_probe: bool,
    ) -> Option<SocketAddr> {
        let candidate = |require_unsolicited: bool| {
            self.servers
                .iter()
                .filter(|(addr, _)| filter_ip.map_or(true, |ip| addr.ip() == ip))
                .filter(|(addr, _)| {
                    !require_unsolicited || !self.probe_matched_servers.contains(*addr)
                })
                .min_by(|(a_addr, a), (b_addr, b)| {
                    a.last_seen
                        .cmp(&b.last_seen)
                        .then_with(|| a_addr.cmp(b_addr))
                })
                .map(|(addr, _)| *addr)
        };
        // Never evict a freshly probe-matched entry for an unsolicited flood packet.
        if let Some(unsolicited_victim) = candidate(true) {
            Some(unsolicited_victim)
        } else if incoming_matched_probe {
            candidate(false)
        } else {
            None
        }
    }

    fn insert_discovered_server(
        &mut self,
        entry: DiscoveredLanServer,
        matched_probe: bool,
    ) -> bool {
        let game_addr = entry.game_addr;
        if !self.servers.contains_key(&game_addr) {
            let ip = game_addr.ip();
            let per_ip_count = self.servers.keys().filter(|addr| addr.ip() == ip).count();
            if per_ip_count >= LAN_MAX_SERVERS_PER_IP {
                let Some(victim) = self.pick_eviction_victim(Some(ip), matched_probe) else {
                    self.stats.dropped_capacity_packets =
                        self.stats.dropped_capacity_packets.saturating_add(1);
                    return false;
                };
                self.servers.remove(&victim);
                self.probe_matched_servers.remove(&victim);
                self.stats.dropped_capacity_packets =
                    self.stats.dropped_capacity_packets.saturating_add(1);
            }
            if self.servers.len() >= LAN_MAX_DISCOVERED_SERVERS {
                let Some(victim) = self.pick_eviction_victim(None, matched_probe) else {
                    self.stats.dropped_capacity_packets =
                        self.stats.dropped_capacity_packets.saturating_add(1);
                    return false;
                };
                self.servers.remove(&victim);
                self.probe_matched_servers.remove(&victim);
                self.stats.dropped_capacity_packets =
                    self.stats.dropped_capacity_packets.saturating_add(1);
            }
        }
        self.servers.insert(game_addr, entry);
        if matched_probe {
            self.probe_matched_servers.insert(game_addr);
        }
        true
    }

    /// Remove server entries and pending probes older than the configured TTL.
    pub fn prune_expired(&mut self, now: Instant) -> usize {
        let ttl = self.ttl;
        self.pending_probes
            .retain(|_, sent_at| now.duration_since(*sent_at) < ttl);
        let before = self.servers.len();
        self.servers
            .retain(|_, entry| now.duration_since(entry.last_seen) < ttl);
        let alive = &self.servers;
        self.probe_matched_servers
            .retain(|addr| alive.contains_key(addr));
        let pruned = before.saturating_sub(self.servers.len());
        self.stats.expired_pruned = self.stats.expired_pruned.saturating_add(pruned as u64);
        pruned
    }

    /// Return all currently live deduplicated servers sorted by `(ping_ms, game_addr)`.
    pub fn servers(&self) -> Vec<DiscoveredLanServer> {
        let mut out: Vec<DiscoveredLanServer> = self.servers.values().cloned().collect();
        out.sort_by(|a, b| {
            a.ping_ms
                .total_cmp(&b.ping_ms)
                .then_with(|| a.game_addr.cmp(&b.game_addr))
        });
        out
    }

    fn allocate_nonce(&mut self) -> u64 {
        let seq = self.next_nonce_seq;
        self.next_nonce_seq = self.next_nonce_seq.wrapping_add(1);
        let mixed = splitmix64(self.nonce_seed ^ seq.wrapping_mul(0xBF58_476D_1CE4_E5B9));
        if mixed == 0 {
            1
        } else {
            mixed
        }
    }
}

/// Safely truncate `input` to at most `max_bytes` bytes on a valid UTF-8 character boundary.
pub fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

fn compute_crc32(kind: u8, payload: &[u8]) -> u32 {
    let mut hasher = Hasher::new();
    hasher.update(&LAN_DISCOVERY_MAGIC);
    hasher.update(&[LAN_DISCOVERY_VERSION, kind]);
    hasher.update(payload);
    hasher.finalize()
}

fn frame_packet(kind: u8, payload: &[u8]) -> Vec<u8> {
    let crc = compute_crc32(kind, payload);
    let mut out = Vec::with_capacity(LAN_DISCOVERY_HEADER_SIZE + payload.len());
    out.extend_from_slice(&LAN_DISCOVERY_MAGIC);
    out.push(LAN_DISCOVERY_VERSION);
    out.push(kind);
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn unframe_packet(bytes: &[u8]) -> Result<(u8, &[u8]), LanDiscoveryError> {
    if bytes.len() < LAN_DISCOVERY_HEADER_SIZE {
        return Err(LanDiscoveryError::PacketTooShort(bytes.len()));
    }
    if bytes.len() > LAN_DISCOVERY_MAX_PACKET {
        return Err(LanDiscoveryError::PacketTooLarge(bytes.len()));
    }
    if bytes[0..4] != LAN_DISCOVERY_MAGIC {
        return Err(LanDiscoveryError::BadMagic);
    }
    let version = bytes[4];
    if version != LAN_DISCOVERY_VERSION {
        return Err(LanDiscoveryError::BadVersion(version));
    }
    let kind = bytes[5];
    let got_crc = u32::from_le_bytes(bytes[6..10].try_into().expect("slice len 4"));
    let payload = &bytes[LAN_DISCOVERY_HEADER_SIZE..];
    let want_crc = compute_crc32(kind, payload);
    if got_crc != want_crc {
        return Err(LanDiscoveryError::CrcMismatch {
            got: got_crc,
            want: want_crc,
        });
    }
    Ok((kind, payload))
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_info() -> LanBeaconInfo {
        LanBeaconInfo {
            game_port: 10_999,
            server_name: "OpenDST Harbor".to_string(),
            scenario_name: "archipelago".to_string(),
            players_online: 3,
            max_players: 6,
            world_day: 42,
            season_id: 1,
            caves_linked: true,
            has_password: false,
        }
    }

    #[test]
    fn probe_and_announce_roundtrip_and_utf8_truncation() {
        let probe = LanProbePacket::new(0x1122_3344_5566_7788);
        let raw_probe = probe.encode();
        assert_eq!(raw_probe.len(), LAN_DISCOVERY_HEADER_SIZE + LAN_PROBE_PAYLOAD_SIZE);
        assert_eq!(LanProbePacket::decode(&raw_probe).unwrap(), probe);
        assert_eq!(
            LanDiscoveryPacket::decode(&raw_probe).unwrap(),
            LanDiscoveryPacket::Probe(probe)
        );

        let ann = LanAnnouncePacket {
            nonce: probe.nonce,
            game_port: 10_999,
            // 20 CJK chars = 60 UTF-8 bytes -> must truncate cleanly to 16 chars (48 bytes).
            server_name: "饥荒联机服务器测试月亮岛出海航行远征".to_string(),
            // 10 emoji = 40 UTF-8 bytes -> must truncate cleanly to 6 emoji (24 bytes).
            scenario_name: "🌊🌙🔥🌲🪨⚔️💎🏠🧭⚓".to_string(),
            players_online: 2,
            max_players: 8,
            world_day: 120,
            season_id: 3,
            caves_linked: true,
            has_password: true,
        };
        let encoded = ann.encode().unwrap();
        assert!(encoded.len() <= LAN_DISCOVERY_MAX_PACKET);
        let decoded = LanAnnouncePacket::decode(&encoded).unwrap();
        assert!(decoded.server_name.len() <= LAN_MAX_SERVER_NAME_BYTES);
        assert!(decoded.scenario_name.len() <= LAN_MAX_SCENARIO_NAME_BYTES);
        assert_eq!(decoded.server_name, "饥荒联机服务器测试月亮岛出海航行");
        assert_eq!(decoded.scenario_name, "🌊🌙🔥🌲🪨⚔");
        assert_eq!(decoded.world_day, 120);
        assert_eq!(decoded.season_id, 3);
        assert!(decoded.caves_linked);
        assert!(decoded.has_password);

        // Exact char-boundary check for mixed ASCII + 3-byte char straddling boundary.
        let mixed = format!("{}饥", "a".repeat(47)); // 50 bytes, '饥' starts at 47
        assert_eq!(truncate_utf8_bytes(&mixed, 48).len(), 47);
    }

    #[test]
    fn malformed_truncated_corrupt_crc_oversized_and_bad_flags_rejected() {
        let ann = sample_info().to_announce(99).encode().unwrap();
        assert!(matches!(
            LanDiscoveryPacket::decode(&ann[..5]),
            Err(LanDiscoveryError::PacketTooShort(5))
        ));
        assert!(matches!(
            LanDiscoveryPacket::decode(&vec![0u8; LAN_DISCOVERY_MAX_PACKET + 1]),
            Err(LanDiscoveryError::PacketTooLarge(_))
        ));

        let mut bad_magic = ann.clone();
        bad_magic[0] = b'X';
        assert!(matches!(
            LanDiscoveryPacket::decode(&bad_magic),
            Err(LanDiscoveryError::BadMagic)
        ));

        let mut bad_ver = ann.clone();
        bad_ver[4] = 9;
        assert!(matches!(
            LanDiscoveryPacket::decode(&bad_ver),
            Err(LanDiscoveryError::BadVersion(9))
        ));

        let mut bad_crc = ann.clone();
        let last = bad_crc.len() - 1;
        bad_crc[last] ^= 0x01;
        assert!(matches!(
            LanDiscoveryPacket::decode(&bad_crc),
            Err(LanDiscoveryError::CrcMismatch { .. })
        ));

        // Corrupt payload fields with valid CRC must still be rejected.
        let mut bad_flags_payload = ann[LAN_DISCOVERY_HEADER_SIZE..].to_vec();
        bad_flags_payload[19] = 0b0000_0100;
        let bad_flags_pkt = frame_packet(KIND_ANNOUNCE, &bad_flags_payload);
        assert!(matches!(
            LanAnnouncePacket::decode(&bad_flags_pkt),
            Err(LanDiscoveryError::BadPayload(_))
        ));

        let mut bad_season_payload = ann[LAN_DISCOVERY_HEADER_SIZE..].to_vec();
        bad_season_payload[18] = 4;
        let bad_season_pkt = frame_packet(KIND_ANNOUNCE, &bad_season_payload);
        assert!(matches!(
            LanAnnouncePacket::decode(&bad_season_pkt),
            Err(LanDiscoveryError::BadPayload(_))
        ));

        let mut bad_port_payload = ann[LAN_DISCOVERY_HEADER_SIZE..].to_vec();
        bad_port_payload[8] = 0;
        bad_port_payload[9] = 0;
        let bad_port_pkt = frame_packet(KIND_ANNOUNCE, &bad_port_payload);
        assert!(matches!(
            LanAnnouncePacket::decode(&bad_port_pkt),
            Err(LanDiscoveryError::BadPayload(_))
        ));

        let mut trailing_payload = ann[LAN_DISCOVERY_HEADER_SIZE..].to_vec();
        trailing_payload.push(0xAA);
        let trailing_pkt = frame_packet(KIND_ANNOUNCE, &trailing_payload);
        assert!(matches!(
            LanAnnouncePacket::decode(&trailing_pkt),
            Err(LanDiscoveryError::BadPayload(_))
        ));

        let mut bad_utf8_payload = ann[LAN_DISCOVERY_HEADER_SIZE..].to_vec();
        bad_utf8_payload[21] = 0xFF;
        bad_utf8_payload[22] = 0xFE;
        let bad_utf8_pkt = frame_packet(KIND_ANNOUNCE, &bad_utf8_payload);
        assert!(matches!(
            LanAnnouncePacket::decode(&bad_utf8_pkt),
            Err(LanDiscoveryError::BadPayload(_))
        ));

        let unknown_kind_pkt = frame_packet(99, &[1, 2, 3]);
        assert!(matches!(
            LanDiscoveryPacket::decode(&unknown_kind_pkt),
            Err(LanDiscoveryError::UnknownKind(99))
        ));

        let mut bad_encode_info = sample_info();
        bad_encode_info.game_port = 0;
        assert!(bad_encode_info.to_announce(1).encode().is_err());

        // Fuzz arbitrary short/long buffers never panic.
        for len in 0..=LAN_DISCOVERY_MAX_PACKET + 8 {
            let data: Vec<u8> = (0..len)
                .map(|i| (i as u8).wrapping_mul(73).wrapping_add(len as u8))
                .collect();
            let _ = LanDiscoveryPacket::decode(&data);
            let _ = LanProbePacket::decode(&data);
            let _ = LanAnnouncePacket::decode(&data);
        }
    }

    #[test]
    fn live_loopback_udp_discovery_roundtrip_dedup_and_rtt() {
        let mut responder =
            LanBeaconResponder::bind("127.0.0.1:0", sample_info()).expect("bind responder");
        let resp_addr = responder.local_addr().unwrap();
        let mut browser = LanServerBrowser::bind("127.0.0.1:0").expect("bind browser");

        let n1 = browser.send_probe_to(resp_addr).expect("probe 1");
        let n2 = browser.send_probe_to(resp_addr).expect("probe 2");
        assert_ne!(n1, n2);
        assert_ne!(n1, 0);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut replied = 0usize;
        while replied < 2 {
            replied += responder.poll_and_respond().unwrap();
            assert!(Instant::now() < deadline, "responder timed out");
            std::thread::sleep(Duration::from_millis(1));
        }

        let mut received = 0usize;
        while received < 2 {
            received += browser.poll().unwrap();
            assert!(Instant::now() < deadline, "browser timed out");
            std::thread::sleep(Duration::from_millis(1));
        }

        let servers = browser.servers();
        assert_eq!(servers.len(), 1, "duplicate replies must deduplicate by game_addr");
        assert_eq!(servers[0].game_addr.port(), 10_999);
        assert_eq!(servers[0].info.server_name, "OpenDST Harbor");
        assert_eq!(servers[0].info.scenario_name, "archipelago");
        assert_eq!(servers[0].info.players_online, 3);
        assert_eq!(servers[0].info.max_players, 6);
        assert_eq!(servers[0].info.world_day, 42);
        assert!(servers[0].info.caves_linked);
        assert!(!servers[0].info.has_password);
        assert!(servers[0].ping_ms >= 0.0 && servers[0].ping_ms < 2000.0);

        // Unsolicited beacon updates metadata without losing measured RTT.
        let mut updated = sample_info();
        updated.players_online = 5;
        updated.world_day = 43;
        responder.set_info(updated);
        assert!(responder
            .broadcast_beacon(browser.local_addr().unwrap())
            .unwrap());
        let deadline = Instant::now() + Duration::from_secs(2);
        while browser.poll().unwrap() == 0 {
            assert!(Instant::now() < deadline, "beacon timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
        let refreshed = browser.servers();
        assert_eq!(refreshed.len(), 1);
        assert_eq!(refreshed[0].info.players_online, 5);
        assert_eq!(refreshed[0].info.world_day, 43);
        assert!(refreshed[0].ping_ms >= 0.0);
    }

    #[test]
    fn rate_limiter_enforces_per_ip_and_global_caps_and_window_reset() {
        let mut responder = LanBeaconResponder::bind("127.0.0.1:0", sample_info())
            .unwrap()
            .with_rate_limit(Duration::from_secs(1), 3, 2);
        let resp_addr = responder.local_addr().unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.set_nonblocking(true).unwrap();

        let probe_pkt = LanProbePacket::new(42).encode();
        for _ in 0..5 {
            sender.send_to(&probe_pkt, resp_addr).unwrap();
        }
        std::thread::sleep(Duration::from_millis(10));

        let t0 = Instant::now();
        let sent_first = responder.poll_and_respond_at(t0).unwrap();
        assert_eq!(sent_first, 2, "per-IP cap of 2 must throttle burst");
        assert_eq!(responder.stats().rate_limited_dropped, 3);

        // Once the window advances, the same IP is allowed again.
        sender.send_to(&probe_pkt, resp_addr).unwrap();
        std::thread::sleep(Duration::from_millis(10));
        let sent_after = responder
            .poll_and_respond_at(t0 + Duration::from_millis(1001))
            .unwrap();
        assert_eq!(sent_after, 1);

        // Mismatched protocol version and corrupt packets are dropped silently.
        let bad_ver_probe = LanProbePacket {
            nonce: 7,
            protocol_version: 99,
        }
        .encode();
        sender.send_to(&bad_ver_probe, resp_addr).unwrap();
        sender.send_to(b"garbage", resp_addr).unwrap();
        std::thread::sleep(Duration::from_millis(10));
        let sent_invalid = responder
            .poll_and_respond_at(t0 + Duration::from_secs(3))
            .unwrap();
        assert_eq!(sent_invalid, 0);
        assert_eq!(responder.stats().version_mismatch_dropped, 1);
        assert_eq!(responder.stats().malformed_dropped, 1);
    }

    #[test]
    fn oversized_udp_datagram_dropped_safely() {
        let mut responder = LanBeaconResponder::bind("127.0.0.1:0", sample_info()).unwrap();
        let resp_addr = responder.local_addr().unwrap();
        let mut browser = LanServerBrowser::bind("127.0.0.1:0").unwrap();
        let browser_addr = browser.local_addr().unwrap();
        let noise = UdpSocket::bind("127.0.0.1:0").unwrap();

        let oversized = vec![0xABu8; LAN_DISCOVERY_MAX_PACKET + 32];
        noise.send_to(&oversized, resp_addr).unwrap();
        noise.send_to(&oversized, browser_addr).unwrap();
        std::thread::sleep(Duration::from_millis(10));

        assert_eq!(responder.poll_and_respond().unwrap(), 0);
        assert_eq!(responder.stats().oversized_dropped, 1);
        assert_eq!(browser.poll().unwrap(), 0);
        assert_eq!(browser.stats().oversized_dropped, 1);
    }

    #[test]
    fn ttl_expiry_prunes_stale_servers() {
        let mut responder = LanBeaconResponder::bind("127.0.0.1:0", sample_info()).unwrap();
        let resp_addr = responder.local_addr().unwrap();
        let mut browser = LanServerBrowser::bind("127.0.0.1:0")
            .unwrap()
            .with_ttl(Duration::from_secs(2));

        let t0 = Instant::now();
        browser.send_probe_to_at(resp_addr, t0).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while responder.poll_and_respond().unwrap() == 0 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while browser.poll_at(t0 + Duration::from_millis(12)).unwrap() == 0 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let servers = browser.servers();
        assert_eq!(servers.len(), 1);
        assert!((servers[0].ping_ms - 12.0).abs() < 0.1);

        assert_eq!(browser.prune_expired(t0 + Duration::from_secs(1)), 0);
        assert_eq!(browser.servers().len(), 1);

        assert_eq!(browser.prune_expired(t0 + Duration::from_secs(3)), 1);
        assert!(browser.servers().is_empty());
        assert_eq!(browser.stats().expired_pruned, 1);
    }

    #[test]
    fn browser_caps_per_ip_and_total_and_protects_probe_matches() {
        let mut browser = LanServerBrowser::bind("127.0.0.1:0").unwrap();
        let browser_addr = browser.local_addr().unwrap();
        let flooder = UdpSocket::bind("127.0.0.1:0").unwrap();
        let t0 = Instant::now();

        // Record one legitimate probe-matched entry on 127.0.0.1:11001.
        let sink = UdpSocket::bind("127.0.0.1:0").unwrap();
        let nonce = browser.send_probe_to_at(sink.local_addr().unwrap(), t0).unwrap();
        let mut legitimate = sample_info();
        legitimate.game_port = 11_001;
        let legit_bytes = legitimate.to_announce(nonce).encode().unwrap();
        flooder.send_to(&legit_bytes, browser_addr).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while browser.poll_at(t0 + Duration::from_millis(5)).unwrap() == 0 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let legit_addr: SocketAddr = "127.0.0.1:11001".parse().unwrap();
        assert!(browser.servers().iter().any(|s| s.game_addr == legit_addr));

        // Flood 500 distinct ports from 127.0.0.1 with unsolicited announcements.
        for batch_start in (0u16..500).step_by(32) {
            let batch_end = (batch_start + 32).min(500);
            for offset in batch_start..batch_end {
                let mut info = sample_info();
                info.game_port = 20_000 + offset;
                let pkt = info.to_announce(0).encode().unwrap();
                flooder.send_to(&pkt, browser_addr).unwrap();
            }
            std::thread::sleep(Duration::from_millis(2));
            let _ = browser
                .poll_at(t0 + Duration::from_millis(10 + u64::from(batch_start)))
                .unwrap();
            assert!(browser.servers().len() <= LAN_MAX_SERVERS_PER_IP);
            assert!(browser.servers().len() <= LAN_MAX_DISCOVERED_SERVERS);
        }
        // Final drain in case any trailing datagrams arrived after the last poll.
        for _ in 0..4 {
            let _ = browser.poll_at(t0 + Duration::from_millis(600)).unwrap();
        }
        let servers = browser.servers();
        assert!(servers.len() <= LAN_MAX_SERVERS_PER_IP);
        assert!(servers.len() <= LAN_MAX_DISCOVERED_SERVERS);
        assert!(browser.stats().dropped_capacity_packets > 0);
        assert!(
            servers.iter().any(|s| s.game_addr == legit_addr),
            "unsolicited flood must never evict a probe-matched entry"
        );

        // Also enforce global LAN_MAX_DISCOVERED_SERVERS across many distinct IPs.
        for ip_idx in 1u8..=40 {
            for port_idx in 0u16..LAN_MAX_SERVERS_PER_IP as u16 {
                let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, ip_idx)), 12_000 + port_idx);
                let mut info = sample_info();
                info.game_port = addr.port();
                let entry = DiscoveredLanServer {
                    source_addr: addr,
                    game_addr: addr,
                    info: info.to_announce(0),
                    ping_ms: 0.0,
                    last_seen: t0 + Duration::from_millis(700 + u64::from(ip_idx)),
                };
                browser.insert_discovered_server(entry, false);
            }
        }
        assert_eq!(browser.servers().len(), LAN_MAX_DISCOVERED_SERVERS);
        assert!(
            browser.servers().iter().any(|s| s.game_addr == legit_addr),
            "global unsolicited pressure must preserve probe-matched entry"
        );
    }

    #[test]
    fn recoverable_udp_errors_cover_reset_wouldblock_and_windows_10054() {
        assert!(is_recoverable_udp_err(&std::io::Error::from(
            ErrorKind::ConnectionReset
        )));
        assert!(is_recoverable_udp_err(&std::io::Error::from(
            ErrorKind::WouldBlock
        )));
        assert!(is_recoverable_udp_err(&std::io::Error::from(
            ErrorKind::Interrupted
        )));
        assert!(is_recoverable_udp_err(&std::io::Error::from_raw_os_error(
            WSAECONNRESET
        )));
        assert!(!is_recoverable_udp_err(&std::io::Error::from(
            ErrorKind::PermissionDenied
        )));
        assert!(!is_recoverable_udp_err(&std::io::Error::from(
            ErrorKind::AddrInUse
        )));

        assert!(is_non_fatal_send_err(&std::io::Error::from(
            ErrorKind::AddrNotAvailable
        )));
        assert!(is_non_fatal_send_err(&std::io::Error::from_raw_os_error(
            WSAECONNRESET
        )));
        assert!(is_non_fatal_send_err(&std::io::Error::from_raw_os_error(
            WSAENETUNREACH
        )));
        assert!(is_non_fatal_send_err(&std::io::Error::from_raw_os_error(
            WSAEHOSTUNREACH
        )));
        assert!(is_non_fatal_send_err(&std::io::Error::from_raw_os_error(
            LINUX_ENETUNREACH
        )));
        assert!(is_non_fatal_send_err(&std::io::Error::from_raw_os_error(
            LINUX_EHOSTUNREACH
        )));
    }
}
