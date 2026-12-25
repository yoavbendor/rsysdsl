use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;
use sysml_net::net::Seconds;

use sysml_net::capture::{CaptureRecord, CaptureSink, PcapNgWriter};
use sysml_net::sim::LiveSim;

type Bytes = Rc<RefCell<Vec<u8>>>;

struct BrowserFile(Bytes);

impl Write for BrowserFile {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut bytes = self.0.borrow_mut();
        if data.len() > (32 * 1024 * 1024usize).saturating_sub(bytes.len()) {
            return Err(io::Error::other(
                "capture exceeds the browser's 32 MiB limit",
            ));
        }
        bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct WindowCapture {
    start_ns: u64,
    end_ns: u64,
    paths: Vec<String>,
    writer: PcapNgWriter<BrowserFile>,
}

impl CaptureSink for WindowCapture {
    fn record(&mut self, record: &CaptureRecord) -> io::Result<()> {
        if (self.start_ns..self.end_ns).contains(&record.time.0)
            && self.paths.contains(&record.port)
        {
            self.writer.record(record)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

pub fn run(
    first: u32,
    second: u32,
    start: f64,
    end: f64,
    load_changes: &[(f64, Option<usize>, f64)],
) -> Result<Vec<u8>, String> {
    let mut model = super::selected_model()?;
    if !start.is_finite() || !end.is_finite() || start < 0.0 || start >= end || end - start > 0.021
    {
        return Err("invalid capture time window".into());
    }
    // Include time for observations delivered after their on-wire timestamp.
    let duration = end + 0.1;
    model.sim.duration_s = Seconds(duration);
    model.sim.trace_level = sysml_net::net::TraceLevel::Summary;
    let mut live = LiveSim::new(model)?;
    let paths = live.sim().capture_paths();
    let selected = [first, second]
        .into_iter()
        .filter(|&i| i != u32::MAX)
        .map(|i| paths.get(i as usize).cloned().ok_or("unknown capture port"))
        .collect::<Result<Vec<_>, _>>()?;
    if selected.is_empty() {
        return Err("select at least one capture port".into());
    }
    let bytes = Bytes::default();
    let writer = PcapNgWriter::new(BrowserFile(bytes.clone())).map_err(|e| e.to_string())?;
    live.capture_ports(
        &selected,
        Box::new(WindowCapture {
            start_ns: (start * 1e9).round() as u64,
            end_ns: (end * 1e9).round() as u64,
            paths: selected.clone(),
            writer,
        }),
    );
    // The capture hook orders wire timestamps even when arrival is processed later.
    let mut advance = 0.0;
    let mut replay_to = |target: f64, live: &mut LiveSim| -> Result<(), String> {
        while advance < target {
            advance = (advance + 30.0_f64).min(target);
            live.run_until(advance)?;
            live.trim_preview_samples();
        }
        Ok(())
    };
    for &(at, target, multiplier) in load_changes {
        if !at.is_finite() || at < live.now_s() {
            return Err("invalid multicast load schedule".into());
        }
        if at >= end {
            break;
        }
        replay_to(at, &mut live)?;
        live.set_multicast_source_load(target, multiplier)?;
    }
    replay_to(duration, &mut live)?;
    live.finish_capture().map_err(|e| e.to_string())?;
    Ok(bytes.take())
}
