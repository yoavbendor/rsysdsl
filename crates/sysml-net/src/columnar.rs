//! Columnar run output: the change log and the frame/gPTP event log streamed to Arrow tables
//! while the simulation runs, written in chunks by background threads.
//!
//! A run directory holds:
//! - `run.json`: the run header, the summary, the format and the row counts;
//! - `states.<ext>`: one row per state (`id`, `path`, `kind`, `unit`, `literals`);
//! - `changes.<ext>`: `t_ns`, `id`, `v`, one row per state change, in time order (the same rows,
//!   in the same order, as the JSONL `change` records);
//! - `events.<ext>` (`full` level only): one row per frame operation and gPTP message.
//!
//! `<ext>` is `parquet` (one row group per chunk, ZSTD) or `arrows` (Arrow IPC stream).
//! Strings never reach the hot path: event locations, stream names and notes are dictionary
//! columns whose values were interned before the run.

use std::fs::File;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

use rnanoarrow::{
    spawn_sink, BatchSink, ChunkedTable, Column, DataType, Field, IpcStreamWriter, RecordBatch,
    Schema, ThreadSink,
};
use serde::Serialize;

/// Rows per chunk (one Parquet row group or one IPC record batch).
pub const CHUNK_ROWS: usize = 1 << 16;
/// Chunks that may wait for a writer thread before the simulation blocks.
const QUEUE_DEPTH: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RunFormat {
    /// Arrow IPC stream files (`.arrows`).
    Arrows,
    /// Parquet files (needs the `parquet` feature).
    Parquet,
}

impl RunFormat {
    pub fn ext(self) -> &'static str {
        match self {
            RunFormat::Arrows => "arrows",
            RunFormat::Parquet => "parquet",
        }
    }

    /// Parquet when this build can write it, else Arrow IPC.
    pub fn best() -> Self {
        if cfg!(feature = "parquet") {
            RunFormat::Parquet
        } else {
            RunFormat::Arrows
        }
    }
}

impl std::str::FromStr for RunFormat {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "arrows" | "arrow" | "ipc" => Ok(RunFormat::Arrows),
            "parquet" => Ok(RunFormat::Parquet),
            _ => Err(format!("unknown run format `{s}` (parquet | arrows)")),
        }
    }
}

/// A table file: Arrow IPC stream or Parquet.
enum FileSink {
    Ipc(IpcStreamWriter<BufWriter<File>>),
    #[cfg(feature = "parquet")]
    Parquet(rnanoarrow::parquet::ParquetWriter),
}

impl BatchSink for FileSink {
    fn write_batch(&mut self, batch: &RecordBatch) -> io::Result<()> {
        match self {
            FileSink::Ipc(w) => w.write_batch(batch),
            #[cfg(feature = "parquet")]
            FileSink::Parquet(w) => BatchSink::write_batch(w, batch),
        }
    }

    fn finish(&mut self) -> io::Result<()> {
        match self {
            FileSink::Ipc(w) => BatchSink::finish(w),
            #[cfg(feature = "parquet")]
            FileSink::Parquet(w) => BatchSink::finish(w),
        }
    }
}

fn open_sink(path: &Path, schema: &Schema, fmt: RunFormat) -> io::Result<FileSink> {
    match fmt {
        RunFormat::Arrows => {
            let f = BufWriter::with_capacity(1 << 20, File::create(path)?);
            Ok(FileSink::Ipc(IpcStreamWriter::try_new(f, schema)?))
        }
        #[cfg(feature = "parquet")]
        RunFormat::Parquet => Ok(FileSink::Parquet(
            rnanoarrow::parquet::ParquetWriter::create(path, schema, Default::default())?,
        )),
        #[cfg(not(feature = "parquet"))]
        RunFormat::Parquet => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this build has no Parquet writer (sysml-net `parquet` feature); use --format arrows",
        )),
    }
}

pub(crate) fn dict(index: DataType) -> DataType {
    DataType::Dictionary {
        index_type: Box::new(index),
        value_type: Box::new(DataType::Utf8),
        ordered: false,
    }
}

