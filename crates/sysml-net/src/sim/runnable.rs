//! Values that a run cannot end with: it would never get past them, or count beyond the largest
//! time it can hold. They are refused with the name of the value.

use super::*;
use crate::net::{Dist, PtpClock};

/// Times of a run are whole nanoseconds in 64 bits: 584 years. This leaves room to add a few.
const LONGEST: Seconds = Seconds(5e9);
/// The shortest interval between messages that 802.1AS can express: 2^-24 s.
const SHORTEST_LOG_INTERVAL: i32 = -24;

pub(super) fn validate(spec: &NetSpec) -> Result<(), String> {
    let sys = &spec.system;
    for n in &spec.nodes {
        let path = format!("{sys}.{}", n.name);
        for c in n.clocks() {
            clock(c, &path)?;
        }
        for (what, d) in [
            ("txProcessing", &n.host.tx_processing),
            ("rxProcessing", &n.host.rx_processing),
        ] {
            processing(d, &format!("{path}.stack.{what}"))?;
        }
        for p in &n.ports {
            let path = format!("{path}.{}", p.port.name);
            time(p.port.phy_tx_latency_s, &path, "phyTxLatency")?;
            time(p.port.phy_rx_latency_s, &path, "phyRxLatency")?;
        }
    }
    for l in &spec.links {
        let path = format!("{sys}.{}", l.name);
        if l.speed_bps.0 <= 0.0 {
            return Err(format!("{path}: its speed must be above 0"));
        }
        time(l.propagation_delay_s, &path, "propagationDelay")?;
        time(l.delay_asymmetry_s, &path, "delayAsymmetry")?;
    }
    for d in spec.domains() {
        let p = &d.profile;
        for (what, log) in [
            ("logSyncInterval", p.log_sync_interval),
            ("logPdelayReqInterval", p.log_pdelay_req_interval),
        ] {
            if log < SHORTEST_LOG_INTERVAL {
                let at_least = SHORTEST_LOG_INTERVAL;
                return Err(format!(
                    "{sys}.{}: {what} {log} is below {at_least}, the smallest 802.1AS allows",
                    d.name
                ));
            }
        }
    }
    Ok(())
}

/// A clock's time is a 64-bit floating-point number of nanoseconds: far from 0 its steps are
/// longer than 1 ns, and every offset that is measured with it is off by as much.
pub(super) fn warn_coarse_clocks(spec: &NetSpec, warnings: &mut Vec<String>) {
    for n in &spec.nodes {
        let starts = n.clocks().filter_map(|c| c.start_offset_s);
        let steps = starts.map(|s| 2f64.powi(ilog2(s.0.abs() * 1e9) - 52));
        if let Some(step) = steps.reduce(f64::max).filter(|s| *s > 1.0) {
            warnings.push(format!(
                "{}.{}.clock: so far from 0 its time is exact to {step} ns only, and so are the \
                 offsets measured with it. fix: start nearer to 0 (startOffset)",
                spec.system, n.name
            ));
        }
    }
}

/// The exponent of the largest power of two that is not above `x`; 0 below 1.
fn ilog2(x: f64) -> i32 {
    (x.max(1.0) as u64).ilog2() as i32
}

/// A time that is no number, or that a run cannot count to.
fn time(t: Seconds, path: &str, what: &str) -> Result<(), String> {
    if t.0.abs() <= LONGEST.0 || t.0.is_nan() {
        return Ok(());
    }
    let years = (LONGEST.0 / 31_557_600.0).round();
    Err(format!(
        "{path}: {what} is beyond what a run can count to ({years} years)"
    ))
}

fn processing(d: &Dist, path: &str) -> Result<(), String> {
    time(d.mean, path, "mean")?;
    time(d.spread, path, "spread")
}

fn clock(c: &PtpClock, path: &str) -> Result<(), String> {
    let path = format!("{path}.clock");
    for (what, t) in [
        ("startOffset", c.start_offset_s.unwrap_or(Seconds(0.0))),
        ("initialOffset", c.initial_offset_s),
    ] {
        finite(t.0, &path, what)?;
        time(t, &path, what)?;
    }
    // At -1e6 ppm a clock stands still, and what it is waited for never comes.
    let (what, slowest) = match c.drift_ppm {
        Some(drift) => ("driftPpm", drift),
        None => ("nominalDriftPpm", -c.nominal_drift_ppm.abs()),
    };
    finite(slowest, &path, what)?;
    if !goes(slowest) {
        return Err(format!("{path}: with this {what} it stands still"));
    }
    Ok(())
}

/// Whether a clock with this drift (ppm) moves at all.
pub(super) fn goes(drift_ppm: f64) -> bool {
    drift_ppm.is_finite() && drift_ppm > -1e6
}

fn finite(value: f64, path: &str, what: &str) -> Result<(), String> {
    match value.is_finite() {
        true => Ok(()),
        false => Err(format!("{path}: {what} is not a number")),
    }
}

/// A stream whose frames never end, or never come.
pub(super) fn traffic(t: &TrafficSpec, path: &str) -> Result<(), String> {
    finite(t.phase_s.0, path, "phase")?;
    time(t.phase_s, path, "phase")?;
    time(t.period_s, path, "period")?;
    if s_to_ns(t.period_s) == 0 && t.period_s > Seconds(0.0) {
        return Err(format!("{path}: its period is below 1 ns"));
    }
    let smallest = setup::smallest_mtu(t.ip_version);
    if t.mtu_b.0 as u32 >= smallest {
        return Ok(());
    }
    Err(format!(
        "{path}: mtu {} leaves no room for data: it needs at least {smallest} bytes",
        t.mtu_b.0
    ))
}
