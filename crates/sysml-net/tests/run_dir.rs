//! Streamed run directories (`Observer::stream_to` / `finish_run`, `query_run_dir`): the tables
//! must hold exactly what the in-memory logs and the JSONL run hold.

use std::path::{Path, PathBuf};

use rnanoarrow::{read_ipc_stream, RecordBatch};
use sysml_net::columnar::{query_run_dir, RunFormat};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions, Override};
use sysml_net::observe::{query_jsonl, EventKind, NetEvent, Note, Observer, StateKind};
use sysml_net::sim::{simulate, simulate_to};
use sysml_net::spec::{NetSpec, TraceLevel};

const FULL: [&str; 2] = ["sim.duration=0.3", "sim.traceLevel=full"];

fn spec(sets: &[&str]) -> NetSpec {
    let opts = ElaborateOptions {
        root: None,
        overrides: sets
            .iter()
            .map(|s| s.parse::<Override>().unwrap())
            .collect(),
    };
    elaborate_units(&sysml_net::reference_units(), &opts).unwrap()
}

/// A temp directory removed when the test ends, also when it fails.
struct TmpDir(PathBuf);

impl TmpDir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("rsysdsl_run_dir_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        TmpDir(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn header() -> serde_json::Value {
    serde_json::json!({"t": "test"})
}

fn run_json(dir: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dir.join("run.json")).unwrap()).unwrap()
}

/// All batches of a table file named in run.json's `tables`.
fn table(dir: &Path, run: &serde_json::Value, name: &str) -> Vec<RecordBatch> {
    let file = run["tables"][name].as_str().unwrap();
    let bytes = std::fs::read(dir.join(file)).unwrap();
    read_ipc_stream(&bytes).unwrap().1
}

fn row_count(batches: &[RecordBatch]) -> usize {
    batches.iter().map(|b| b.num_rows).sum()
}

/// EventKind of each dictionary index (the `kind` column), and of each Note index.
const KINDS: [EventKind; 7] = [
    EventKind::Enqueue,
    EventKind::Transmit,
    EventKind::Drop,
    EventKind::Deliver,
    EventKind::FrameDone,
    EventKind::PtpTx,
    EventKind::PtpRx,
];
const NOTES: [Note; 7] = [
    Note::None,
    Note::QueueFull,
    Note::SharedBufferFull,
    Note::BitError,
    Note::ReassemblyBufferFull,
    Note::Datagram,
    Note::FrameDone,
];

/// Rebuild the events of the `events` table as the JSONL form would print them.
fn events_from_table(batches: &[RecordBatch]) -> Vec<NetEvent> {
    // The index order of the dictionaries must match the enums.
    for (i, k) in KINDS.iter().enumerate() {
        assert_eq!(*k as usize, i);
        assert_eq!(serde_json::to_value(k).unwrap(), EventKind::LITERALS[i]);
    }
    for (i, n) in NOTES.iter().enumerate() {
        assert_eq!(*n as usize, i);
    }
    let mut out = Vec::new();
    for b in batches {
        let c = &b.columns;
        let (t, kind, at, what) = (
            c[0].values_typed::<u64>(),
            c[1].values_typed::<u8>(),
            &c[2],
            &c[3],
        );
        let (seq, dgram, frag, bytes) = (
            c[4].values_typed::<u32>(),
            c[5].values_typed::<u32>(),
            c[6].values_typed::<u16>(),
            c[7].values_typed::<u32>(),
        );
        let (queue, ts, note) = (
            c[8].values_typed::<u8>(),
            c[9].values_typed::<f64>(),
            c[10].values_typed::<u8>(),
        );
        let (lat, span) = (c[11].values_typed::<u64>(), c[12].values_typed::<u64>());
        for r in 0..b.num_rows {
            let k = kind[r] as usize;
            let n = note[r] as usize;
            let text = match NOTES[n] {
                Note::FrameDone => format!(
                    "worst datagram latency {:.3} us, frame span {:.3} us",
                    lat[r] as f64 * 1e-3,
                    span[r] as f64 * 1e-3
                ),
                _ => Note::LITERALS[n].to_string(),
            };
            out.push(NetEvent {
                t: t[r],
                kind: KINDS[k],
                at: at.str_at(r).unwrap().to_string(),
                what: what.str_at(r).unwrap().to_string(),
                seq: seq[r],
                dgram: dgram[r],
                frag: frag[r],
                bytes: bytes[r],
                queue: queue[r],
                ts: ts[r],
                note: text,
            });
        }
    }
    out
}

