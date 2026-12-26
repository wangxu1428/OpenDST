//! Platform-neutral UDP transport primitives.

use crate::protocol::MAX_UDP_PACKET;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PeerId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeliveryMode {
    ReliableOrdered,
    Unreliable,
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("transport IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unknown peer {0:?}")]
    UnknownPeer(PeerId),
    #[error("transport is not connected")]
    NotConnected,
    #[error("packet too large ({size} > {max})")]
    PacketTooLarge { size: usize, max: usize },
    #[error("invalid address: {0}")]
    InvalidAddress(String),
    #[error("transport is closed")]
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportEvent {
    Connected(PeerId),
    Disconnected(PeerId),
    Message { peer: PeerId, payload: Vec<u8> },
}

pub trait ServerTransport: Send {
    fn poll_events(&mut self) -> Result<Vec<TransportEvent>, TransportError>;
    fn send(
        &mut self,
        peer: PeerId,
        mode: DeliveryMode,
        payload: &[u8],
    ) -> Result<(), TransportError>;
    fn disconnect(&mut self, peer: PeerId) -> Result<(), TransportError>;
    fn peer_count(&self) -> usize;
}

pub trait ClientTransport: Send {
    fn poll_events(&mut self) -> Result<Vec<TransportEvent>, TransportError>;
    fn send(&mut self, mode: DeliveryMode, payload: &[u8]) -> Result<(), TransportError>;
    fn is_connected(&self) -> bool;
    fn disconnect(&mut self) -> Result<(), TransportError>;
}

const MAX_ACCEPTED_EVENTS_PER_POLL: usize = 512;
const MAX_ACCEPTED_PER_SOURCE_PER_POLL: usize = 64;
const MAX_DRAIN_ITERS_PER_POLL: usize = 4096;
const MAX_POLL_DURATION: Duration = Duration::from_millis(4);
pub const DEFAULT_MAX_PEERS: usize = 1024;
pub const DEFAULT_UNAUTH_PEER_TTL: Duration = Duration::from_secs(5);
const DROP_LOG_INITIAL_BURST: u64 = 4;
const DROP_LOG_STRIDE: u64 = 256;

#[inline]
fn should_log_drop(counter: &mut u64) -> bool {
    *counter = counter.saturating_add(1);
    *counter <= DROP_LOG_INITIAL_BURST || (*counter % DROP_LOG_STRIDE == 0)
}

#[derive(Debug, Clone, Copy)]
struct PeerMeta {
    last_seen: Instant,
    authenticated: bool,
}

pub struct UdpServerTransport {
    socket: UdpSocket,
    next_peer_id: u64,
    peers_by_addr: HashMap<SocketAddr, PeerId>,
    addrs_by_peer: HashMap<PeerId, SocketAddr>,
    peer_meta: HashMap<PeerId, PeerMeta>,
    per_source_recvs: HashMap<SocketAddr, usize>,
    max_peers: usize,
    unauth_peer_ttl: Duration,
    pending_events: Vec<TransportEvent>,
    dropped_datagrams: u64,
}