/// One table being filled row by row, its chunks written on a background thread.
pub(crate) struct Table {
    pub t: ChunkedTable,
    sink: ThreadSink<FileSink>,
    pub rows: u64,
    pub file: PathBuf,
}

impl Table {
    fn open(
        dir: &Path,
        name: &str,
        fmt: RunFormat,
        schema: Schema,
        rows_per_chunk: usize,
        dictionaries: Vec<(usize, Column)>,
    ) -> io::Result<Self> {
        let file = dir.join(format!("{name}.{}", fmt.ext()));
        let sink = open_sink(&file, &schema, fmt)?;
        let t = ChunkedTable::new(schema, rows_per_chunk, dictionaries)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        Ok(Self {
            t,
            sink: spawn_sink(sink, QUEUE_DEPTH),
            rows: 0,
            file,
        })
    }

    /// Complete the row; hand a full chunk to the writer thread.
    #[inline]
    pub fn end_row(&mut self) -> io::Result<()> {
        self.t.end_row();
        self.rows += 1;
        if self.t.is_full() {
            self.flush()?;
        }
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        match self.t.take_batch() {
            Some(b) => self.sink.write_batch(&b),
            None => Ok(()),
        }
    }

    fn finish(mut self) -> io::Result<()> {
        self.flush()?;
        self.sink.finish()?;
        self.sink.join().map(|_| ())
    }
}

pub(crate) const CHANGES: [&str; 3] = ["t_ns", "id", "v"];
pub(crate) const EVENTS: [&str; 13] = [
    "t_ns", "kind", "at", "what", "seq", "dgram", "frag", "bytes", "queue", "ts", "note", "lat_ns",
    "span_ns",
];
// Column indices of the events table.
pub(crate) const E_T: usize = 0;
pub(crate) const E_KIND: usize = 1;
pub(crate) const E_AT: usize = 2;
pub(crate) const E_WHAT: usize = 3;
pub(crate) const E_SEQ: usize = 4;
pub(crate) const E_DGRAM: usize = 5;
pub(crate) const E_FRAG: usize = 6;
pub(crate) const E_BYTES: usize = 7;
pub(crate) const E_QUEUE: usize = 8;
pub(crate) const E_TS: usize = 9;
pub(crate) const E_NOTE: usize = 10;
pub(crate) const E_LAT: usize = 11;
pub(crate) const E_SPAN: usize = 12;

pub(crate) fn changes_schema() -> Schema {
    Schema::new(vec![
        Field::new(CHANGES[0], DataType::UInt64, false),
        Field::new(CHANGES[1], DataType::UInt32, false),
        Field::new(CHANGES[2], DataType::Float64, false),
    ])
}

pub(crate) fn events_schema() -> Schema {
    let types = [
        DataType::UInt64,
        dict(DataType::UInt8),
        dict(DataType::UInt32),
        dict(DataType::UInt32),
        DataType::UInt32,
        DataType::UInt32,
        DataType::UInt16,
        DataType::UInt32,
        DataType::UInt8,
        DataType::Float64,
        dict(DataType::UInt8),
        DataType::UInt64,
        DataType::UInt64,
    ];
    Schema::new(
        EVENTS
            .iter()
            .zip(types)
            .map(|(n, t)| Field::new(*n, t, false))
            .collect(),
    )
}

pub(crate) fn states_schema() -> Schema {
    Schema::new(vec![
        Field::new("id", DataType::UInt32, false),
        Field::new("path", DataType::Utf8, false),
        Field::new("kind", dict(DataType::UInt8), false),
        Field::new("unit", DataType::Utf8, true),
        Field::new("literals", DataType::Utf8, true),
    ])
}

/// The open tables of a run being written.
pub(crate) struct RunOut {
    pub dir: PathBuf,
    pub fmt: RunFormat,
    pub changes: Table,
    pub events: Option<Table>,
    /// First write error; later rows are dropped and the error is reported by `finish`.
    pub err: Option<io::Error>,
}

/// What [`crate::observe::Observer::finish_run`] wrote.
#[derive(Debug, Clone, Serialize)]
pub struct RunFiles {
    pub dir: PathBuf,
    pub format: RunFormat,
    pub states: u64,
    pub changes: u64,
    pub events: Option<u64>,
}

