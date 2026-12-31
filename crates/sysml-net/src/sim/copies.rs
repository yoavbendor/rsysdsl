//! Keep one lifetime per original Ethernet fragment, regardless of the
//! branches it takes. Loss is committed only when no copy is left in flight.

use super::*;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct Fragment {
    stream: u32,
    frame: u32,
    dgram: u32,
    frag: u16,
}

impl Fragment {
    fn of(frame: &Frame) -> Option<Self> {
        match frame.payload {
            Payload::Data {
                stream,
                frame,
                dgram,
                frag,
                ..
            } => Some(Self {
                stream,
                frame,
                dgram,
                frag,
            }),
            Payload::Ptp { .. } | Payload::External { .. } | Payload::Group(_) => None,
        }
    }
}

#[derive(Default)]
struct Flight {
    pending: usize,
    delivered: Vec<usize>,
}

#[derive(Default)]
pub(super) struct CopyTracker(HashMap<Fragment, Flight>);

impl CopyTracker {
    pub(super) fn start(&mut self, frame: &Frame, count: usize) {
        let fragment = Fragment::of(frame).expect("data release");
        let previous = self.0.insert(
            fragment,
            Flight {
                pending: count,
                ..Flight::default()
            },
        );
        debug_assert!(previous.is_none() && count > 0);
    }

    pub(super) fn branch(&mut self, frame: &Frame, outputs: usize) {
        if outputs > 1 && !frame.mirrored {
            if let Some(fragment) = Fragment::of(frame) {
                self.0.get_mut(&fragment).expect("live fragment").pending += outputs - 1;
            }
        }
    }
}

/// A persistent per-copy path. Separate copies can legitimately converge
/// on the same egress. Only recurrence in the same path is suppressed.
#[derive(Debug)]
pub(super) struct EgressVisit {
    pub(super) port: usize,
    pub(super) vid: u16,
    pub(super) previous: Option<Arc<EgressVisit>>,
}

impl EgressVisit {
    pub(super) fn contains(&self, port: usize, vid: u16) -> bool {
        let mut visit = Some(self);
        while let Some(current) = visit {
            if current.port == port && current.vid == vid {
                return true;
            }
            visit = current.previous.as_deref();
        }
        false
    }
}

impl NetSim {
    /// Retire one wire copy. True means this is a new fragment for this listener.
    pub(super) fn settle_copy(&mut self, now: u64, frame: &Frame, listener: Option<usize>) -> bool {
        if frame.mirrored {
            return false;
        }
        let (Some(copies), Some(fragment)) = (&mut self.copies, Fragment::of(frame)) else {
            return listener.is_some();
        };
        let state = copies.0.get_mut(&fragment).expect("live fragment");
        let first_delivery = listener.is_some_and(|listener| {
            if state.delivered.contains(&listener) {
                return false;
            }
            state.delivered.push(listener);
            true
        });
        state.pending -= 1;
        if state.pending == 0 {
            let final_state = copies.0.remove(&fragment).expect("settled fragment");
            let expected = if frame.mcast == 0 {
                vec![fragment.stream as usize]
            } else {
                self.multicast.groups[frame.mcast as usize - 1]
                    .members
                    .clone()
            };
            for listener in expected {
                if !final_state.delivered.contains(&listener) {
                    self.lose_frame(now, listener, fragment.frame);
                }
            }
        }
        first_delivery
    }
}
