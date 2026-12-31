//! Frames and bytes by the way they went, counted for a view that shows them.

use std::collections::HashMap;
use std::hash::Hash;

/// `(frames, bytes)`.
type Count = (u64, u64);

/// What went where since the last read. A run that nobody watches has none and pays nothing.
#[derive(Default)]
pub(super) struct Traffic {
    /// By ingress port, egress port and multicast.
    forwarded: HashMap<(usize, usize, bool), Count>,
    /// gPTP by ingress port, egress port (`None`: the node's own clock) and domain number.
    timing: HashMap<(Option<usize>, Option<usize>, u8), Count>,
    /// By port, with the domain number for gPTP and `None` for data.
    sent: HashMap<(usize, Option<u8>), Count>,
    /// Data frames by port and queue.
    sent_queues: HashMap<(usize, u8), Count>,
    /// Frames that a port did not let in.
    discards: HashMap<usize, Count>,
}

fn count<K: Hash + Eq>(counts: &mut HashMap<K, Count>, key: K, bytes: u32) {
    let c = counts.entry(key).or_default();
    c.0 += 1;
    c.1 += u64::from(bytes);
}

/// The counts in the order of their keys; they start again at zero.
fn take<K: Ord, R>(counts: &mut HashMap<K, Count>, row: impl Fn(K, Count) -> R) -> Vec<R> {
    let mut rows: Vec<_> = counts.drain().collect();
    rows.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    rows.into_iter().map(|(k, c)| row(k, c)).collect()
}

impl Traffic {
    /// A bridge queued a frame from one of its ports for another.
    pub(super) fn count_forwarded(
        &mut self,
        ingress: usize,
        egress: usize,
        multicast: bool,
        bytes: u32,
    ) {
        count(&mut self.forwarded, (ingress, egress, multicast), bytes);
    }

    /// A gPTP message went from one port, or the node's clock, to another.
    pub(super) fn count_timing(
        &mut self,
        ingress: Option<usize>,
        egress: Option<usize>,
        domain: u8,
        bytes: u32,
    ) {
        count(&mut self.timing, (ingress, egress, domain), bytes);
    }

    /// A frame started on the wire of `port`.
    pub(super) fn count_sent(&mut self, port: usize, domain: Option<u8>, queue: u8, bytes: u32) {
        count(&mut self.sent, (port, domain), bytes);
        if domain.is_none() {
            count(&mut self.sent_queues, (port, queue), bytes);
        }
    }

    pub(super) fn count_discard(&mut self, port: usize) {
        count(&mut self.discards, port, 0);
    }

    pub(super) fn take_sent_queues(&mut self) -> Vec<(usize, u8, u64)> {
        take(&mut self.sent_queues, |(port, queue), (frames, _)| {
            (port, queue, frames)
        })
    }

    pub(super) fn take_discards(&mut self) -> Vec<(usize, u64)> {
        take(&mut self.discards, |port, (frames, _)| (port, frames))
    }

    pub(super) fn take_forwarded(&mut self) -> Vec<(usize, usize, bool, u64, u64)> {
        take(&mut self.forwarded, |(a, b, multicast), (frames, bytes)| {
            (a, b, multicast, frames, bytes)
        })
    }

    pub(super) fn take_timing(&mut self) -> Vec<crate::view::TimingRow> {
        take(&mut self.timing, |(a, b, domain), (frames, bytes)| {
            (a, b, domain, frames, bytes)
        })
    }

    pub(super) fn take_sent(&mut self) -> Vec<(usize, Option<u8>, u64, u64)> {
        take(&mut self.sent, |(port, domain), (frames, bytes)| {
            (port, domain, frames, bytes)
        })
    }
}