impl RunOut {
    pub fn create(
        dir: &Path,
        fmt: RunFormat,
        events: Option<(Column, Column, Column, Column)>,
    ) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let changes = Table::open(dir, "changes", fmt, changes_schema(), CHUNK_ROWS, vec![])?;
        let events = match events {
            Some((kind, at, what, note)) => Some(Table::open(
                dir,
                "events",
                fmt,
                events_schema(),
                CHUNK_ROWS,
                vec![(E_KIND, kind), (E_AT, at), (E_WHAT, what), (E_NOTE, note)],
            )?),
            None => None,
        };
        Ok(Self {
            dir: dir.to_path_buf(),
            fmt,
            changes,
            events,
            err: None,
        })
    }

    /// Record the first error of a row write.
    #[inline]
    pub fn check(&mut self, r: io::Result<()>) {
        if let Err(e) = r {
            if self.err.is_none() {
                self.err = Some(e);
            }
        }
    }

    /// Close the streamed tables, then write `states` and `run.json`.
    pub fn finish(
        mut self,
        states: &[(String, crate::observe::StateKind)],
        header: &serde_json::Value,
        summary: &serde_json::Value,
        level: crate::spec::TraceLevel,
    ) -> io::Result<RunFiles> {
        if let Some(e) = self.err.take() {
            return Err(e);
        }
        let (n_changes, n_events) = (self.changes.rows, self.events.as_ref().map(|e| e.rows));
        let mut tables = serde_json::Map::new();
        tables.insert("changes".into(), file_name(&self.changes.file));
        self.changes.finish()?;
        if let Some(ev) = self.events.take() {
            tables.insert("events".into(), file_name(&ev.file));
            ev.finish()?;
        }

        let mut st = Table::open(
            &self.dir,
            "states",
            self.fmt,
            states_schema(),
            states.len().max(1),
            vec![(2, Column::from_strs(&["num", "enum"]))],
        )?;
        tables.insert("states".into(), file_name(&st.file));
        for (i, (path, kind)) in states.iter().enumerate() {
            st.t.push(0, i as u32);
            st.t.push_str(1, path);
            match kind {
                crate::observe::StateKind::Num { unit } => {
                    st.t.push(2, 0u8);
                    st.t.push_str(3, unit);
                    st.t.push_null(4);
                }
                crate::observe::StateKind::Enum { literals } => {
                    st.t.push(2, 1u8);
                    st.t.push_null(3);
                    st.t.push_str(4, &serde_json::to_string(literals).unwrap_or_default());
                }
            }
            st.end_row()?;
        }
        st.finish()?;

        let files = RunFiles {
            dir: self.dir.clone(),
            format: self.fmt,
            states: states.len() as u64,
            changes: n_changes,
            events: n_events,
        };
        let run = serde_json::json!({
            "run": header,
            "trace_level": level,
            "format": self.fmt,
            "tables": tables,
            "rows": {"states": files.states, "changes": files.changes, "events": files.events},
            "summary": summary,
        });
        let text = serde_json::to_string_pretty(&run).map_err(io::Error::other)?;
        std::fs::write(self.dir.join("run.json"), text + "\n")?;
        Ok(files)
    }
}

fn file_name(p: &Path) -> serde_json::Value {
    p.file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default()
        .into()
}

/// `run.json` of a run directory.
pub fn read_run_json(dir: &Path) -> io::Result<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(dir.join("run.json"))?).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {e}", dir.join("run.json").display()),
        )
    })
}

/// A function that reads a whole table of the run directory (`states`, `changes`, `events`)
/// as record batches.
pub fn table_reader<'a>(
    dir: &'a Path,
    run: &'a serde_json::Value,
) -> io::Result<impl Fn(&str) -> io::Result<Vec<RecordBatch>> + 'a> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let parquet = match run["format"].as_str() {
        Some("arrows") => false,
        Some("parquet") if cfg!(feature = "parquet") => true,
        f => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                "'{}' is a {} run; this build reads Arrow IPC runs{} (rerun with --format arrows)",
                dir.display(),
                f.unwrap_or("unknown"),
                if cfg!(feature = "parquet") {
                    " and Parquet runs"
                } else {
                    ""
                }
            ),
            ))
        }
    };
    Ok(move |name: &str| -> io::Result<Vec<RecordBatch>> {
        let file = run["tables"][name]
            .as_str()
            .ok_or_else(|| bad(format!("run.json names no `{name}` table")))?;
        if parquet {
            return read_parquet_table(&dir.join(file));
        }
        let bytes = std::fs::read(dir.join(file))?;
        rnanoarrow::read_ipc_stream(&bytes)
            .map(|(_, b)| b)
            .map_err(|e| bad(format!("{file}: {e}")))
    })
}

