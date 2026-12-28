//! Multi-domain gPTP servo simulation and cross-domain clock conversion sampling.

use crate::sim::{Clock, CrossDomainSummary, Rng, Servo};
use crate::spec::{GptpDomainSpec, NetSpec};
use std::collections::BTreeMap;

/// Per-domain simulated clock offset accuracy for nodes participating in multi-domain gPTP.
#[derive(Debug, Clone)]
pub struct DomainClockResult {
    pub domain: String,
    pub max_abs_offset_after_settle_s: f64,
}

/// Simulate all secondary gPTP domains and cross-domain clock conversion tables.
///
/// For any node that tracks two or more domains (`time_domain` + `other_domains`), we run an
/// independent deterministic PI servo per domain on that node's oscillator and sample the
/// cross-domain conversion error `(clock_to(t) - clock_from(t))` against true time.
pub fn simulate_multi_domain(
    spec: &NetSpec,
    settle_s: f64,
) -> (Vec<DomainClockResult>, Vec<CrossDomainSummary>) {
    let domains = spec.active_domains();
    if domains.len() <= 1 && spec.nodes.iter().all(|n| n.other_domains.is_empty()) {
        return (Vec::new(), Vec::new());
    }

    let domain_map: BTreeMap<&str, &GptpDomainSpec> =
        domains.iter().map(|d| (d.name.as_str(), *d)).collect();
    let dur_ns = (spec.duration_s * 1e9) as u64;
    let settle_ns = (settle_s * 1e9) as u64;
    let mut domain_results = Vec::new();
    let mut cross_results = Vec::new();

    // Simulate per-node, per-domain clock trajectories
    for node in &spec.nodes {
        let mut node_domains: Vec<&str> = Vec::new();
        if let Some(d) = &node.time_domain {
            node_domains.push(d.as_str());
        } else if let Some(first) = domains.first() {
            node_domains.push(first.name.as_str());
        }
        for od in &node.other_domains {
            if !node_domains.contains(&od.as_str()) {
                node_domains.push(od.as_str());
            }
        }
        if node_domains.is_empty() {
            continue;
        }

        let mut per_dom_series: BTreeMap<&str, Vec<(u64, f64)>> = BTreeMap::new();
        for &dname in &node_domains {
            let dspec = domain_map.get(dname).copied().unwrap_or(&spec.gptp);
            let is_gm = dspec.grandmaster.as_deref() == Some(node.name.as_str());
            let (series, max_after, _, _) = run_domain_servo(
                spec.seed,
                &node.name,
                dname,
                &node.clock,
                dspec,
                is_gm,
                dur_ns,
                settle_ns,
            );
            domain_results.push(DomainClockResult {
                domain: dname.into(),
                max_abs_offset_after_settle_s: max_after,
            });
            per_dom_series.insert(dname, series);
        }

        // Cross-domain conversion error for every pair `(primary, other)` on this node
        if node_domains.len() >= 2 {
            let from_dom = node_domains[0];
            for &to_dom in &node_domains[1..] {
                let Some(s_from) = per_dom_series.get(from_dom) else {
                    continue;
                };
                let Some(s_to) = per_dom_series.get(to_dom) else {
                    continue;
                };
                let n = s_from.len().min(s_to.len());
                let mut max_err = 0.0f64;
                let mut last_err = 0.0f64;
                let mut samples = 0u64;
                for i in 0..n {
                    let (t_ns, off_from) = s_from[i];
                    let (_, off_to) = s_to[i];
                    let err = off_to - off_from;
                    last_err = err;
                    samples += 1;
                    if t_ns >= settle_ns {
                        max_err = max_err.max(err.abs());
                    }
                }
                cross_results.push(CrossDomainSummary {
                    node: node.name.clone(),
                    from: from_dom.into(),
                    to: to_dom.into(),
                    samples,
                    max_abs_error_after_settle_s: max_err,
                    last_error_s: last_err,
                });
            }
        }
    }

    (domain_results, cross_results)
}

#[allow(clippy::too_many_arguments)]
fn run_domain_servo(
    seed: u64,
    node_name: &str,
    domain_name: &str,
    clock_spec: &crate::spec::ClockSpec,
    dspec: &GptpDomainSpec,
    is_gm: bool,
    dur_ns: u64,
    settle_ns: u64,
) -> (Vec<(u64, f64)>, f64, f64, u64) {
    let mut rng = Rng::for_path(seed, &format!("{node_name}.{domain_name}"));
    let mut clk = Clock::from_spec(clock_spec, &mut rng);
    if is_gm {
        clk.base_l = 0.0;
        clk.drift_ppm = 0.0;
    }
    let mut servo = Servo::new(dspec.servo.clone());
    let interval_ns = (dspec.sync_interval_s() * 1e9).round().max(1_000_000.0) as u64;
    let mut series = Vec::new();
    let mut max_after = 0.0f64;
    let mut last_off = 0.0f64;
    let mut samples = 0u64;

    let mut t = 0u64;
    while t <= dur_ns {
        if !is_gm && t > 0 {
            let meas_ns = clk.stamp(t, &mut rng) - t as f64;
            let off_s = meas_ns * 1e-9;
            let rr = 1.0 / clk.rate();
            servo.on_sync(t, off_s, rr);
            clk.step(t, -servo.offset_removed * meas_ns);
            clk.set_adj(t, servo.integral_ppm);
        }
        let true_off_s = (clk.read(t) - t as f64) * 1e-9;
        last_off = true_off_s;
        samples += 1;
        if t >= settle_ns {
            max_after = max_after.max(true_off_s.abs());
        }
        series.push((t, true_off_s));
        t = t.saturating_add(interval_ns);
        if interval_ns == 0 {
            break;
        }
    }
    (series, max_after, last_off, samples)
}
