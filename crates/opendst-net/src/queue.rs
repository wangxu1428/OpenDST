//! Bounded per-client outbound queues with snapshot coalescing.

use crate::transport::{DeliveryMode, PeerId, ServerTransport, TransportError};
use std::collections::VecDeque;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboundKind {
    Snapshot,
    ReliableControl,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundMessage {
    pub kind: OutboundKind,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuePushError {
    /// The caller retains the message and can retry or persist it.
    pub payload: Vec<u8>,
    pub disconnect_required: bool,
}

#[derive(Debug)]
struct QueuedMessage {
    message: OutboundMessage,
    enqueued_at: Instant,
}

/// A non-blocking queue pair for presentation snapshots and reliable controls.
#[derive(Debug)]
pub struct BoundedOutboundQueue {
    snapshots: VecDeque<QueuedMessage>,
    reliable: VecDeque<QueuedMessage>,
    max_snapshot_depth: usize,
    max_reliable_depth: usize,
    max_stall_ticks: u32,
    reliable_stall_since: Option<u32>,
    baseline_invalidated: bool,
    coalesced_snapshots: u64,
    bytes_sent: u64,
    bytes_received: u64,
    created_at: Instant,
}

impl BoundedOutboundQueue {
    pub fn new(max_snapshot_depth: usize, max_reliable_depth: usize, max_stall_ticks: u32) -> Self {
        Self {
            snapshots: VecDeque::new(),
            reliable: VecDeque::new(),
            max_snapshot_depth: max_snapshot_depth.max(1),
            max_reliable_depth: max_reliable_depth.max(1),
            max_stall_ticks,
            reliable_stall_since: None,
            baseline_invalidated: false,
            coalesced_snapshots: 0,
            bytes_sent: 0,
            bytes_received: 0,
            created_at: Instant::now(),
        }
    }

    pub fn enqueue_snapshot(&mut self, payload: Vec<u8>) {
        if self.snapshots.len() >= self.max_snapshot_depth {
            self.snapshots.pop_front();
            self.coalesced_snapshots += 1;
            self.baseline_invalidated = true;
        }
        self.snapshots.push_back(QueuedMessage {
            message: OutboundMessage {
                kind: OutboundKind::Snapshot,
                payload,
            },
            enqueued_at: Instant::now(),
        });
    }

    /// On a full reliable queue, returns ownership of the unqueued control message.
    pub fn enqueue_reliable(
        &mut self,
        payload: Vec<u8>,
        current_tick: u32,
    ) -> Result<(), QueuePushError> {
        if self.reliable.len() >= self.max_reliable_depth {
            let stalled_at = *self.reliable_stall_since.get_or_insert(current_tick);
            return Err(QueuePushError {
                payload,
                disconnect_required: current_tick.wrapping_sub(stalled_at) >= self.max_stall_ticks,
            });
        }
        self.reliable_stall_since = None;
        self.reliable.push_back(QueuedMessage {
            message: OutboundMessage {
                kind: OutboundKind::ReliableControl,
                payload,
            },
            enqueued_at: Instant::now(),
        });
        Ok(())
    }

    pub fn pop_next(&mut self) -> Option<OutboundMessage> {
        self.reliable
            .pop_front()
            .or_else(|| self.snapshots.pop_front())
            .map(|queued| queued.message)
    }

    /// Sends one item and removes it only after transport accepts the datagram.
    pub fn flush_next(
        &mut self,
        transport: &mut dyn ServerTransport,
        peer: PeerId,
    ) -> Result<bool, TransportError> {
        let Some(next) = self
            .reliable
            .front()
            .or_else(|| self.snapshots.front())
            .map(|queued| queued.message.clone())
        else {
            return Ok(false);
        };
        let mode = match next.kind {
            OutboundKind::Snapshot => DeliveryMode::Unreliable,
            OutboundKind::ReliableControl => DeliveryMode::ReliableOrdered,
        };
        transport.send(peer, mode, &next.payload)?;
        let sent = match next.kind {
            OutboundKind::Snapshot => self.snapshots.pop_front(),
            OutboundKind::ReliableControl => self.reliable.pop_front(),
        };
        if sent.is_some() {
            self.record_sent(next.payload.len());
        }
        Ok(sent.is_some())
    }

    pub fn queue_depth(&self) -> usize {
        self.snapshots.len() + self.reliable.len()
    }

    pub fn snapshot_depth(&self) -> usize {
        self.snapshots.len()
    }

    pub fn reliable_depth(&self) -> usize {
        self.reliable.len()
    }

    pub fn max_snapshot_depth(&self) -> usize {
        self.max_snapshot_depth
    }

    pub fn baseline_invalidated(&self) -> bool {
        self.baseline_invalidated
    }

    pub fn take_baseline_invalidated(&mut self) -> bool {
        std::mem::take(&mut self.baseline_invalidated)
    }

    pub fn coalesced_snapshots(&self) -> u64 {
        self.coalesced_snapshots
    }

    pub fn record_received(&mut self, byte_count: usize) {
        self.bytes_received = self.bytes_received.saturating_add(byte_count as u64);
    }

    pub fn bytes_sent(&self) -> u64 {
        self.bytes_sent
    }

    pub fn bytes_received(&self) -> u64 {
        self.bytes_received
    }

    pub fn record_sent(&mut self, byte_count: usize) {
        self.bytes_sent = self.bytes_sent.saturating_add(byte_count as u64);
    }

    pub fn oldest_wait_us(&self) -> u64 {
        self.reliable
            .front()
            .into_iter()
            .chain(self.snapshots.front())
            .map(|queued| queued.enqueued_at.elapsed().as_micros().min(u64::MAX as u128) as u64)
            .max()
            .unwrap_or(0)
    }

    pub fn bandwidth_bps(&self) -> u64 {
        let elapsed_us = self.created_at.elapsed().as_micros().max(1);
        ((self.bytes_sent as u128 + self.bytes_received as u128) * 8_000_000 / elapsed_us)
            .min(u64::MAX as u128) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_coalesce_but_reliable_messages_are_preserved() {
        let mut queue = BoundedOutboundQueue::new(2, 1, 3);
        queue.enqueue_snapshot(vec![1]);
        queue.enqueue_snapshot(vec![2]);
        queue.enqueue_snapshot(vec![3]);
        assert_eq!(queue.snapshot_depth(), 2);
        assert_eq!(queue.coalesced_snapshots(), 1);
        assert!(queue.take_baseline_invalidated());
        assert!(!queue.baseline_invalidated());

        queue.enqueue_reliable(vec![4], 10).unwrap();
        let blocked = queue.enqueue_reliable(vec![5], 10).unwrap_err();
        assert_eq!(blocked.payload, vec![5]);
        assert!(!blocked.disconnect_required);
        let stalled = queue.enqueue_reliable(vec![6], 13).unwrap_err();
        assert!(stalled.disconnect_required);
        assert_eq!(queue.pop_next().unwrap().payload, vec![4]);
        assert_eq!(queue.pop_next().unwrap().payload, vec![2]);
        queue.record_sent(1);
        queue.record_sent(1);
        assert_eq!(queue.bytes_sent(), 2);
    }

    #[test]
    fn failed_transport_send_keeps_reliable_control_queued() {
        let mut queue = BoundedOutboundQueue::new(1, 1, 3);
        queue.enqueue_reliable(vec![7, 8], 1).unwrap();
        let mut hub = crate::impairment::SimulatedNetworkHub::new(
            crate::impairment::LinkImpairmentConfig::default(),
        );
        assert!(queue.flush_next(&mut hub, PeerId(99)).is_err());
        assert_eq!(queue.reliable_depth(), 1);
        let peer = hub.connect_client();
        assert!(queue.flush_next(&mut hub, peer).unwrap());
        assert_eq!(queue.reliable_depth(), 0);
        assert_eq!(queue.bytes_sent(), 2);
    }
}