#[cfg(feature = "parquet")]
fn read_parquet_table(path: &Path) -> io::Result<Vec<RecordBatch>> {
    rnanoarrow::parquet::read_parquet(path, None).map(|(_, b)| b)
}

#[cfg(not(feature = "parquet"))]
fn read_parquet_table(_: &Path) -> io::Result<Vec<RecordBatch>> {
    unreachable!("Parquet runs are refused above without the parquet feature")
}

/// [`crate::observe::query_jsonl`] for a run directory: Arrow IPC (`.arrows`), or Parquet when
/// built with the `parquet` feature.
///
/// Any other Parquet reader works on a Parquet run too, for example DuckDB:
/// `SELECT s.path, c.v FROM 'changes.parquet' c JOIN 'states.parquet' s USING (id)
///  WHERE s.path LIKE '%servoState' AND c.t_ns <= 2500000000 QUALIFY row_number() OVER
///  (PARTITION BY c.id ORDER BY c.t_ns DESC) = 1`.
pub fn query_run_dir(
    dir: &Path,
    pattern: &str,
    t_ns: u64,
) -> io::Result<Vec<crate::observe::QueryAnswer>> {
    use crate::observe::{glob_match, render, QueryAnswer, StateKind};
    let run = read_run_json(dir)?;
    let read = table_reader(dir, &run)?;

    let mut wanted: Vec<Option<(String, StateKind)>> = Vec::new();
    for b in read("states")? {
        let (id, path, kind) = (&b.columns[0], &b.columns[1], &b.columns[2]);
        let (unit, lits) = (&b.columns[3], &b.columns[4]);
        for (r, &id) in id.values_typed::<u32>().iter().enumerate() {
            let p = path.str_at(r).unwrap_or("");
            if !glob_match(pattern, p) {
                continue;
            }
            // By name: an Arrow IPC run has `kind` dictionary-encoded, a Parquet run decoded.
            let k = if kind.str_at(r) == Some("enum") {
                StateKind::Enum {
                    literals: serde_json::from_str(lits.str_at(r).unwrap_or("[]"))
                        .unwrap_or_default(),
                }
            } else {
                StateKind::Num {
                    unit: unit.str_at(r).unwrap_or("1").to_string(),
                }
            };
            let i = id as usize;
            if wanted.len() <= i {
                wanted.resize(i + 1, None);
            }
            wanted[i] = Some((p.to_string(), k));
        }
    }
    if wanted.iter().all(Option::is_none) {
        return Ok(Vec::new());
    }
    // Rows are in time order, except initial values of states registered during the run:
    // keep the latest time <= t_ns, and on equal times the later row.
    let mut best: Vec<Option<(u64, f64)>> = vec![None; wanted.len()];
    for b in read("changes")? {
        let ts = b.columns[0].values_typed::<u64>();
        let ids = b.columns[1].values_typed::<u32>();
        let vs = b.columns[2].values_typed::<f64>();
        for ((&t, &id), &v) in ts.iter().zip(ids).zip(vs) {
            let i = id as usize;
            if t <= t_ns
                && i < wanted.len()
                && wanted[i].is_some()
                && best[i].is_none_or(|(bt, _)| t >= bt)
            {
                best[i] = Some((t, v));
            }
        }
    }
    let mut out: Vec<QueryAnswer> = wanted
        .into_iter()
        .zip(best)
        .filter_map(|(w, b)| {
            let (path, kind) = w?;
            let (since, value) = b?;
            Some(QueryAnswer {
                rendered: render(&kind, value),
                path,
                t_ns,
                value,
                since_ns: since,
            })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}
