//! Switch management CPU controller simulation (FIFO task queue, overload drops, reboots).

use crate::sim::{ManagementSummary, ManagementTaskSummary};
use crate::spec::{ManagementCpuSpec, NetSpec};
use std::collections::BTreeMap;

struct TaskStats {
    done: u64,
    dropped: u64,
    cpu_s: f64,
    wait_sum_s: f64,
    wait_max_s: f64,
}

impl Default for TaskStats {
    fn default() -> Self {
        Self {
            done: 0,
            dropped: 0,
            cpu_s: 0.0,
            wait_sum_s: 0.0,
            wait_max_s: 0.0,
        }
    }
}

/// Simulate management CPU load, queuing, drops, and optional reboot outage for all bridges
/// that declare a `ManagementCpuSpec` (or `management_bg_load`).
pub fn simulate_management_cpus(spec: &NetSpec) -> Vec<ManagementSummary> {
    let mut out = Vec::new();
    let sync_hz = 1.0 / spec.gptp.sync_interval_s().max(1e-6);
    let pdelay_hz = 1.0 / spec.gptp.pdelay_interval_s().max(1e-6);
    let dur = spec.duration_s.max(1e-6);

    for node in &spec.nodes {
        let Some(br) = &node.bridge else { continue };
        let mcu = match (&br.management, br.management_bg_load) {
            (Some(m), _) => m.clone(),
            (None, Some(bg)) => ManagementCpuSpec {
                background_load: bg,
                ..ManagementCpuSpec::default()
            },
            (None, None) => continue,
        };
        out.push(run_one_mcu(
            &spec.system,
            &node.name,
            node.ports.len().max(1),
            &mcu,
            dur,
            sync_hz,
            pdelay_hz,
        ));
    }
    out
}

fn run_one_mcu(
    system: &str,
    node_name: &str,
    n_ports: usize,
    mcu: &ManagementCpuSpec,
    dur: f64,
    sync_hz: f64,
    pdelay_hz: f64,
) -> ManagementSummary {
    // Build deterministic task arrivals sorted by timestamp (ns).
    let mut arrivals: Vec<(u64, &'static str, f64)> = Vec::new();
    let dur_ns = (dur * 1e9) as u64;
    let sync_period_ns = ((1e9 / sync_hz) as u64).max(1_000_000);
    let pdelay_period_ns = ((1e9 / pdelay_hz) as u64).max(1_000_000);

    let mut t = sync_period_ns;
    while t < dur_ns {
        arrivals.push((t, "ptpReceive", mcu.ptp_rx_s));
        for p in 0..n_ports.saturating_sub(1) {
            arrivals.push((t + (p as u64 + 1) * 1_000, "ptpTransmit", mcu.ptp_tx_s));
        }
        arrivals.push((t + 5_000, "timestampRead", mcu.timestamp_read_s));
        t += sync_period_ns;
    }

    let mut tp = pdelay_period_ns;
    while tp < dur_ns {
        for p in 0..n_ports {
            arrivals.push((tp + (p as u64) * 2_000, "ptpReceive", mcu.ptp_rx_s));
            arrivals.push((tp + (p as u64) * 2_000 + 500, "ptpTransmit", mcu.ptp_tx_s));
        }
        tp += pdelay_period_ns;
    }

    if mcu.background_load > 0.0 {
        let bg_period_ns = 10_000_000u64; // 100 Hz background ticks
        let bg_cpu_s = mcu.background_load * 0.010;
        let mut tb = bg_period_ns;
        while tb < dur_ns {
            arrivals.push((tb, "background", bg_cpu_s));
            tb += bg_period_ns;
        }
    }

    // Periodic table/flash housekeeping if duration >= 1s
    if dur >= 1.0 {
        let mut th = 500_000_000u64;
        while th < dur_ns {
            arrivals.push((th, "tableWrite", mcu.table_write_s));
            arrivals.push((th + 100_000, "flashWrite", mcu.flash_write_s));
            th += 500_000_000;
        }
    }

    arrivals.sort_by_key(|a| a.0);

    let reboot_win = mcu
        .reboot_at_s
        .map(|s| ((s * 1e9) as u64, ((s + mcu.reboot_duration_s) * 1e9) as u64));
    let mut cpu_free_ns: u64 = 0;
    let mut q_end_times: Vec<u64> = Vec::new();
    let mut max_queue_seen = 0usize;
    let mut total_dropped = 0u64;
    let mut total_cpu_s = 0.0f64;
    let mut sync_res_max = 0.0f64;
    let mut pdelay_turn_max = 0.0f64;
    let mut by_kind: BTreeMap<&'static str, TaskStats> = BTreeMap::new();

    for (at_ns, kind, svc_s) in arrivals {
        let stats = by_kind.entry(kind).or_default();
        if let Some((rs, re)) = reboot_win {
            if at_ns >= rs && at_ns < re {
                stats.dropped += 1;
                total_dropped += 1;
                continue;
            }
        }
        q_end_times.retain(|&end_t| end_t > at_ns);
        if q_end_times.len() >= mcu.max_queue {
            stats.dropped += 1;
            total_dropped += 1;
            continue;
        }
        let start_ns = cpu_free_ns.max(at_ns);
        let wait_s = (start_ns - at_ns) as f64 * 1e-9;
        let svc_ns = (svc_s * 1e9).round().max(1.0) as u64;
        let end_ns = start_ns + svc_ns;
        cpu_free_ns = end_ns;
        q_end_times.push(end_ns);
        max_queue_seen = max_queue_seen.max(q_end_times.len());

        stats.done += 1;
        stats.cpu_s += svc_s;
        stats.wait_sum_s += wait_s;
        stats.wait_max_s = stats.wait_max_s.max(wait_s);
        total_cpu_s += svc_s;

        if kind == "ptpReceive" {
            sync_res_max = sync_res_max.max(wait_s + svc_s);
        } else if kind == "ptpTransmit" {
            pdelay_turn_max = pdelay_turn_max.max(wait_s + svc_s);
        }
    }

    let (reboots, down_s) = match reboot_win {
        Some((rs, re)) if rs < dur_ns => (1, ((re.min(dur_ns) - rs) as f64) * 1e-9),
        _ => (0, 0.0),
    };
    let active_dur = (dur - down_s).max(1e-6);
    let expected_load = mcu.background_load
        + sync_hz
            * (mcu.ptp_rx_s
                + (n_ports.saturating_sub(1) as f64) * mcu.ptp_tx_s
                + mcu.timestamp_read_s)
        + pdelay_hz * (n_ports as f64) * (mcu.ptp_rx_s + mcu.ptp_tx_s);

    let tasks = by_kind
        .into_iter()
        .map(|(k, s)| ManagementTaskSummary {
            kind: k.into(),
            done: s.done,
            dropped: s.dropped,
            cpu_s: s.cpu_s,
            wait_mean_s: if s.done > 0 {
                s.wait_sum_s / s.done as f64
            } else {
                0.0
            },
            wait_max_s: s.wait_max_s,
        })
        .collect();

    ManagementSummary {
        path: format!("{system}.{node_name}.management"),
        node: node_name.into(),
        utilization: (total_cpu_s / active_dur).min(1.0),
        expected_load,
        max_queue: max_queue_seen,
        dropped: total_dropped,
        sync_residence_max_s: sync_res_max,
        pdelay_turnaround_max_s: pdelay_turn_max,
        reboots,
        down_s,
        tasks,
    }
}
