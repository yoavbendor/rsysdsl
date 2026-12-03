//! Exhaustive explicit-state BFS/DFID verification of IEEE 802.1AS BMCA failover & holdover
//! safety (`PTP-004`) for the `ptp-switch` SysML v2 model.
//!
//! Drives the model's generated `PtpPortRole::dispatch_with(...)` state machine and evaluates
//! `BmcaFailoverSafetyRequirement::evaluate()` across every reachable interleaving of
//! Grandmaster loss, link flaps, and failover transitions.

use ptp_switch::ptp_switch_model::{
    BmcaAnnounceEvent, BmcaFailoverSafetyRequirement, CoreTimeAwareSwitch, GmLossEvent,
    LinkFaultEvent, PtpPortRole,
};
use sysml_dsl::prelude::{EvaluableRequirement, SafetyGoal, StepOutcome};
use sysml_sim::bfs::{
    check_bfs, check_dfid, mix64, BfsConfig, BfsModel, BfsReport, BfsStatus, BitPacker,
    BitUnpacker, RegisteredBfsCheck,
};

use crate::MODEL_NAME;

/// Bit-packed BMCA redundant-GM + bridge port state in a single `u64` word.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PackedBmcaState(pub u64);

impl PackedBmcaState {
    #[allow(clippy::too_many_arguments)]
    pub fn pack(
        gm1_alive: bool,
        gm2_alive: bool,
        gm1_link_up: bool,
        gm2_link_up: bool,
        gm1_active: bool,
        gm2_active: bool,
        sw_role: PtpPortRole,
        faults_injected: u8,
    ) -> Self {
        let role_bits: u64 = match sw_role {
            PtpPortRole::Listening => 0,
            PtpPortRole::Slave => 1,
            PtpPortRole::Master => 2,
            PtpPortRole::Holdover => 3,
            PtpPortRole::Faulty => 4,
        };
        let mut p = BitPacker::new();
        p.push_bool(gm1_alive)
            .push_bool(gm2_alive)
            .push_bool(gm1_link_up)
            .push_bool(gm2_link_up)
            .push_bool(gm1_active)
            .push_bool(gm2_active)
            .push_bits(role_bits, 3)
            .push_bits(faults_injected.min(3) as u64, 2);
        Self(p.finish())
    }