#[test]
fn arrows_run_equals_the_in_memory_logs() {
    let (mem_sum, obs) = simulate(spec(&FULL)).unwrap();
    let dir = TmpDir::new("eq");
    let (s2, mut obs2) = simulate_to(spec(&FULL), Some((dir.path(), RunFormat::Arrows))).unwrap();
    let files = obs2
        .finish_run(&header(), &serde_json::to_value(&s2).unwrap())
        .unwrap();
    let run = run_json(dir.path());

    // Summaries.
    assert_eq!(
        serde_json::to_string(&mem_sum).unwrap(),
        serde_json::to_string(&s2).unwrap()
    );
    assert_eq!(run["summary"], serde_json::to_value(&mem_sum).unwrap());

    // States.
    let states = table(dir.path(), &run, "states");
    assert_eq!(files.states as usize, obs.paths().len());
    assert_eq!(row_count(&states), obs.paths().len());
    assert_eq!(run["rows"]["states"], obs.paths().len());
    let mut i = 0usize;
    for b in &states {
        let c = &b.columns;
        for r in 0..b.num_rows {
            assert_eq!(c[0].values_typed::<u32>()[r] as usize, i);
            assert_eq!(c[1].str_at(r).unwrap(), obs.paths()[i]);
            match obs.kind(i as u32) {
                StateKind::Num { unit } => {
                    assert_eq!(c[2].values_typed::<u8>()[r], 0, "{}", obs.paths()[i]);
                    assert_eq!(c[3].str_at(r).unwrap(), unit);
                    assert!(!c[4].is_valid(r));
                }
                StateKind::Enum { literals } => {
                    assert_eq!(c[2].values_typed::<u8>()[r], 1, "{}", obs.paths()[i]);
                    assert!(!c[3].is_valid(r));
                    assert_eq!(
                        c[4].str_at(r).unwrap(),
                        serde_json::to_string(literals).unwrap()
                    );
                }
            }
            i += 1;
        }
    }

    // Changes: the JSONL order, values bit for bit.
    let mut expected: Vec<(u64, u32, u64)> = Vec::new();
    for (i, path) in obs.paths().iter().enumerate() {
        for &(t, v) in obs.history(path).unwrap() {
            expected.push((t, i as u32, v.to_bits()));
        }
    }
    expected.sort_by_key(|(t, i, _)| (*t, *i));
    let changes = table(dir.path(), &run, "changes");
    let mut got: Vec<(u64, u32, u64)> = Vec::new();
    for b in &changes {
        let (t, id, v) = (
            b.columns[0].values_typed::<u64>(),
            b.columns[1].values_typed::<u32>(),
            b.columns[2].values_typed::<f64>(),
        );
        got.extend((0..b.num_rows).map(|r| (t[r], id[r], v[r].to_bits())));
    }
    assert_eq!(files.changes as usize, expected.len());
    assert_eq!(row_count(&changes), expected.len());
    assert_eq!(run["rows"]["changes"], expected.len());
    if let Some(k) = (0..expected.len().min(got.len())).find(|&k| got[k] != expected[k]) {
        panic!(
            "change row {k}: table {:?} vs JSONL order {:?}",
            got[k], expected[k]
        );
    }
    assert_eq!(got.len(), expected.len());

    // Events: the in-memory NetEvent list, in order.
    assert!(!obs.events.is_empty());
    let events = table(dir.path(), &run, "events");
    let got_events = events_from_table(&events);
    assert_eq!(files.events, Some(obs.events.len() as u64));
    assert_eq!(row_count(&events), obs.events.len());
    assert_eq!(run["rows"]["events"], obs.events.len());
    assert_eq!(got_events.len(), obs.events.len());
    for (k, (g, e)) in got_events.iter().zip(&obs.events).enumerate() {
        assert_eq!(g, e, "event row {k}");
        assert_eq!(g.ts.to_bits(), e.ts.to_bits(), "event row {k} ts");
    }
}

#[test]
fn query_run_dir_matches_query_jsonl() {
    let (s, obs) = simulate(spec(&FULL)).unwrap();
    let mut jsonl = Vec::new();
    obs.write_jsonl(&mut jsonl, &header(), &serde_json::to_value(&s).unwrap())
        .unwrap();

    let dir = TmpDir::new("query");
    let (s2, mut obs2) = simulate_to(spec(&FULL), Some((dir.path(), RunFormat::Arrows))).unwrap();
    obs2.finish_run(&header(), &serde_json::to_value(&s2).unwrap())
        .unwrap();

    let patterns = [
        "*.clock.servo.servoState",
        "baseline8.sw1.egress[*].queues[*].occupancy",
        "*",
        "no.such.state",
    ];
    let times = [0, 150_000, 200_000_000, 10_000_000_000u64];
    for pat in patterns {
        for t in times {
            let a = query_jsonl(&jsonl[..], pat, t).unwrap();
            let b = query_run_dir(dir.path(), pat, t).unwrap();
            if pat != "no.such.state" {
                assert!(!a.is_empty(), "{pat} @ {t} matched nothing");
            }
            assert_eq!(
                serde_json::to_string(&a).unwrap(),
                serde_json::to_string(&b).unwrap(),
                "{pat} @ {t} ns"
            );
        }
    }
}

