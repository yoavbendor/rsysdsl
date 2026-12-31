//! The live viewer reads each bucket from the model's instances while the run goes on
//! (`view::LiveView`). Its buckets must tell the same story as the viewer built afterwards from
//! the run's recorded states (`view::from_run`): the same servo states and drops, the same link
//! load, queue peaks no higher than the recorded ones, and clock offsets of the same size.

use sysml_net::net::reference::baseline8;
use sysml_net::net::*;
use sysml_net::sim::LiveSim;
use sysml_net::spec::TraceLevel;
use sysml_net::view::{self, BucketRow, LiveView};

const BUCKETS: usize = 120;

fn network() -> Network {
    let mut net = baseline8();
    net.sim.duration_s = Seconds(1.5);
    net.sim.warmup_s = ms(500.0);
    net.sim.trace_level = TraceLevel::Events;
    net
}

fn live_rows() -> (view::Bundle, Vec<BucketRow>, sysml_net::sim::RunSummary) {
    let mut live = LiveSim::new(network()).unwrap();
    let mut lv = LiveView::new(&live, BUCKETS);
    let skeleton = lv.bundle().clone();
    let mut rows = Vec::new();
    while !lv.done() {
        let got = lv.advance(&mut live, 7).unwrap();
        assert!(!got.is_empty() && got.len() <= 7);
        rows.extend(got);
    }
    let summary = live.finish().unwrap();
    (skeleton, rows, summary)
}

#[test]
fn live_buckets_match_the_recorded_run() {
    let spec = network().to_spec().unwrap();
    let (summary, obs) = sysml_net::sim::simulate(spec.clone()).unwrap();
    let rec = view::from_run(&spec, &summary, &obs, BUCKETS).unwrap();
    let (skel, rows, live_summary) = live_rows();

    // Same network, same verdicts.
    assert_eq!(live_summary.requirements.len(), summary.requirements.len());
    for (a, b) in live_summary.requirements.iter().zip(&summary.requirements) {
        assert_eq!(
            (a.id.as_str(), a.status.is_pass()),
            (b.id.as_str(), b.status.is_pass())
        );
    }
    // The skeleton is the recorded bundle without its buckets.
    assert!(skel.live);
    assert_eq!(skel.buckets, rec.buckets);
    assert_eq!(skel.dt_s, rec.dt_s);
    assert_eq!(skel.ports.len(), rec.ports.len());
    assert_eq!(skel.clocks.len(), rec.clocks.len());
    assert_eq!(skel.servo_states, rec.servo_states);
    assert!(skel.ports.iter().all(|p| p.util.is_empty()));
    assert_eq!(rows.len(), BUCKETS);

    // Ports: drops agree exactly, load closely, queue peaks never above the recorded peak.
    let mut util_err = 0.0f64;
    let mut busy_buckets = 0;
    let mut transient_queue = false;
    for (pi, p) in rec.ports.iter().enumerate() {
        assert_eq!(
            rows[BUCKETS - 1].drops[pi],
            p.drops[BUCKETS - 1],
            "{}",
            p.path
        );
        for (b, row) in rows.iter().enumerate().take(BUCKETS) {
            util_err += (row.util[pi] - p.util[b]).abs() as f64;
            for (peak, end) in row.queue_peak_b[pi].into_iter().zip(row.queue_end_b[pi]) {
                assert!(
                    peak >= end,
                    "{} bucket {b}: {end} B waiting exceeds peak {peak} B",
                    p.path
                );
                transient_queue |= peak > 0 && end == 0;
            }
            assert!(
                row.queue_max_b[pi] <= p.queue_max_b[b] + 1.0,
                "{} bucket {b}: live peak {} above recorded {}",
                p.path,
                row.queue_max_b[pi],
                p.queue_max_b[b]
            );
            busy_buckets += (p.util[b] > 0.0) as usize;
        }
    }
    assert!(
        busy_buckets > 100,
        "the run carries traffic ({busy_buckets} busy buckets)"
    );
    assert!(
        transient_queue,
        "the viewer should show queues that empty before the bucket ends"
    );
    let mean_err = util_err / (rec.ports.len() * BUCKETS) as f64;
    assert!(mean_err < 0.002, "mean link-load difference {mean_err}");

    // Clocks: the servo state at each bucket end agrees, and the worst offset after warmup
    // has the same size.
    let warm = (0.5 / rec.dt_s).ceil() as usize + 1;
    let mut same = 0;
    for (ci, c) in rec.clocks.iter().enumerate() {
        for (b, row) in rows.iter().enumerate().take(BUCKETS) {
            same += (row.servo[ci] == c.servo[b]) as usize;
        }
        let worst = |lo: &dyn Fn(usize) -> f32, hi: &dyn Fn(usize) -> f32| {
            (warm..BUCKETS)
                .map(|b| lo(b).abs().max(hi(b).abs()))
                .fold(0.0f32, f32::max)
        };
        let live_w = worst(&|b| rows[b].offset_min_s[ci], &|b| rows[b].offset_max_s[ci]);
        let rec_w = worst(&|b| c.offset_min_s[b], &|b| c.offset_max_s[b]);
        let name = &rec.nodes[c.node].name;
        assert!(
            live_w <= rec_w * 1.1 + 5e-9 && rec_w <= live_w * 1.1 + 5e-9,
            "{name}: worst offset live {live_w} vs recorded {rec_w}"
        );
    }
    let total = rec.clocks.len() * BUCKETS;
    assert!(
        same * 100 >= total * 99,
        "servo states agree in {same} of {total} buckets"
    );
}

