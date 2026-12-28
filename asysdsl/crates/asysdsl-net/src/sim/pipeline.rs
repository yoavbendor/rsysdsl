//! MIPI CSI-2 camera ingestion and ECU processing pipeline simulation.

use crate::sim::{MipiChannelSummary, PipelineSummary};
use crate::spec::NetSpec;
use std::collections::BTreeMap;

/// Simulate all MIPI CSI-2 camera channels and downstream ECU processing pipelines.
///
/// Each MIPI channel emits frames at `fps` with transfer duration `transfer_s` into an ECU
/// FIFO of depth `fifo_depth`. Completed camera frames trigger any `PipelineSpec` whose
/// `trigger_inputs` includes that channel name (or stream name); pipelines enforce
/// `max_in_flight` concurrency and report overrun drops when overloaded.
pub fn simulate_mipi_and_pipelines(
    spec: &NetSpec,
) -> (Vec<MipiChannelSummary>, Vec<PipelineSummary>) {
    let dur = spec.duration_s.max(0.0);
    let mut mipi_out = Vec::with_capacity(spec.mipi_channels.len());
    let mut channel_arrivals: BTreeMap<String, Vec<f64>> = BTreeMap::new();

    for ch in &spec.mipi_channels {
        let period = if ch.fps > 0.0 { 1.0 / ch.fps } else { 1.0 };
        let ready = spec
            .nodes
            .iter()
            .find(|n| n.name == ch.camera)
            .map(|n| n.ready_at_s())
            .unwrap_or(0.0);
        let mut sent = 0u64;
        let mut received = 0u64;
        let mut fifo_drops = 0u64;
        let mut transfer_sum = 0.0f64;
        let mut in_fifo_until: Vec<f64> = Vec::new();
        let mut arrivals = Vec::new();

        let mut t = ready;
        while t < dur {
            sent += 1;
            let arrive = t + ch.transfer_s;
            in_fifo_until.retain(|&end_t| end_t > t);
            if in_fifo_until.len() >= ch.fifo_depth.max(1) {
                fifo_drops += 1;
            } else if arrive <= dur {
                received += 1;
                transfer_sum += ch.transfer_s;
                in_fifo_until.push(arrive);
                arrivals.push(arrive);
            }
            t += period;
        }

        channel_arrivals.insert(ch.name.clone(), arrivals);
        mipi_out.push(MipiChannelSummary {
            name: ch.name.clone(),
            camera: ch.camera.clone(),
            ecu: ch.ecu.clone(),
            port: ch.port.clone(),
            frames_sent: sent,
            frames_received: received,
            fifo_drops,
            mean_transfer_s: if received > 0 {
                transfer_sum / received as f64
            } else {
                ch.transfer_s
            },
        });
    }

    let mut pipe_out = Vec::with_capacity(spec.pipelines.len());
    for pipe in &spec.pipelines {
        // Collect trigger timestamps: if multiple trigger_inputs are listed, align on the
        // earliest common arrival count (fusion barrier) or union for single input.
        let mut triggers: Vec<f64> = Vec::new();
        if pipe.trigger_inputs.len() <= 1 {
            if let Some(inp) = pipe.trigger_inputs.first() {
                if let Some(ts) = channel_arrivals.get(inp) {
                    triggers.extend_from_slice(ts);
                }
            }
        } else {
            let lists: Vec<&Vec<f64>> = pipe
                .trigger_inputs
                .iter()
                .filter_map(|i| channel_arrivals.get(i))
                .collect();
            let count = lists.iter().map(|v| v.len()).min().unwrap_or(0);
            for idx in 0..count {
                let barrier_t = lists.iter().map(|v| v[idx]).fold(0.0_f64, f64::max);
                triggers.push(barrier_t);
            }
        }
        triggers.sort_by(|a, b| a.total_cmp(b));

        let mut triggered = 0u64;
        let mut emitted = 0u64;
        let mut overrun_drops = 0u64;
        let mut proc_sum = 0.0f64;
        let mut active_until: Vec<f64> = Vec::new();

        for trig_t in triggers {
            triggered += 1;
            active_until.retain(|&end_t| end_t > trig_t);
            if active_until.len() >= pipe.max_in_flight.max(1) {
                overrun_drops += 1;
                continue;
            }
            let done_t = trig_t + pipe.processing_s;
            active_until.push(done_t);
            if done_t <= dur {
                emitted += 1;
                proc_sum += pipe.processing_s;
            }
        }

        pipe_out.push(PipelineSummary {
            name: pipe.name.clone(),
            ecu: pipe.ecu.clone(),
            triggered,
            emitted,
            overrun_drops,
            mean_processing_s: if emitted > 0 {
                proc_sum / emitted as f64
            } else {
                pipe.processing_s
            },
        });
    }

    (mipi_out, pipe_out)
}