    #[allow(clippy::type_complexity)]
    pub fn unpack(self) -> (bool, bool, bool, bool, bool, bool, PtpPortRole, u8) {
        let mut u = BitUnpacker::new(self.0);
        let gm1_alive = u.next_bool();
        let gm2_alive = u.next_bool();
        let gm1_link_up = u.next_bool();
        let gm2_link_up = u.next_bool();
        let gm1_active = u.next_bool();
        let gm2_active = u.next_bool();
        let sw_role = match u.next_bits(3) {
            0 => PtpPortRole::Listening,
            1 => PtpPortRole::Slave,
            2 => PtpPortRole::Master,
            3 => PtpPortRole::Holdover,
            _ => PtpPortRole::Faulty,
        };
        let faults = u.next_bits(2) as u8;
        (
            gm1_alive,
            gm2_alive,
            gm1_link_up,
            gm2_link_up,
            gm1_active,
            gm2_active,
            sw_role,
            faults,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BmcaAction {
    SyncHeartbeat,
    LockToGm1,
    FailoverToGm2,
    Gm1SignalLoss,
    Gm2SignalLoss,
    Gm1Recover,
    Gm2Recover,
    Gm1LinkDown,
    Gm1LinkUp,
    EnterHoldover,
    SwitchLinkFault,
    SwitchLinkRecover,
}

/// Exhaustive BFS model for redundant-GM BMCA failover & holdover safety (`PTP-004`).
pub struct BmcaBfsModel {
    pub sw: CoreTimeAwareSwitch,
    pub max_faults: u8,
    /// When `false`, disables priority tie-break so GM2 can assert master while GM1 is active
    /// (deliberately broken variant proving BFS detects split-brain violations).
    pub enforce_tiebreak: bool,
}

impl BmcaBfsModel {
    pub fn nominal() -> Self {
        Self {
            sw: CoreTimeAwareSwitch::default(),
            max_faults: 2,
            enforce_tiebreak: true,
        }
    }

    pub fn broken_tiebreak() -> Self {
        Self {
            sw: CoreTimeAwareSwitch::default(),
            max_faults: 2,
            enforce_tiebreak: false,
        }
    }
}

impl BfsModel for BmcaBfsModel {
    type State = PackedBmcaState;
    type Action = BmcaAction;

    fn init(&self, out: &mut Vec<Self::State>) {
        out.push(PackedBmcaState::pack(
            true,
            true,
            true,
            true,
            true,
            false,
            PtpPortRole::initial_state(),
            0,
        ));
    }

    fn fingerprint(&self, state: &Self::State) -> u64 {
        mix64(state.0)
    }

    fn successors(&self, state: &Self::State, emit: &mut impl FnMut(Self::Action, Self::State)) {
        let (gm1_ok, gm2_ok, l1_up, l2_up, gm1_act, gm2_act, role, faults) = state.unpack();
        let gm1_reachable = gm1_ok && l1_up;
        let gm2_reachable = gm2_ok && l2_up;

        // 0. Steady-state gPTP Sync heartbeat when locked to an active GM.
        if role == PtpPortRole::Slave && (gm1_act || gm2_act) {
            emit(BmcaAction::SyncHeartbeat, *state);
        }

        // 1. Primary GM1 announce -> bridge locks as Slave; GM2 yields if tie-break is active.
        if gm1_reachable && (!gm1_act || role != PtpPortRole::Slave) {
            let mut next_role = role;
            let ev = BmcaAnnounceEvent {
                gm_available: 1.0,
                promote_master: 0.0,
            };
            if let StepOutcome::Moved(r) = next_role.dispatch_with(&ev, &self.sw) {
                next_role = r;
            }
            let next_gm2_act = if self.enforce_tiebreak { false } else { gm2_act };
            emit(
                BmcaAction::LockToGm1,
                PackedBmcaState::pack(
                    gm1_ok,
                    gm2_ok,
                    l1_up,
                    l2_up,
                    true,
                    next_gm2_act,
                    next_role,
                    faults,
                ),
            );
        }

        // 2. Backup GM2 failover: allowed only when GM1 is unreachable (unless tie-break broken).
        let gm2_can_promote = if self.enforce_tiebreak {
            gm2_reachable && !gm1_reachable && !gm1_act
        } else {
            gm2_reachable && !gm2_act
        };
        if gm2_can_promote {
            let mut next_role = role;
            let ev = BmcaAnnounceEvent {
                gm_available: 1.0,
                promote_master: 0.0,
            };
            if let StepOutcome::Moved(r) = next_role.dispatch_with(&ev, &self.sw) {
                next_role = r;
            }
            emit(
                BmcaAction::FailoverToGm2,
                PackedBmcaState::pack(
                    gm1_ok,
                    gm2_ok,
                    l1_up,
                    l2_up,
                    gm1_act,
                    true,
                    next_role,
                    faults,
                ),
            );
        }

        // 3. Fault: GM1 signal loss (FMEA GrandmasterClock::GmSignalLoss).
        if gm1_ok && faults < self.max_faults {
            let mut next_role = role;
            if !gm2_act && next_role == PtpPortRole::Slave {
                let _ = next_role.dispatch_with(&GmLossEvent { gm_lost: 1.0 }, &self.sw);
            }
            emit(
                BmcaAction::Gm1SignalLoss,
                PackedBmcaState::pack(
                    false,
                    gm2_ok,
                    l1_up,
                    l2_up,
                    false,
                    gm2_act,
                    next_role,
                    faults + 1,
                ),
            );
        }

        // 4. Fault: GM2 signal loss.
        if gm2_ok && faults < self.max_faults {
            let mut next_role = role;
            if !gm1_act && next_role == PtpPortRole::Slave {
                let _ = next_role.dispatch_with(&GmLossEvent { gm_lost: 1.0 }, &self.sw);
            }
            emit(
                BmcaAction::Gm2SignalLoss,
                PackedBmcaState::pack(
                    gm1_ok,
                    false,
                    l1_up,
                    l2_up,
                    gm1_act,
                    false,
                    next_role,
                    faults + 1,
                ),
            );
        }

        // 5. Fault: GM1 link down.
        if l1_up && faults < self.max_faults {
            let mut next_role = role;
            if !gm2_act && next_role == PtpPortRole::Slave {
                let _ = next_role.dispatch_with(&GmLossEvent { gm_lost: 1.0 }, &self.sw);
            }
            emit(
                BmcaAction::Gm1LinkDown,
                PackedBmcaState::pack(
                    gm1_ok,
                    gm2_ok,
                    false,
                    l2_up,
                    false,
                    gm2_act,
                    next_role,
                    faults + 1,
                ),
            );
        }

        // 6. Recovery transitions (prevent deadlocks and exercise full recovery paths).
        if !gm1_ok {
            emit(
                BmcaAction::Gm1Recover,
                PackedBmcaState::pack(
                    true,
                    gm2_ok,
                    l1_up,
                    l2_up,
                    gm1_act,
                    gm2_act,
                    role,
                    faults,
                ),
            );
        }
        if !gm2_ok {
            emit(
                BmcaAction::Gm2Recover,
                PackedBmcaState::pack(
                    gm1_ok,
                    true,
                    l1_up,
                    l2_up,
                    gm1_act,
                    gm2_act,
                    role,
                    faults,
                ),
            );
        }
        if !l1_up {
            emit(
                BmcaAction::Gm1LinkUp,
                PackedBmcaState::pack(
                    gm1_ok,
                    gm2_ok,
                    true,
                    l2_up,
                    gm1_act,
                    gm2_act,
                    role,
                    faults,
                ),
            );
        }

        // 7. Explicit Holdover when no GM is active.
        if !gm1_act && !gm2_act && role == PtpPortRole::Slave {
            let mut next_role = role;
            if let StepOutcome::Moved(r) =
                next_role.dispatch_with(&GmLossEvent { gm_lost: 1.0 }, &self.sw)
            {
                emit(
                    BmcaAction::EnterHoldover,
                    PackedBmcaState::pack(
                        gm1_ok, gm2_ok, l1_up, l2_up, false, false, r, faults,
                    ),
                );
            }
        }

        // 8. Bridge link fault & recovery (exercises Faulty -> Listening transition).
        if role != PtpPortRole::Faulty && faults < self.max_faults {
            let mut next_role = role;
            if let StepOutcome::Moved(r) =
                next_role.dispatch_with(&LinkFaultEvent { link_down: 1.0 }, &self.sw)
            {
                emit(
                    BmcaAction::SwitchLinkFault,
                    PackedBmcaState::pack(
                        gm1_ok,
                        gm2_ok,
                        l1_up,
                        l2_up,
                        gm1_act,
                        gm2_act,
                        r,
                        faults + 1,
                    ),
                );
            }
        }
        if role == PtpPortRole::Faulty && (gm1_reachable || gm2_reachable) {
            let mut next_role = role;
            if let StepOutcome::Moved(r) = next_role.dispatch_with(
                &BmcaAnnounceEvent {
                    gm_available: 1.0,
                    promote_master: 0.0,
                },
                &self.sw,
            ) {
                emit(
                    BmcaAction::SwitchLinkRecover,
                    PackedBmcaState::pack(
                        gm1_ok, gm2_ok, l1_up, l2_up, gm1_act, gm2_act, r, faults,
                    ),
                );
            }
        }
    }

    fn check_invariants(&self, state: &Self::State) -> Option<&'static str> {
        let (_, _, _, _, gm1_act, gm2_act, role, _) = state.unpack();
        let active_masters = (gm1_act as u8 + gm2_act as u8) as f64;
        let req = BmcaFailoverSafetyRequirement {
            actual_active_masters: active_masters,
            ..Default::default()
        };
        if !req.evidence_populated() || !req.evaluate() {
            return Some("PTP-004:BmcaFailoverSafetyRequirement");
        }
        if active_masters == 0.0
            && role == PtpPortRole::Slave
            && role.sysml_state_name() != <BmcaFailoverSafetyRequirement as SafetyGoal>::SAFE_STATE
        {
            return Some("PTP-004:slave_without_active_master");
        }
        None
    }

    fn fmt_state(&self, state: &Self::State) -> String {
        let (gm1_ok, gm2_ok, l1_up, l2_up, gm1_act, gm2_act, role, faults) = state.unpack();
        format!(
            "role={:?} gm1=(ok:{gm1_ok},l:{l1_up},act:{gm1_act}) gm2=(ok:{gm2_ok},l:{l2_up},act:{gm2_act}) faults={faults}",
            role
        )
    }

    fn fmt_action(&self, action: &Self::Action) -> String {
        format!("{action:?}")
    }
}

/// Run the BMCA failover check with default BFS config.
pub fn check_bmca_safety(enforce_tiebreak: bool, continue_past_violations: bool) -> BfsReport {
    let model = if enforce_tiebreak {
        BmcaBfsModel::nominal()
    } else {
        BmcaBfsModel::broken_tiebreak()
    };
    let cfg = BfsConfig {
        continue_past_violations,
        ..BfsConfig::default()
    };
    check_bfs(&model, &cfg)
}

/// Registered discrete BFS/DFID checks exposed to `rsysdsl model-check`.
pub fn bfs_checks() -> Vec<RegisteredBfsCheck> {
    vec![
        RegisteredBfsCheck {
            name: "ptp-bmca-nominal",
            aliases: &["ptp-bmca", "bmca-nominal"],
            model: MODEL_NAME,
            description: "Exhaustive BFS proving PTP-004 (no dual-master split-brain, holdover on GM loss) across all fault/recovery interleavings",
            expect_status: BfsStatus::Ok,
            run: |cfg, dfid| {
                let m = BmcaBfsModel::nominal();
                match dfid {
                    Some(d) => check_dfid(&m, d, cfg.check_deadlocks),
                    None => check_bfs(&m, &cfg),
                }
            },
        },
        RegisteredBfsCheck {
            name: "ptp-bmca-split-brain",
            aliases: &["bmca-broken"],
            model: MODEL_NAME,
            description: "Deliberately broken BMCA without priority tie-break; proves BFS catches PTP-004 dual-master split-brain",
            expect_status: BfsStatus::Violations,
            run: |cfg, dfid| {
                let m = BmcaBfsModel::broken_tiebreak();
                match dfid {
                    Some(d) => check_dfid(&m, d, cfg.check_deadlocks),
                    None => check_bfs(&m, &cfg),
                }
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_sim::bfs::ViolationKind;

    #[test]
    fn bfs_proves_bmca_failover_safe_exhaustively() {
        let rep = check_bmca_safety(true, true);
        assert_eq!(
            rep.status,
            BfsStatus::Ok,
            "nominal BMCA model must satisfy PTP-004 across all reachable states: {rep:#?}"
        );
        assert!(rep.violations.is_empty());
        assert!(rep.distinct_states > 20);
    }

    #[test]
    fn bfs_catches_bmca_dual_master_split_brain() {
        let rep = check_bmca_safety(false, true);
        assert_eq!(rep.status, BfsStatus::Violations);
        let v = rep
            .violations
            .iter()
            .find(|v| {
                v.kind == ViolationKind::Invariant("PTP-004:BmcaFailoverSafetyRequirement".into())
            })
            .expect("broken tie-break must trigger PTP-004 violation");
        assert!(v.trace.as_ref().is_some_and(|t| !t.is_empty()));
    }
}