#[test]
fn the_live_page_template_starts_from_a_skeleton() {
    let mut live = LiveSim::new(network()).unwrap();
    let lv = LiveView::new(&live, 10);
    let json = serde_json::to_value(lv.bundle()).unwrap();
    assert_eq!(json["live"], true);
    assert!(json["summary"].is_null());
    // A recorded bundle does not carry the flag.
    let spec = network().to_spec().unwrap();
    let (summary, obs) = sysml_net::sim::simulate(spec.clone()).unwrap();
    let rec = serde_json::to_value(view::from_run(&spec, &summary, &obs, 10).unwrap()).unwrap();
    assert!(rec.get("live").is_none());
    live.finish().unwrap();
}

#[test]
fn sub_bucket_steps_preserve_viewer_rows() {
    let mut whole_run = LiveSim::new(network()).unwrap();
    let mut fine_run = LiveSim::new(network()).unwrap();
    let mut whole_view = LiveView::new(&whole_run, 30);
    let mut fine_view = LiveView::new(&fine_run, 30);
    let mut got = Vec::new();

    for step in 1..=3000 {
        let rows = fine_view.advance_to(&mut fine_run, step * 500_000).unwrap();
        assert_eq!(rows.len(), usize::from(step % 100 == 0));
        assert_eq!(fine_run.sim().now_ns(), step * 500_000);
        got.extend(rows);
    }
    let want = whole_view.advance(&mut whole_run, 30).unwrap();
    assert_eq!(
        serde_json::to_value(got).unwrap(),
        serde_json::to_value(want).unwrap(),
    );
}

/// A row has the least and the greatest offset of each clock at five moments of its bucket, a
/// fifth of it apart, the last at its end.
#[test]
fn the_offsets_of_a_row_are_those_at_a_fifth_of_a_bucket_each() {
    const ROWS: usize = 30;
    let mut live = LiveSim::new(network()).unwrap();
    let mut view = LiveView::new(&live, ROWS);
    let rows = view.advance(&mut live, ROWS).unwrap();
    let clocks = &view.bundle().clocks;
    let mut other = LiveSim::new(network()).unwrap();
    let spec = network().to_spec().unwrap();
    for (b, row) in rows.iter().enumerate() {
        let mut seen = vec![(f64::INFINITY, f64::NEG_INFINITY); clocks.len()];
        for fifth in 1..=5 {
            // 1.5 s in 30 rows: 50 ms each.
            let at_ms = b * 50 + fifth * 10;
            other.run_until(at_ms as f64 / 1e3).unwrap();
            for (clock, (min, max)) in clocks.iter().zip(&mut seen) {
                let name = &spec.nodes[clock.node].name;
                let node = other.model().nodes.iter().find(|n| n.name == *name);
                let (_, model) = node.unwrap().part.device().ports_and_clock();
                let offset = model.unwrap().live.true_offset_s;
                (*min, *max) = (min.min(offset), max.max(offset));
            }
        }
        for (i, (min, max)) in seen.into_iter().enumerate() {
            let shown = (row.offset_min_s[i], row.offset_max_s[i]);
            assert_eq!(shown, (min as f32, max as f32), "row {b}, clock {i}");
        }
    }
}

#[test]
fn preview_history_does_not_discard_in_flight_frames() {
    let model = text::parse(
        "net Slow {
            duration 63 s
            warmup 0 s
            station tx [eth: 1 Gbps]
            station rx [eth: 1 Gbps]
            link cable tx.eth <-> rx.eth delay 61 s
            stream payload tx.eth -> rx.eth { bytes 1000; period 120 s; phase 1 s }
            req Delivery: stream_deadline payload max_loss 0
        }",
    )
    .unwrap();
    let mut reference = LiveSim::new(model.clone()).unwrap();
    let mut preview = LiveSim::new(model).unwrap();
    preview.run_until(61.5).unwrap();
    preview.trim_preview_samples();
    let plain = reference.finish().unwrap();
    let trimmed = preview.finish().unwrap();
    assert_eq!(plain.streams[0].frames_delivered, 1, "{plain:#?}");
    assert_eq!(
        trimmed.streams[0].frames_delivered,
        plain.streams[0].frames_delivered
    );
    let stream = &trimmed.streams[0];
    assert_eq!(
        stream.frames_released,
        stream.frames_delivered + stream.frames_lost + stream.in_flight_at_end
    );
    assert_eq!(trimmed.status, plain.status);
}
