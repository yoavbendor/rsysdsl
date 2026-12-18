//! Bridge classifiers on packet bytes: TCAM rules match the frame's header window at ingress,
//! at the bridge's `parserDepth`, and drop, re-mark or count it.

use super::*;
use crate::spec::TcamAction;

impl NetSim {
    /// Apply the ingress bridge's TCAM rules to `frame`; the first matching rule acts.
    /// Returns false when the frame was dropped. Frames without a packet (gPTP) and end
    /// stations pass unchanged.
    pub(super) fn classify(&mut self, now: u64, port: usize, frame: &mut Frame) -> bool {
        let node = self.ports[port].node;
        let Some(b) = self.nodes[node].bridge.as_ref() else {
            return true;
        };
        if b.tcam.is_empty() {
            return true;
        }
        let Some(pkt) = frame.pkt.as_ref() else {
            return true;
        };
        let depth = b.parser_depth_b as usize;
        let hit = b.tcam.iter().position(|r| {
            r.offset as usize + r.value.len() <= depth
                && pkt.matches(r.offset as usize, &r.value, &r.mask)
        });
        let Some(i) = hit else {
            return true;
        };
        let action = b.tcam[i].action;
        let id = self.nodes[node].tcam_ids[i];
        self.obs.add(now, id, 1.0);
        match action {
            TcamAction::Count => true,
            TcamAction::SetPcp(p) => {
                let p = p.min(7);
                if let Some(pkt) = frame.pkt.as_mut() {
                    if Arc::make_mut(pkt).set_pcp(p) {
                        frame.pcp = p;
                    }
                }
                true
            }
            TcamAction::Drop => {
                let at = self.nodes[node].loc;
                self.log(now, EventKind::Drop, at, frame, 0, 0.0, Note::TcamDrop);
                if let Some(up) = self.ports[port].peer {
                    self.mark_lost(now, frame, up);
                }
                false
            }
        }
    }
}
