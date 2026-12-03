//! Prototype explicit-state BFS safety model checker for the `microwave` SysML v2 model.
//!
//! Uses `sysml_sim::bfs` (`warpspec`-inspired multi-core BFS) to exhaustively verify
//! `MicrowaveState::dispatch_with(...)` + `DoorInterlockCutoffRequirement::evaluate()`
//! across every reachable interleaving of operator actions, thermal events, and FMEA
//! interlock faults (`PrimaryDoorInterlock::ContactsWeldedClosed`,
//! `MonitorDoorInterlock::ContactsWeldedClosed`).

use microwave::microwave_model::*;
use sysml_dsl::prelude::{EvaluableRequirement, SafetyGoal, StepOutcome};
use sysml_ir::Quantity;
use sysml_sim::bfs::{
    check_bfs, check_dfid, mix64, BfsConfig, BfsModel, BfsReport, BfsStatus, BitPacker,
    BitUnpacker, RegisteredBfsCheck,
};

use crate::{model_fmea, MODEL_NAME, WELDED_CLOSED};

/// Bit-packed discrete state of the microwave oven + FMEA fault flags + FTTI exposure timer.
///
/// Layout in one `u64` word via [`BitPacker`] (zero heap allocation, `Copy`):
/// - 2 bits: `MicrowaveState` (0=Standby, 1=Cooking, 2=DoorOpenCutoff, 3=OvertempFault)
/// - 1 bit:  `door_open` (physical door position)
/// - 1 bit:  `hv_relay_energized` (magnetron RF active)
/// - 1 bit:  `overtemp` (cavity temperature > `max_safe_cavity_temp_k`)
/// - 1 bit:  `primary_welded` (`PrimaryDoorInterlock::ContactsWeldedClosed`)
/// - 1 bit:  `monitor_welded` (`MonitorDoorInterlock::ContactsWeldedClosed`)
/// - 6 bits: `exposure_ms` (0..=63 ms spent with `door_open && hv_relay_energized`)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PackedMicrowaveState(pub u64);

impl PackedMicrowaveState {
    pub fn pack(
        mode: MicrowaveState,
        door_open: bool,
        hv_relay_energized: bool,
        overtemp: bool,
        primary_welded: bool,
        monitor_welded: bool,
        exposure_ms: u8,
    ) -> Self {
        let m: u64 = match mode {
            MicrowaveState::Standby => 0,
            MicrowaveState::Cooking => 1,
            MicrowaveState::DoorOpenCutoff => 2,
            MicrowaveState::OvertempFault => 3,
        };
        let mut p = BitPacker::new();
        p.push_bits(m, 2)
            .push_bool(door_open)
            .push_bool(hv_relay_energized)
            .push_bool(overtemp)
            .push_bool(primary_welded)
            .push_bool(monitor_welded)
            .push_bits(exposure_ms.min(63) as u64, 6);
        Self(p.finish())
    }

    pub fn unpack(self) -> (MicrowaveState, bool, bool, bool, bool, bool, u8) {
        let mut u = BitUnpacker::new(self.0);
        let mode = match u.next_bits(2) {
            0 => MicrowaveState::Standby,
            1 => MicrowaveState::Cooking,
            2 => MicrowaveState::DoorOpenCutoff,
            _ => MicrowaveState::OvertempFault,
        };
        let door_open = u.next_bool();
        let hv = u.next_bool();
        let overtemp = u.next_bool();
        let primary_welded = u.next_bool();
        let monitor_welded = u.next_bool();
        let exp = u.next_bits(6) as u8;
        (mode, door_open, hv, overtemp, primary_welded, monitor_welded, exp)
    }

    pub fn mode(self) -> MicrowaveState {
        self.unpack().0
    }

    pub fn door_open(self) -> bool {
        self.unpack().1
    }

    pub fn hv_relay_energized(self) -> bool {
        self.unpack().2
    }

    pub fn overtemp(self) -> bool {
        self.unpack().3
    }

    pub fn primary_welded(self) -> bool {
        self.unpack().4
    }

    pub fn monitor_welded(self) -> bool {
        self.unpack().5
    }

    pub fn exposure_ms(self) -> u8 {
        self.unpack().6
    }

