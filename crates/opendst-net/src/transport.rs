//! Platform-neutral UDP transport primitives.

use crate::protocol::MAX_UDP_PACKET;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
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

pub struct UdpServerTransport {
    socket: UdpSocket,
    next_peer_id: u64,
    peers_by_addr: HashMap<SocketAddr, PeerId>,
    addrs_by_peer: HashMap<PeerId, SocketAddr>,
    pending_events: Vec<TransportEvent>,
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
            pending_events: Vec::new(),
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, TransportError> {
        Ok(self.socket.local_addr()?)
    }
}

impl ServerTransport for UdpServerTransport {
    fn poll_events(&mut self) -> Result<Vec<TransportEvent>, TransportError> {
        let mut events = std::mem::take(&mut self.pending_events);
        let mut buffer = [0u8; MAX_UDP_PACKET + 1];
        loop {
            match self.socket.recv_from(&mut buffer) {
                Ok((size, addr)) => {
                    if size > MAX_UDP_PACKET {
                        eprintln!(
                            "opendst-net: dropping oversized UDP datagram ({size} > {MAX_UDP_PACKET}) from {addr}"
                        );
                        continue;
                    }
                    let peer = match self.peers_by_addr.get(&addr).copied() {
                        Some(peer) => peer,
                        None => {
                            let peer = PeerId(self.next_peer_id);
                            self.next_peer_id = self
                                .next_peer_id
                                .checked_add(1)
                                .ok_or(TransportError::Closed)?;
                            self.peers_by_addr.insert(addr, peer);
                            self.addrs_by_peer.insert(peer, addr);
                            events.push(TransportEvent::Connected(peer));
                            peer
                        }
                    };
                    events.push(TransportEvent::Message {
                        peer,
                        payload: buffer[..size].to_vec(),
                    });
                }
                Err(error)
                    if matches!(error.raw_os_error(), Some(10040) | Some(90)) =>
                {
                    eprintln!("opendst-net: dropping OS-truncated oversized UDP datagram: {error}");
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
        let mut buffer = [0u8; MAX_UDP_PACKET + 1];
        loop {
            match self.socket.recv(&mut buffer) {
                Ok(size) => {
                    if size > MAX_UDP_PACKET {
                        eprintln!(
                            "opendst-net: client dropping oversized UDP datagram ({size} > {MAX_UDP_PACKET}) from {}",
                            self.remote_addr
                        );
                        continue;
                    }
                    events.push(TransportEvent::Message {
                        peer: PeerId(0),
                        payload: buffer[..size].to_vec(),
                    });
                }
                Err(error)
                    if matches!(error.raw_os_error(), Some(10040) | Some(90)) =>
                {
                    eprintln!("opendst-net: client dropping OS-truncated oversized UDP datagram: {error}");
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
}
