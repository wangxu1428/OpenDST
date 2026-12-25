//! Deterministic in-memory transports for repeatable multiplayer impairment tests.

use crate::protocol::MAX_UDP_PACKET;
use crate::transport::{
    ClientTransport, DeliveryMode, PeerId, ServerTransport, TransportError, TransportEvent,
};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinkImpairmentConfig {
    pub base_latency_ms: u32,
    pub jitter_ms: u32,
    pub packet_loss_pct: f32,
    pub duplicate_pct: f32,
    pub reorder_pct: f32,
    pub max_bytes_per_sec: u32,
    pub seed: u64,
}

impl Default for LinkImpairmentConfig {
    fn default() -> Self {
        Self {
            base_latency_ms: 0,
            jitter_ms: 0,
            packet_loss_pct: 0.0,
            duplicate_pct: 0.0,
            reorder_pct: 0.0,
            max_bytes_per_sec: 0,
            seed: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Destination {
    Server,
    Client(PeerId),
}

#[derive(Debug)]
struct ScheduledEvent {
    due_ms: u64,
    order: u64,
    destination: Destination,
    event: TransportEvent,
}

#[derive(Debug)]
struct HubInner {
    config: LinkImpairmentConfig,
    now_ms: u64,
    rng: u64,
    next_peer_id: u64,
    next_order: u64,
    clients: BTreeMap<PeerId, bool>,
    default_client: Option<PeerId>,
    server_events: VecDeque<TransportEvent>,
    client_events: HashMap<PeerId, VecDeque<TransportEvent>>,
    scheduled: Vec<ScheduledEvent>,
    peer_bandwidth: HashMap<PeerId, u32>,
    next_send_ms: HashMap<PeerId, u64>,
}

impl HubInner {
    fn new(config: LinkImpairmentConfig) -> Self {
        Self {
            config,
            now_ms: 0,
            rng: config.seed.max(1),
            next_peer_id: 1,
            next_order: 0,
            clients: BTreeMap::new(),
            default_client: None,
            server_events: VecDeque::new(),
            client_events: HashMap::new(),
            scheduled: Vec::new(),
            peer_bandwidth: HashMap::new(),
            next_send_ms: HashMap::new(),
        }
    }

    fn random_u32(&mut self) -> u32 {
        let mut value = self.rng;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.rng = value;
        (value >> 16) as u32
    }

    fn chance(&mut self, percent: f32) -> bool {
        let percent = if percent.is_finite() {
            percent.clamp(0.0, 100.0)
        } else {
            0.0
        };
        ((self.random_u32() % 10_000) as f32) < percent * 100.0
    }

    fn add_client(&mut self) -> PeerId {
        let peer = PeerId(self.next_peer_id);
        self.next_peer_id = self.next_peer_id.saturating_add(1);
        self.clients.insert(peer, true);
        self.client_events.insert(peer, VecDeque::new());
        self.server_events.push_back(TransportEvent::Connected(peer));
        self.client_events
            .get_mut(&peer)
            .expect("client inbox created above")
            .push_back(TransportEvent::Connected(PeerId(0)));
        if self.default_client.is_none() {
            self.default_client = Some(peer);
        }
        peer
    }

    fn enqueue(&mut self, destination: Destination, peer: PeerId, payload: &[u8]) {
        if self.chance(self.config.packet_loss_pct) {
            return;
        }
        let bandwidth = self
            .peer_bandwidth
            .get(&peer)
            .copied()
            .unwrap_or(self.config.max_bytes_per_sec);
        let send_start = self.now_ms.max(*self.next_send_ms.get(&peer).unwrap_or(&self.now_ms));
        let serialization_ms = if bandwidth == 0 {
            0
        } else {
            (payload.len() as u64 * 1000).div_ceil(bandwidth as u64)
        };
        self.next_send_ms.insert(peer, send_start.saturating_add(serialization_ms));
        let jitter = if self.config.jitter_ms == 0 {
            0i64
        } else {
            let range = self.config.jitter_ms as i64;
            (self.random_u32() as i64 % (range * 2 + 1)) - range
        };
        let mut latency = (self.config.base_latency_ms as i64 + jitter).max(0) as u64;
        if self.chance(self.config.reorder_pct) {
            latency = 0;
        }
        let due_ms = send_start
            .saturating_add(serialization_ms)
            .saturating_add(latency);
        let event = match destination {
            Destination::Server => TransportEvent::Message {
                peer,
                payload: payload.to_vec(),
            },
            Destination::Client(client_peer) => {
                let _ = client_peer;
                TransportEvent::Message {
                    peer: PeerId(0),
                    payload: payload.to_vec(),
                }
            }
        };
        self.push_scheduled(destination, due_ms, event.clone());
        if self.chance(self.config.duplicate_pct) {
            self.push_scheduled(destination, due_ms, event);
        }
    }

    fn push_scheduled(&mut self, destination: Destination, due_ms: u64, event: TransportEvent) {
        let order = self.next_order;
        self.next_order = self.next_order.saturating_add(1);
        self.scheduled.push(ScheduledEvent {
            due_ms,
            order,
            destination,
            event,
        });
    }

    fn advance_and_drain(&mut self, destination: Destination) -> Vec<TransportEvent> {
        self.now_ms = self.now_ms.saturating_add(1);
        self.scheduled
            .sort_by_key(|event| (event.due_ms, event.order));
        let mut ready = Vec::new();
        let mut pending = Vec::with_capacity(self.scheduled.len());
        for event in self.scheduled.drain(..) {
            if event.due_ms <= self.now_ms {
                match event.destination {
                    Destination::Server => self.server_events.push_back(event.event),
                    Destination::Client(peer) => {
                        if let Some(inbox) = self.client_events.get_mut(&peer) {
                            inbox.push_back(event.event);
                        }
                    }
                }
            } else {
                pending.push(event);
            }
        }
        self.scheduled = pending;
        match destination {
            Destination::Server => ready.extend(self.server_events.drain(..)),
            Destination::Client(peer) => {
                if let Some(inbox) = self.client_events.get_mut(&peer) {
                    ready.extend(inbox.drain(..));
                }
            }
        }
        ready
    }

    fn disconnect_peer(&mut self, peer: PeerId) -> Result<(), TransportError> {
        let Some(active) = self.clients.get_mut(&peer) else {
            return Err(TransportError::UnknownPeer(peer));
        };
        if !*active {
            return Err(TransportError::NotConnected);
        }
        *active = false;
        self.scheduled
            .retain(|scheduled| match (&scheduled.destination, &scheduled.event) {
                (Destination::Client(destination_peer), _) => *destination_peer != peer,
                (Destination::Server, TransportEvent::Message { peer: source_peer, .. }) => {
                    *source_peer != peer
                }
                (Destination::Server, _) => true,
            });
        self.server_events.push_back(TransportEvent::Disconnected(peer));
        if let Some(inbox) = self.client_events.get_mut(&peer) {
            inbox.push_back(TransportEvent::Disconnected(PeerId(0)));
        }
        Ok(())
    }
}

/// A shared virtual network. It implements the server traits and acts as a client
/// for the first attached peer; use `client_transport` for other peers.
#[derive(Debug, Clone)]
pub struct SimulatedNetworkHub {
    inner: Arc<Mutex<HubInner>>,
}

impl SimulatedNetworkHub {
    pub fn new(config: LinkImpairmentConfig) -> Self {
        Self {
            inner: Arc::new(Mutex::new(HubInner::new(config))),
        }
    }

    pub fn connect_client(&mut self) -> PeerId {
        self.inner.lock().expect("simulated network lock poisoned").add_client()
    }

    pub fn client_transport(&self, peer: PeerId) -> SimulatedClientTransport {
        SimulatedClientTransport {
            inner: Arc::clone(&self.inner),
            peer,
        }
    }

    pub fn set_peer_bandwidth_bytes_per_sec(&mut self, peer: PeerId, bytes_per_sec: u32) {
        self.inner
            .lock()
            .expect("simulated network lock poisoned")
            .peer_bandwidth
            .insert(peer, bytes_per_sec);
    }

    pub fn virtual_time_ms(&self) -> u64 {
        self.inner.lock().expect("simulated network lock poisoned").now_ms
    }
}

#[derive(Debug, Clone)]
pub struct SimulatedClientTransport {
    inner: Arc<Mutex<HubInner>>,
    peer: PeerId,
}

impl ServerTransport for SimulatedNetworkHub {
    fn poll_events(&mut self) -> Result<Vec<TransportEvent>, TransportError> {
        Ok(self
            .inner
            .lock()
            .expect("simulated network lock poisoned")
            .advance_and_drain(Destination::Server))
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
        let mut inner = self.inner.lock().expect("simulated network lock poisoned");
        if inner.clients.get(&peer) != Some(&true) {
            return Err(TransportError::UnknownPeer(peer));
        }
        inner.enqueue(Destination::Client(peer), peer, payload);
        Ok(())
    }

    fn disconnect(&mut self, peer: PeerId) -> Result<(), TransportError> {
        self.inner
            .lock()
            .expect("simulated network lock poisoned")
            .disconnect_peer(peer)
    }

    fn peer_count(&self) -> usize {
        self.inner
            .lock()
            .expect("simulated network lock poisoned")
            .clients
            .values()
            .filter(|active| **active)
            .count()
    }
}

impl ClientTransport for SimulatedNetworkHub {
    fn poll_events(&mut self) -> Result<Vec<TransportEvent>, TransportError> {
        let mut inner = self.inner.lock().expect("simulated network lock poisoned");
        let peer = inner.default_client.ok_or(TransportError::NotConnected)?;
        Ok(inner.advance_and_drain(Destination::Client(peer)))
    }

    fn send(&mut self, _mode: DeliveryMode, payload: &[u8]) -> Result<(), TransportError> {
        if payload.len() > MAX_UDP_PACKET {
            return Err(TransportError::PacketTooLarge {
                size: payload.len(),
                max: MAX_UDP_PACKET,
            });
        }
        let mut inner = self.inner.lock().expect("simulated network lock poisoned");
        let peer = inner.default_client.ok_or(TransportError::NotConnected)?;
        if inner.clients.get(&peer) != Some(&true) {
            return Err(TransportError::NotConnected);
        }
        inner.enqueue(Destination::Server, peer, payload);
        Ok(())
    }

    fn is_connected(&self) -> bool {
        let inner = self.inner.lock().expect("simulated network lock poisoned");
        inner
            .default_client
            .and_then(|peer| inner.clients.get(&peer))
            .copied()
            .unwrap_or(false)
    }

    fn disconnect(&mut self) -> Result<(), TransportError> {
        let mut inner = self.inner.lock().expect("simulated network lock poisoned");
        let peer = inner.default_client.ok_or(TransportError::NotConnected)?;
        inner.disconnect_peer(peer)
    }
}

impl ClientTransport for SimulatedClientTransport {
    fn poll_events(&mut self) -> Result<Vec<TransportEvent>, TransportError> {
        let mut inner = self.inner.lock().expect("simulated network lock poisoned");
        if inner.clients.get(&self.peer) != Some(&true) {
            let events = inner
                .client_events
                .get_mut(&self.peer)
                .map(|inbox| inbox.drain(..).collect())
                .unwrap_or_default();
            return Ok(events);
        }
        Ok(inner.advance_and_drain(Destination::Client(self.peer)))
    }

    fn send(&mut self, _mode: DeliveryMode, payload: &[u8]) -> Result<(), TransportError> {
        if payload.len() > MAX_UDP_PACKET {
            return Err(TransportError::PacketTooLarge {
                size: payload.len(),
                max: MAX_UDP_PACKET,
            });
        }
        let mut inner = self.inner.lock().expect("simulated network lock poisoned");
        if inner.clients.get(&self.peer) != Some(&true) {
            return Err(TransportError::NotConnected);
        }
        inner.enqueue(Destination::Server, self.peer, payload);
        Ok(())
    }

    fn is_connected(&self) -> bool {
        self.inner
            .lock()
            .expect("simulated network lock poisoned")
            .clients
            .get(&self.peer)
            .copied()
            .unwrap_or(false)
    }

    fn disconnect(&mut self) -> Result<(), TransportError> {
        self.inner
            .lock()
            .expect("simulated network lock poisoned")
            .disconnect_peer(self.peer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{decode_packet, encode_packet, PacketKind};
    use crate::queue::BoundedOutboundQueue;
    use crate::session::{ClientCommandPacket, InputValidator, NetCommandKind};

    #[test]
    fn duplicate_and_reordered_commands_never_double_commit() {
        let config = LinkImpairmentConfig {
            base_latency_ms: 1,
            jitter_ms: 2,
            packet_loss_pct: 20.0,
            duplicate_pct: 25.0,
            reorder_pct: 15.0,
            max_bytes_per_sec: 0,
            seed: 1234,
        };
        let mut hub = SimulatedNetworkHub::new(config);
        let peer = hub.connect_client();
        let mut client = hub.client_transport(peer);
        for seq in 0..128 {
            let packet = ClientCommandPacket {
                client_seq: seq,
                client_tick: 10,
                kind: NetCommandKind::HarvestResource {
                    target_raw: 55,
                    amount: 1,
                },
            };
            client
                .send(DeliveryMode::Unreliable, &packet.encode())
                .unwrap();
        }
        let mut validator = InputValidator::new(512);
        for _ in 0..500 {
            let events = ServerTransport::poll_events(&mut hub).unwrap();
            for event in events {
                if let TransportEvent::Message { payload, .. } = event {
                    if let Ok(packet) = ClientCommandPacket::decode(&payload) {
                        let _ = validator.validate(packet, 10);
                    }
                }
            }
        }
        let stats = validator.stats();
        assert!(stats.accepted_commands <= 128);
        assert!(stats.duplicate_commands_dropped > 0);
        assert_eq!(hub.peer_count(), 1);

        let mut tampered = encode_packet(PacketKind::ClientCommand, 1, 10, b"command").unwrap();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x80;
        assert!(decode_packet(&tampered).is_err());
    }

    #[test]
    fn slow_client_backpressure_coalesces_snapshots_without_blocking_server() {
        let mut hub = SimulatedNetworkHub::new(LinkImpairmentConfig::default());
        let slow_peer = hub.connect_client();
        let fast_peer = hub.connect_client();
        let mut slow = hub.client_transport(slow_peer);
        let mut fast = hub.client_transport(fast_peer);
        let mut slow_queue = BoundedOutboundQueue::new(3, 2, 5);
        hub.set_peer_bandwidth_bytes_per_sec(slow_peer, 10);
        ServerTransport::send(&mut hub, slow_peer, DeliveryMode::Unreliable, b"slow").unwrap();
        ServerTransport::send(&mut hub, fast_peer, DeliveryMode::Unreliable, b"fast").unwrap();
        let fast_events = fast.poll_events().unwrap();
        assert!(fast_events.iter().any(|event| matches!(event, TransportEvent::Message { .. })));
        assert!(!slow.poll_events().unwrap().iter().any(|event| matches!(event, TransportEvent::Message { .. })));
        assert!(ServerTransport::poll_events(&mut hub).unwrap().iter().filter(|event| matches!(event, TransportEvent::Connected(_))).count() >= 2);
        let tick_at_start = hub.virtual_time_ms();
        let mut fast_messages = 0;
        for tick in 0..20u8 {
            slow_queue.enqueue_snapshot(vec![tick; 24]);
            ServerTransport::send(
                &mut hub,
                slow_peer,
                DeliveryMode::Unreliable,
                &[tick; 24],
            )
            .unwrap();
            ServerTransport::send(
                &mut hub,
                fast_peer,
                DeliveryMode::Unreliable,
                &[tick; 24],
            )
            .unwrap();
            fast_messages += fast
                .poll_events()
                .unwrap()
                .iter()
                .filter(|event| matches!(event, TransportEvent::Message { .. }))
                .count();
        }
        assert!(slow_queue.snapshot_depth() <= slow_queue.max_snapshot_depth());
        assert!(slow_queue.coalesced_snapshots() > 0);
        assert_eq!(fast_messages, 20);
        assert!(hub.virtual_time_ms() - tick_at_start < 30);
        ClientTransport::disconnect(&mut slow).unwrap();
        assert_eq!(hub.peer_count(), 1);
    }
}