    pub fn fault_count(self) -> u8 {
        self.primary_welded() as u8 + self.monitor_welded() as u8
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MicrowaveAction {
    PressStart,
    CookCycleComplete,
    OpenDoor,
    CloseDoor,
    InterlockCutoffTick,
    OvertempDetected,
    CavityCooledDown,
    InjectPrimaryInterlockWelded,
    InjectMonitorInterlockWelded,
}

/// Exhaustive BFS wrapper around the real `microwave` SysML v2 model.
pub struct MicrowaveBfsModel {
    pub mcu: MicrowaveMcu,
    pub primary_cutoff_ms: u8,
    pub monitor_cutoff_ms: u8,
    pub relay_cutoff_ms: u8,
    pub max_faults: u8,
    pub ftti_ms: u8,
}

impl MicrowaveBfsModel {
    pub fn from_model(max_faults: u8) -> Self {
        // Verify both FMEA failure modes exist in the SysML v2 model metadata.
        let _ = model_fmea::<PrimaryDoorInterlock>(WELDED_CLOSED);
        let _ = model_fmea::<MonitorDoorInterlock>(WELDED_CLOSED);

        let oven = MicrowaveOven::default();
        let primary_cutoff_ms =
            (oven.control_safety.primary_interlock.cutoff_latency.value * 1_000.0).round() as u8;
        let monitor_cutoff_ms =
            (oven.control_safety.monitor_interlock.cutoff_latency.value * 1_000.0).round() as u8;
        let relay_cutoff_ms =
            (oven.power_hv.hv_relay.switching_cutoff_latency.value * 1_000.0).round() as u8;
        let ftti_ms = <DoorInterlockCutoffRequirement as SafetyGoal>::FTTI_MS
            .expect("MW-004 must declare FTTI_MS") as u8;

        Self {
            mcu: oven.control_safety.mcu,
            primary_cutoff_ms,
            monitor_cutoff_ms,
            relay_cutoff_ms,
            max_faults,
            ftti_ms,
        }
    }

    /// Effective 1-out-of-2 interlock + HV relay cutoff latency (ms), or `None` if both
    /// interlocks are welded closed.
    fn effective_cutoff_ms(&self, st: PackedMicrowaveState) -> Option<u8> {
        let mut best: Option<u8> = None;
        if !st.primary_welded() {
            best = Some(self.primary_cutoff_ms + self.relay_cutoff_ms);
        }
        if !st.monitor_welded() {
            let m = self.monitor_cutoff_ms + self.relay_cutoff_ms;
            best = Some(best.map_or(m, |b| b.min(m)));
        }
        best
    }

    /// Whether at least one healthy interlock currently senses the door as open.
    fn interlock_senses_open(&self, st: PackedMicrowaveState) -> bool {
        st.door_open() && (!st.primary_welded() || !st.monitor_welded())
    }
}

impl BfsModel for MicrowaveBfsModel {
    type State = PackedMicrowaveState;
    type Action = MicrowaveAction;

    fn init(&self, out: &mut Vec<Self::State>) {
        out.push(PackedMicrowaveState::pack(
            MicrowaveState::initial_state(),
            false,
            false,
            false,
            false,
            false,
            0,
        ));
    }

    fn fingerprint(&self, state: &Self::State) -> u64 {
        mix64(state.0)
    }

    fn successors(&self, state: &Self::State, emit: &mut impl FnMut(Self::Action, Self::State)) {
        let st = *state;
        let mode = st.mode();
        let door_open = st.door_open();
        let hv = st.hv_relay_energized();
        let overtemp = st.overtemp();
        let p_weld = st.primary_welded();
        let m_weld = st.monitor_welded();
        let exp = st.exposure_ms();

        // 1. If the door is physically open while HV is energized, advance the 1 ms exposure clock
        //    and fire the real MicrowaveState::dispatch_with(DoorInterlockEvent) once the healthy
        //    interlock + HV relay cutoff chain completes.
        if door_open && hv {
            let next_exp = exp.saturating_add(1).min(self.ftti_ms + 5);
            if let Some(cutoff_ms) = self.effective_cutoff_ms(st) {
                if next_exp >= cutoff_ms {
                    let mut next_mode = mode;
                    let ev = DoorInterlockEvent {
                        door_open: 1.0,
                        door_closed: 0.0,
                    };
                    let _ = next_mode.dispatch_with(&ev, &self.mcu);
                    emit(
                        MicrowaveAction::InterlockCutoffTick,
                        PackedMicrowaveState::pack(
                            next_mode,
                            door_open,
                            false, // HV relay opened
                            overtemp,
                            p_weld,
                            m_weld,
                            0,
                        ),
                    );
                } else {
                    emit(
                        MicrowaveAction::InterlockCutoffTick,
                        PackedMicrowaveState::pack(
                            mode, door_open, hv, overtemp, p_weld, m_weld, next_exp,
                        ),
                    );
                }
            } else {
                // Both interlocks welded closed: HV stays energized as time ticks past FTTI!
                emit(
                    MicrowaveAction::InterlockCutoffTick,
                    PackedMicrowaveState::pack(
                        mode, door_open, hv, overtemp, p_weld, m_weld, next_exp,
                    ),
                );
            }
        }

        // 2. Operator presses Start (MCU only sees door_closed if interlock does not sense open).
        if mode == MicrowaveState::Standby {
            let mut next_mode = mode;
            let sensed_closed = if self.interlock_senses_open(st) {
                0.0
            } else {
                1.0
            };
            let cmd = CookStartCommand {
                door_closed: sensed_closed,
                requested_rf_power_w: 900.0,
            };
            if let StepOutcome::Moved(m) = next_mode.dispatch_with(&cmd, &self.mcu) {
                emit(
                    MicrowaveAction::PressStart,
                    PackedMicrowaveState::pack(m, door_open, true, overtemp, p_weld, m_weld, 0),
                );
            }
        }

        // 3. Cook cycle completes normally.
        if mode == MicrowaveState::Cooking {
            let mut next_mode = mode;
            let ev = CookStopEvent { cycle_done: 1.0 };
            if let StepOutcome::Moved(m) = next_mode.dispatch_with(&ev, &self.mcu) {
                emit(
                    MicrowaveAction::CookCycleComplete,
                    PackedMicrowaveState::pack(m, door_open, false, overtemp, p_weld, m_weld, 0),
                );
            }
        }

        // 4. Operator opens the physical door.
        if !door_open {
            let mut next_mode = mode;
            let mut next_hv = hv;
            // If not cooking (HV already off) and an interlock is healthy, Standby transitions
            // immediately to DoorOpenCutoff. If cooking (HV on), cutoff takes `effective_cutoff_ms`.
            if !hv && (!p_weld || !m_weld) {
                let ev = DoorInterlockEvent {
                    door_open: 1.0,
                    door_closed: 0.0,
                };
                let _ = next_mode.dispatch_with(&ev, &self.mcu);
                next_hv = false;
            }
            emit(
                MicrowaveAction::OpenDoor,
                PackedMicrowaveState::pack(next_mode, true, next_hv, overtemp, p_weld, m_weld, 0),
            );
        }

        // 5. Operator closes the physical door.
        if door_open {
            let mut next_mode = mode;
            let ev = DoorInterlockEvent {
                door_open: 0.0,
                door_closed: 1.0,
            };
            let _ = next_mode.dispatch_with(&ev, &self.mcu);
            emit(
                MicrowaveAction::CloseDoor,
                PackedMicrowaveState::pack(next_mode, false, hv, overtemp, p_weld, m_weld, 0),
            );
        }

        // 6. Cavity overtemperature detected during cooking.
        if !overtemp && mode == MicrowaveState::Cooking {
            let mut next_mode = mode;
            let ev = ThermalMonitorEvent {
                measured_temp_k: self.mcu.max_safe_cavity_temp_k.value + 10.0,
            };
            if let StepOutcome::Moved(m) = next_mode.dispatch_with(&ev, &self.mcu) {
                emit(
                    MicrowaveAction::OvertempDetected,
                    PackedMicrowaveState::pack(m, door_open, false, true, p_weld, m_weld, 0),
                );
            }
        }

        // 7. Cavity cools back down below threshold.
        if overtemp {
            let mut next_mode = mode;
            let ev = ThermalMonitorEvent {
                measured_temp_k: self.mcu.max_safe_cavity_temp_k.value - 20.0,
            };
            let _ = next_mode.dispatch_with(&ev, &self.mcu);
            emit(
                MicrowaveAction::CavityCooledDown,
                PackedMicrowaveState::pack(next_mode, door_open, hv, false, p_weld, m_weld, 0),
            );
        }

        // 8. Non-deterministic FMEA fault injections (bounded by `max_faults`).
        if st.fault_count() < self.max_faults {
            if !p_weld {
                emit(
                    MicrowaveAction::InjectPrimaryInterlockWelded,
                    PackedMicrowaveState::pack(mode, door_open, hv, overtemp, true, m_weld, exp),
                );
            }
            if !m_weld {
                emit(
                    MicrowaveAction::InjectMonitorInterlockWelded,
                    PackedMicrowaveState::pack(mode, door_open, hv, overtemp, p_weld, true, exp),
                );
            }
        }
    }

    fn check_invariants(&self, state: &Self::State) -> Option<&'static str> {
        let st = *state;
        // Evaluate the real compiled SysML v2 requirement `MW-004` (`DoorInterlockCutoffRequirement`).
        if st.door_open() && st.hv_relay_energized() {
            let req = DoorInterlockCutoffRequirement {
                actual_cutoff_latency_s: Quantity::new(st.exposure_ms() as f64 / 1_000.0, "s"),
                ..DoorInterlockCutoffRequirement::default()
            };
            if !req.evaluate() {
                return Some("MW-004:DoorInterlockCutoffRequirement");
            }
        }
        // Invariant 2: HV relay must never be energized in Standby, DoorOpenCutoff, or OvertempFault.
        if st.hv_relay_energized() && st.mode() != MicrowaveState::Cooking {
            return Some("INV-HV-OFF-OUTSIDE-COOKING");
        }
        None
    }

    fn fmt_state(&self, state: &Self::State) -> String {
        let st = *state;
        format!(
            "mode={:?} door_open={} hv={} overtemp={} faults=[P={},M={}] exp_ms={}",
            st.mode(),
            st.door_open(),
            st.hv_relay_energized(),
            st.overtemp(),
            st.primary_welded(),
            st.monitor_welded(),
            st.exposure_ms()
        )
    }

    fn fmt_action(&self, action: &Self::Action) -> String {
        format!("{action:?}")
    }
}

/// Convenience helper for running the prototype BFS check on the microwave model.
pub fn check_microwave_safety(max_faults: u8, continue_past_violations: bool) -> BfsReport {
    let model = MicrowaveBfsModel::from_model(max_faults);
    let cfg = BfsConfig {
        slots: 1 << 16,
        continue_past_violations,
        ..BfsConfig::default()
    };
    check_bfs(&model, &cfg)
}

/// Registered discrete BFS/DFID checks exposed to `rsysdsl model-check`.
pub fn bfs_checks() -> Vec<RegisteredBfsCheck> {
    vec![
        RegisteredBfsCheck {
            name: "microwave-single-fault",
            aliases: &["mw-1f", "mw-single"],
            model: MODEL_NAME,
            description: "Exhaustive BFS proving MW-004 holds across all event/interlock interleavings with <= 1 welded interlock",
            expect_status: BfsStatus::Ok,
            run: |cfg, dfid| {
                let m = MicrowaveBfsModel::from_model(1);
                match dfid {
                    Some(d) => check_dfid(&m, d, cfg.check_deadlocks),
                    None => check_bfs(&m, &cfg),
                }
            },
        },
        RegisteredBfsCheck {
            name: "microwave-dual-fault",
            aliases: &["mw-2f", "mw-dual"],
            model: MODEL_NAME,
            description: "Exhaustive BFS finding shortest MW-004 RF-exposure counterexample when both door interlocks weld closed",
            expect_status: BfsStatus::Violations,
            run: |cfg, dfid| {
                let m = MicrowaveBfsModel::from_model(2);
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
    use sysml_sim::bfs::{BfsStatus, ViolationKind};

    #[test]
    fn bfs_proves_microwave_single_fault_safe_exhaustively() {
        let rep = check_microwave_safety(1, true);
        assert_eq!(
            rep.status,
            BfsStatus::Ok,
            "single-fault microwave model must satisfy MW-004 across all reachable states: {rep:#?}"
        );
        assert!(rep.violations.is_empty());
        assert!(rep.distinct_states > 50);
        println!(
            "BFS_SINGLE_FAULT_OK: distinct={}, generated={}, depth={}, elapsed_ms={:.3}",
            rep.distinct_states, rep.generated_states, rep.depth, rep.elapsed_ms
        );
    }

    #[test]
    fn bfs_discovers_shortest_dual_fault_counterexample_for_mw004() {
        let rep = check_microwave_safety(2, true);
        assert_eq!(rep.status, BfsStatus::Violations);
        let mw004 = rep
            .violations
            .iter()
            .find(|v| {
                v.kind == ViolationKind::Invariant("MW-004:DoorInterlockCutoffRequirement".into())
            })
            .expect("dual-fault model must uncover MW-004 violation");
        let trace = mw004.trace.as_ref().expect("shortest counterexample trace");
        assert!(!trace.is_empty());
        println!(
            "BFS_DUAL_FAULT_VIOLATION: distinct={}, generated={}, failing_states={}, first_depth={}, trace_len={}",
            rep.distinct_states,
            rep.generated_states,
            mw004.failing_states,
            mw004.first_depth,
            trace.len()
        );
        for step in trace.iter().take(8) {
            println!(
                "  [d={}] {:?} -> {}",
                step.depth, step.action, step.state
            );
        }
    }
}