#[test]
fn events_level_has_no_events_table() {
    let dir = TmpDir::new("events_level");
    let (s, mut obs) = simulate_to(
        spec(&["sim.duration=0.3", "sim.traceLevel=events"]),
        Some((dir.path(), RunFormat::Arrows)),
    )
    .unwrap();
    assert_eq!(s.trace_level, TraceLevel::Events);
    let files = obs
        .finish_run(&header(), &serde_json::to_value(&s).unwrap())
        .unwrap();
    assert_eq!(files.events, None);
    assert!(files.changes > 0);
    for e in std::fs::read_dir(dir.path()).unwrap() {
        let name = e.unwrap().file_name().into_string().unwrap();
        assert!(!name.starts_with("events."), "unexpected {name}");
    }
    let run = run_json(dir.path());
    assert!(run["rows"]["events"].is_null());
    assert!(run["tables"].get("events").is_none());
}

#[test]
fn summary_level_cannot_stream() {
    let dir = TmpDir::new("summary_level");
    match simulate_to(
        spec(&["sim.duration=0.3", "sim.traceLevel=summary"]),
        Some((dir.path(), RunFormat::Arrows)),
    ) {
        Ok(_) => panic!("a summary-level run must not stream to a directory"),
        Err(e) => assert!(e.contains("trace level"), "{e}"),
    }
}

#[cfg(feature = "parquet")]
#[test]
fn parquet_run_answers_like_the_arrows_run() {
    let pq = TmpDir::new("parquet");
    let (s, mut obs) = simulate_to(spec(&FULL), Some((pq.path(), RunFormat::Parquet))).unwrap();
    obs.finish_run(&header(), &serde_json::to_value(&s).unwrap())
        .unwrap();
    let ar = TmpDir::new("parquet_vs_arrows");
    let (s2, mut obs2) = simulate_to(spec(&FULL), Some((ar.path(), RunFormat::Arrows))).unwrap();
    obs2.finish_run(&header(), &serde_json::to_value(&s2).unwrap())
        .unwrap();

    // Every table holds the same rows, read through either format.
    let (rp, ra) = (run_json(pq.path()), run_json(ar.path()));
    let read_p = sysml_net::columnar::table_reader(pq.path(), &rp).unwrap();
    for name in ["states", "changes", "events"] {
        let (p, a) = (read_p(name).unwrap(), table(ar.path(), &ra, name));
        assert_eq!(row_count(&p), row_count(&a), "{name} rows");
    }
    for pat in [
        "*.clock.servo.servoState",
        "baseline8.sw1.egress[*].queues[*].occupancy",
        "*",
    ] {
        for t in [0, 150_000, 200_000_000, 10_000_000_000u64] {
            let a = query_run_dir(ar.path(), pat, t).unwrap();
            let b = query_run_dir(pq.path(), pat, t).unwrap();
            assert!(!a.is_empty(), "{pat} @ {t} matched nothing");
            assert_eq!(
                serde_json::to_string(&a).unwrap(),
                serde_json::to_string(&b).unwrap(),
                "{pat} @ {t} ns"
            );
        }
    }
}

#[test]
fn a_state_set_twice_at_one_time_writes_one_row() {
    let dir = TmpDir::new("same_time");
    let mut obs = Observer::new(TraceLevel::Events, 0);
    let a = obs.num("t.a", "1", 0.0);
    let b = obs.num("t.b", "1", 0.0);
    obs.stream_to(dir.path(), RunFormat::Arrows).unwrap();
    obs.set(5, a, 1.0);
    obs.set(5, a, 2.0);
    obs.set(5, b, 3.0);
    obs.set(7, a, 2.0); // no change, not written
    obs.set(9, a, 4.0);
    let files = obs
        .finish_run(&serde_json::json!({}), &serde_json::json!({}))
        .unwrap();
    assert_eq!(files.changes, 5);

    let run = run_json(dir.path());
    let changes = table(dir.path(), &run, "changes");
    let mut rows = Vec::new();
    for b in &changes {
        let (t, id, v) = (
            b.columns[0].values_typed::<u64>(),
            b.columns[1].values_typed::<u32>(),
            b.columns[2].values_typed::<f64>(),
        );
        rows.extend((0..b.num_rows).map(|r| (t[r], id[r], v[r])));
    }
    assert_eq!(
        rows,
        vec![
            (0, a, 0.0),
            (0, b, 0.0),
            (5, a, 2.0),
            (5, b, 3.0),
            (9, a, 4.0)
        ]
    );
}