impl UdpServerTransport {
    pub fn bind<A: ToSocketAddrs>(addr: A) -> Result<Self, TransportError> {
        let socket = UdpSocket::bind(addr)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            next_peer_id: 1,
            peers_by_addr: HashMap::new(),
            addrs_by_peer: HashMap::new(),
            peer_meta: HashMap::new(),
            per_source_recvs: HashMap::with_capacity(64),
            max_peers: DEFAULT_MAX_PEERS,
            unauth_peer_ttl: DEFAULT_UNAUTH_PEER_TTL,
            pending_events: Vec::new(),
            dropped_datagrams: 0,
        })
    }

    pub fn with_max_peers(mut self, max_peers: usize) -> Self {
        self.max_peers = max_peers;
        self
    }

    pub fn with_unauth_peer_ttl(mut self, ttl: Duration) -> Self {
        self.unauth_peer_ttl = ttl;
        self
    }

    pub fn mark_peer_authenticated(&mut self, peer: PeerId) {
        if let Some(meta) = self.peer_meta.get_mut(&peer) {
            meta.authenticated = true;
            meta.last_seen = Instant::now();
        }
    }

    pub fn is_peer_authenticated(&self, peer: PeerId) -> bool {
        self.peer_meta
            .get(&peer)
            .is_some_and(|meta| meta.authenticated)
    }

    pub fn prune_idle_unauthenticated(&mut self) -> usize {
        let now = Instant::now();
        let mut expired_events = Vec::new();
        let pruned = self.prune_idle_unauthenticated_at(now, &mut expired_events);
        self.pending_events.extend(expired_events);
        pruned
    }

    fn prune_idle_unauthenticated_at(
        &mut self,
        now: Instant,
        events: &mut Vec<TransportEvent>,
    ) -> usize {
        let ttl = self.unauth_peer_ttl;
        let expired: Vec<PeerId> = self
            .peer_meta
            .iter()
            .filter_map(|(&peer, meta)| {
                (!meta.authenticated && now.saturating_duration_since(meta.last_seen) >= ttl)
                    .then_some(peer)
            })
            .collect();
        let count = expired.len();
        for peer in expired {
            if let Some(addr) = self.addrs_by_peer.remove(&peer) {
                self.peers_by_addr.remove(&addr);
            }
            self.peer_meta.remove(&peer);
            events.push(TransportEvent::Disconnected(peer));
        }
        count
    }

    pub fn local_addr(&self) -> Result<SocketAddr, TransportError> {
        Ok(self.socket.local_addr()?)
    }
}

impl ServerTransport for UdpServerTransport {
    fn poll_events(&mut self) -> Result<Vec<TransportEvent>, TransportError> {
        let now = Instant::now();
        let deadline = now + MAX_POLL_DURATION;
        let mut events = std::mem::take(&mut self.pending_events);
        self.prune_idle_unauthenticated_at(now, &mut events);

        self.per_source_recvs.clear();
        if self.per_source_recvs.capacity() > MAX_ACCEPTED_EVENTS_PER_POLL * 4 {
            self.per_source_recvs
                .shrink_to(MAX_ACCEPTED_EVENTS_PER_POLL);
        }

        let mut buffer = [0u8; MAX_UDP_PACKET + 1];
        let mut accepted_events = 0usize;
        let mut drain_iters = 0usize;
        while accepted_events < MAX_ACCEPTED_EVENTS_PER_POLL
            && drain_iters < MAX_DRAIN_ITERS_PER_POLL
        {
            if drain_iters > 0 && (drain_iters & 31) == 0 && Instant::now() >= deadline {
                break;
            }
            match self.socket.recv_from(&mut buffer) {
                Ok((size, addr)) => {
                    drain_iters += 1;
                    if size > MAX_UDP_PACKET {
                        if should_log_drop(&mut self.dropped_datagrams) {
                            eprintln!(
                                "opendst-net: dropping oversized UDP datagram ({size} > {MAX_UDP_PACKET}) from {addr} (dropped total: {})",
                                self.dropped_datagrams
                            );
                        }
                        continue;
                    }
                    if self.per_source_recvs.get(&addr).copied().unwrap_or(0)
                        >= MAX_ACCEPTED_PER_SOURCE_PER_POLL
                    {
                        if should_log_drop(&mut self.dropped_datagrams) {
                            eprintln!(
                                "opendst-net: rate-limiting UDP flood from {addr} (dropped total: {})",
                                self.dropped_datagrams
                            );
                        }
                        continue;
                    }
                    let peer = match self.peers_by_addr.get(&addr).copied() {
                        Some(peer) => {
                            if let Some(meta) = self.peer_meta.get_mut(&peer) {
                                meta.last_seen = now;
                            }
                            peer
                        }
                        None => {
                            if self.peers_by_addr.len() >= self.max_peers {
                                if should_log_drop(&mut self.dropped_datagrams) {
                                    eprintln!(
                                        "opendst-net: dropping UDP datagram from {addr}; max_peers ({}) reached (dropped total: {})",
                                        self.max_peers, self.dropped_datagrams
                                    );
                                }
                                continue;
                            }
                            let peer = PeerId(self.next_peer_id);
                            self.next_peer_id = self
                                .next_peer_id
                                .checked_add(1)
                                .ok_or(TransportError::Closed)?;
                            self.peers_by_addr.insert(addr, peer);
                            self.addrs_by_peer.insert(peer, addr);
                            self.peer_meta.insert(
                                peer,
                                PeerMeta {
                                    last_seen: now,
                                    authenticated: false,
                                },
                            );
                            events.push(TransportEvent::Connected(peer));
                            peer
                        }
                    };
                    *self.per_source_recvs.entry(addr).or_insert(0) += 1;
                    accepted_events += 1;
                    events.push(TransportEvent::Message {
                        peer,
                        payload: buffer[..size].to_vec(),
                    });
                }
                Err(error)
                    if matches!(error.raw_os_error(), Some(10040) | Some(90)) =>
                {
                    drain_iters += 1;
                    if should_log_drop(&mut self.dropped_datagrams) {
                        eprintln!(
                            "opendst-net: dropping OS-truncated oversized UDP datagram (dropped total: {}): {error}",
                            self.dropped_datagrams
                        );
                    }
                    continue;
                }
                Err(error)
                    if error.kind() == ErrorKind::WouldBlock
                        || error.kind() == ErrorKind::ConnectionReset =>
                {
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(events)
    }

    fn send(
        &mut self,
        peer: PeerId,
        _mode: DeliveryMode,
        payload: &[u8],
    ) -> Result<(), TransportError> {
        if payload.len() > MAX_UDP_PACKET {
            return Err(TransportError::PacketTooLarge {
                size: payload.len(),
                max: MAX_UDP_PACKET,
            });
        }
        let addr = self
            .addrs_by_peer
            .get(&peer)
            .copied()
            .ok_or(TransportError::UnknownPeer(peer))?;
        self.socket.send_to(payload, addr)?;
        Ok(())
    }

    fn disconnect(&mut self, peer: PeerId) -> Result<(), TransportError> {
        let addr = self
            .addrs_by_peer
            .remove(&peer)
            .ok_or(TransportError::UnknownPeer(peer))?;
        self.peers_by_addr.remove(&addr);
        self.peer_meta.remove(&peer);
        self.pending_events
            .push(TransportEvent::Disconnected(peer));
        Ok(())
    }

    fn peer_count(&self) -> usize {
        self.addrs_by_peer.len()
    }
}

pub struct UdpClientTransport {
    socket: UdpSocket,
    remote_addr: SocketAddr,
    connected: bool,
    pending_connected_event: bool,
    pending_events: Vec<TransportEvent>,
    dropped_datagrams: u64,
}

impl UdpClientTransport {
    pub fn connect<A: ToSocketAddrs>(remote: A) -> Result<Self, TransportError> {
        let remote_addr = remote
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| TransportError::InvalidAddress("address resolved to no endpoints".into()))?;
        let bind_addr = match remote_addr {
            SocketAddr::V4(addr) if addr.ip().is_loopback() => {
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)
            }
            SocketAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
            SocketAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
        };
        let socket = UdpSocket::bind(bind_addr)?;
        socket.set_nonblocking(true)?;
        socket.connect(remote_addr)?;
        Ok(Self {
            socket,
            remote_addr,
            connected: true,
            pending_connected_event: true,
            pending_events: Vec::new(),
            dropped_datagrams: 0,
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, TransportError> {
        Ok(self.socket.local_addr()?)
    }

    pub fn remote_addr(&self) -> SocketAddr {
        self.remote_addr
    }
}

impl ClientTransport for UdpClientTransport {
    fn poll_events(&mut self) -> Result<Vec<TransportEvent>, TransportError> {
        let mut events = std::mem::take(&mut self.pending_events);
        if self.pending_connected_event {
            events.push(TransportEvent::Connected(PeerId(0)));
            self.pending_connected_event = false;
        }
        if !self.connected {
            return Ok(events);
        }
        let deadline = Instant::now() + MAX_POLL_DURATION;
        let mut buffer = [0u8; MAX_UDP_PACKET + 1];
        let mut accepted_events = 0usize;
        let mut drain_iters = 0usize;
        while accepted_events < MAX_ACCEPTED_EVENTS_PER_POLL
            && drain_iters < MAX_DRAIN_ITERS_PER_POLL
        {
            if drain_iters > 0 && (drain_iters & 31) == 0 && Instant::now() >= deadline {
                break;
            }
            match self.socket.recv(&mut buffer) {
                Ok(size) => {
                    drain_iters += 1;
                    if size > MAX_UDP_PACKET {
                        if should_log_drop(&mut self.dropped_datagrams) {
                            eprintln!(
                                "opendst-net: client dropping oversized UDP datagram ({size} > {MAX_UDP_PACKET}) from {} (dropped total: {})",
                                self.remote_addr,
                                self.dropped_datagrams
                            );
                        }
                        continue;
                    }
                    accepted_events += 1;
                    events.push(TransportEvent::Message {
                        peer: PeerId(0),
                        payload: buffer[..size].to_vec(),
                    });
                }
                Err(error)
                    if matches!(error.raw_os_error(), Some(10040) | Some(90)) =>
                {
                    drain_iters += 1;
                    if should_log_drop(&mut self.dropped_datagrams) {
                        eprintln!(
                            "opendst-net: client dropping OS-truncated oversized UDP datagram (dropped total: {}): {error}",
                            self.dropped_datagrams
                        );
                    }
                    continue;
                }
                Err(error)
                    if error.kind() == ErrorKind::WouldBlock
                        || error.kind() == ErrorKind::ConnectionReset =>
                {
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(events)
    }

    fn send(&mut self, _mode: DeliveryMode, payload: &[u8]) -> Result<(), TransportError> {
        if payload.len() > MAX_UDP_PACKET {
            return Err(TransportError::PacketTooLarge {
                size: payload.len(),
                max: MAX_UDP_PACKET,
            });
        }
        if !self.connected {
            return Err(TransportError::NotConnected);
        }
        self.socket.send(payload)?;
        Ok(())
    }

    fn is_connected(&self) -> bool {
        self.connected
    }

    fn disconnect(&mut self) -> Result<(), TransportError> {
        if !self.connected {
            return Err(TransportError::NotConnected);
        }
        self.connected = false;
        self.pending_events
            .push(TransportEvent::Disconnected(PeerId(0)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn oversized_udp_datagram_is_dropped_without_closing_server() {
        let mut server = UdpServerTransport::bind("127.0.0.1:0").expect("bind UDP server");
        let server_addr = server.local_addr().expect("read server local addr");

        let sender = UdpSocket::bind("127.0.0.1:0").expect("bind raw UDP sender");
        let oversized = vec![0xABu8; 1464];
        sender
            .send_to(&oversized, server_addr)
            .expect("send oversized 1464-byte UDP datagram");

        let valid_payload = b"opendst-valid-packet";
        let mut client =
            UdpClientTransport::connect(server_addr).expect("connect valid UDP client");
        client
            .send(DeliveryMode::Unreliable, valid_payload)
            .expect("send valid UDP packet");

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut received_valid = false;
        while Instant::now() < deadline && !received_valid {
            let events = server
                .poll_events()
                .expect("oversized datagram must not fail or close server");
            for event in events {
                if let TransportEvent::Message { payload, .. } = event {
                    assert!(
                        payload.len() <= MAX_UDP_PACKET,
                        "server must drop oversized datagrams (got {} bytes)",
                        payload.len()
                    );
                    assert_ne!(payload, oversized);
                    if payload == valid_payload {
                        received_valid = true;
                    }
                }
            }
            if !received_valid {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(
            received_valid,
            "server must continue receiving valid UDP packets after dropping an oversized datagram"
        );
    }

    #[test]
    fn oversized_udp_datagram_is_dropped_without_closing_client() {
        let raw_server = UdpSocket::bind("127.0.0.1:0").expect("bind raw UDP server");
        let server_addr = raw_server.local_addr().expect("read raw server addr");

        let mut client =
            UdpClientTransport::connect(server_addr).expect("connect UDP client");
        let client_addr = client.local_addr().expect("read client local addr");

        let oversized = vec![0xCDu8; 1464];
        raw_server
            .send_to(&oversized, client_addr)
            .expect("send oversized 1464-byte UDP datagram to client");

        let valid_payload = b"opendst-valid-client-packet";
        raw_server
            .send_to(valid_payload, client_addr)
            .expect("send valid UDP packet to client");

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut received_valid = false;
        while Instant::now() < deadline && !received_valid {
            let events = client
                .poll_events()
                .expect("oversized datagram must not fail or close client");
            for event in events {
                if let TransportEvent::Message { payload, .. } = event {
                    assert!(
                        payload.len() <= MAX_UDP_PACKET,
                        "client must drop oversized datagrams (got {} bytes)",
                        payload.len()
                    );
                    assert_ne!(payload, oversized);
                    if payload == valid_payload {
                        received_valid = true;
                    }
                }
            }
            if !received_valid {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(
            received_valid,
            "client must continue receiving valid UDP packets after dropping an oversized datagram"
        );
    }

    #[test]
    fn udp_flood_is_bounded_and_does_not_starve_healthy_peer() {
        let mut server = UdpServerTransport::bind("127.0.0.1:0").expect("bind UDP server");
        let server_addr = server.local_addr().expect("read server local addr");

        let flooder = UdpSocket::bind("127.0.0.1:0").expect("bind flooder UDP socket");
        let oversized = vec![0xEFu8; MAX_UDP_PACKET + 256];
        let malformed = vec![0xDEu8; 48];
        for i in 0..1000 {
            let pkt = if i % 2 == 0 { &oversized } else { &malformed };
            let _ = flooder.send_to(pkt, server_addr);
        }

        let valid_payload = b"opendst-healthy-peer-after-flood";
        let mut healthy_client =
            UdpClientTransport::connect(server_addr).expect("connect healthy UDP client");
        healthy_client
            .send(DeliveryMode::Unreliable, valid_payload)
            .expect("send valid packet from healthy client");

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut received_valid = false;
        let mut polls = 0usize;
        while Instant::now() < deadline && !received_valid {
            let t0 = Instant::now();
            let events = server
                .poll_events()
                .expect("bounded poll_events must succeed under UDP flood");
            let poll_elapsed = t0.elapsed();
            assert!(
                poll_elapsed < Duration::from_millis(250),
                "poll_events stalled under flood: {:?}",
                poll_elapsed
            );
            polls += 1;

            let mut per_peer_msgs: HashMap<PeerId, usize> = HashMap::new();
            for event in events {
                if let TransportEvent::Message { peer, payload } = event {
                    assert!(payload.len() <= MAX_UDP_PACKET);
                    *per_peer_msgs.entry(peer).or_insert(0) += 1;
                    if payload == valid_payload {
                        received_valid = true;
                    }
                }
            }
            for (peer, count) in per_peer_msgs {
                assert!(
                    count <= MAX_ACCEPTED_PER_SOURCE_PER_POLL,
                    "peer {peer:?} exceeded per-source poll cap ({count} > {MAX_ACCEPTED_PER_SOURCE_PER_POLL})"
                );
            }
            if !received_valid {
                // Re-send once if OS kernel receive buffer dropped the tail packet during the 1000-packet burst.
                if polls == 4 {
                    healthy_client
                        .send(DeliveryMode::Unreliable, valid_payload)
                        .expect("resend healthy client packet");
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        assert!(
            received_valid,
            "healthy client packet must be delivered promptly without starvation after 1000-packet flood (polls={polls})"
        );
    }

    #[test]
    fn udp_normal_flood_does_not_starve_healthy_peer() {
        let mut server = UdpServerTransport::bind("127.0.0.1:0").expect("bind UDP server");
        let server_addr = server.local_addr().expect("read server local addr");

        let flooder = UdpSocket::bind("127.0.0.1:0").expect("bind flooder UDP socket");
        let normal_flood = vec![0xABu8; 48];
        for _ in 0..1000 {
            let _ = flooder.send_to(&normal_flood, server_addr);
        }

        let valid_payload = b"opendst-healthy-after-normal-flood";
        let mut healthy_client =
            UdpClientTransport::connect(server_addr).expect("connect healthy UDP client");
        healthy_client
            .send(DeliveryMode::Unreliable, valid_payload)
            .expect("send healthy packet");

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut received_valid = false;
        let mut polls = 0usize;
        while Instant::now() < deadline && !received_valid {
            let t0 = Instant::now();
            let events = server.poll_events().expect("poll_events under normal flood");
            assert!(
                t0.elapsed() < Duration::from_millis(100),
                "poll_events took too long under normal flood: {:?}",
                t0.elapsed()
            );
            polls += 1;
            let mut per_peer: HashMap<PeerId, usize> = HashMap::new();
            for event in events {
                if let TransportEvent::Message { peer, payload } = event {
                    *per_peer.entry(peer).or_insert(0) += 1;
                    if payload == valid_payload {
                        received_valid = true;
                    }
                }
            }
            for count in per_peer.values().copied() {
                assert!(count <= MAX_ACCEPTED_PER_SOURCE_PER_POLL);
            }
            if !received_valid && polls == 3 {
                healthy_client
                    .send(DeliveryMode::Unreliable, valid_payload)
                    .expect("resend healthy packet if OS rcvbuf dropped burst tail");
            }
            if !received_valid {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(
            received_valid,
            "healthy peer packet must be delivered despite 1,000 normal-sized flood packets"
        );
        assert!(
            server.dropped_datagrams > 0,
            "over-quota flood packets must be dropped rather than consuming healthy-peer budget"
        );
    }

    #[test]
    fn udp_oversized_1464b_flood_does_not_starve_healthy_peer() {
        let mut server = UdpServerTransport::bind("127.0.0.1:0").expect("bind UDP server");
        let server_addr = server.local_addr().expect("read server local addr");

        let flooder = UdpSocket::bind("127.0.0.1:0").expect("bind oversized flooder UDP socket");
        let oversized_1464 = vec![0xCDu8; 1464];
        for _ in 0..1000 {
            let _ = flooder.send_to(&oversized_1464, server_addr);
        }

        let valid_payload = b"opendst-healthy-after-1464b-flood";
        let mut healthy_client =
            UdpClientTransport::connect(server_addr).expect("connect healthy UDP client");
        healthy_client
            .send(DeliveryMode::Unreliable, valid_payload)
            .expect("send healthy packet");

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut received_valid = false;
        let mut polls = 0usize;
        while Instant::now() < deadline && !received_valid {
            let t0 = Instant::now();
            let events = server
                .poll_events()
                .expect("poll_events under 1464B oversized flood");
            assert!(
                t0.elapsed() < Duration::from_millis(100),
                "poll_events stalled under oversized flood: {:?}",
                t0.elapsed()
            );
            polls += 1;
            for event in events {
                if let TransportEvent::Message { payload, .. } = event {
                    assert!(payload.len() <= MAX_UDP_PACKET);
                    if payload == valid_payload {
                        received_valid = true;
                    }
                }
            }
            if !received_valid && polls == 3 {
                healthy_client
                    .send(DeliveryMode::Unreliable, valid_payload)
                    .expect("resend healthy packet if OS rcvbuf dropped burst tail");
            }
            if !received_valid {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(
            received_valid,
            "healthy peer packet must be delivered despite 1,000 oversized 1464B flood packets"
        );
        assert!(
            server.dropped_datagrams > 0,
            "oversized 1464B packets must be dropped and counted"
        );
    }

    #[test]
    fn unauthenticated_peers_are_bounded_by_max_peers_and_evicted() {
        let mut server = UdpServerTransport::bind("127.0.0.1:0")
            .expect("bind UDP server")
            .with_max_peers(4)
            .with_unauth_peer_ttl(Duration::from_millis(40));
        let server_addr = server.local_addr().expect("read server local addr");

        let mut spoof_sockets = Vec::new();
        for i in 0..12u8 {
            let sock = UdpSocket::bind("127.0.0.1:0").expect("bind spoof socket");
            sock.send_to(&[0xEE, i], server_addr)
                .expect("send spoofed packet");
            spoof_sockets.push(sock);
        }
        std::thread::sleep(Duration::from_millis(5));

        let events = server.poll_events().expect("poll spoofed burst");
        assert!(
            server.peer_count() <= 4,
            "peer_count must not exceed max_peers=4, got {}",
            server.peer_count()
        );
        assert!(
            server.per_source_recvs.len() <= 4,
            "per_source_recvs must not track un-admitted spoofed sources past max_peers=4, got {}",
            server.per_source_recvs.len()
        );
        assert_eq!(server.peers_by_addr.len(), server.peer_count());
        assert_eq!(server.addrs_by_peer.len(), server.peer_count());
        assert_eq!(server.peer_meta.len(), server.peer_count());
        assert_eq!(server.peer_count(), 4);

        // Drain any remaining late-delivered datagrams while max_peers is still saturated.
        let _ = server.poll_events().expect("drain remaining spoofed burst");
        assert!(
            server.per_source_recvs.len() <= 4,
            "per_source_recvs must remain bounded by max_peers=4, got {}",
            server.per_source_recvs.len()
        );

        let connected: Vec<PeerId> = events
            .iter()
            .filter_map(|e| match e {
                TransportEvent::Connected(peer) => Some(*peer),
                _ => None,
            })
            .collect();
        assert_eq!(connected.len(), 4);

        // Immediately evict one malformed unauthenticated peer; slot frees up cleanly.
        server
            .disconnect(connected[0])
            .expect("disconnect malformed peer");
        assert_eq!(server.peer_count(), 3);
        assert_eq!(server.peers_by_addr.len(), 3);
        assert_eq!(server.addrs_by_peer.len(), 3);

        // Mark one peer authenticated so it survives TTL pruning.
        let auth_peer = connected[1];
        server.mark_peer_authenticated(auth_peer);
        assert!(server.is_peer_authenticated(auth_peer));

        // Wait past unauthenticated TTL -> remaining unauthenticated peers are pruned automatically.
        std::thread::sleep(Duration::from_millis(60));
        let prune_events = server.poll_events().expect("poll after unauth TTL");
        assert_eq!(server.peer_count(), 1, "only authenticated peer should remain");
        assert!(server.is_peer_authenticated(auth_peer));
        assert!(prune_events.contains(&TransportEvent::Disconnected(connected[2])));
        assert!(prune_events.contains(&TransportEvent::Disconnected(connected[3])));
        drop(spoof_sockets);
    }
}
