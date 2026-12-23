//! Native streaming PCAPNG feed and JSON-lines control/orchestration runner for `rsysdsl net-sim`.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use sysml_net::columnar::RunFormat;
use sysml_net::control::{
    ControlCommand, ControlRequest, ControlSession, CONTROL_PROTOCOL_VERSION,
};
use sysml_net::feed::{ExternalPtpMode, FeedConfig, FeedMode, PortFeedConfig, SpeedPacer};
use sysml_net::net::Network;
use sysml_net::observe::Observer;
use sysml_net::sim::{CaptureRequest, CaptureResult, LiveSim, RunSummary};
use sysml_net::spec::NetSpec;

/// Parsed `--control` endpoint for `rsysdsl net-sim`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlEndpoint {
    Stdio,
    #[cfg(unix)]
    Unix(PathBuf),
    Tcp(String),
}

impl ControlEndpoint {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed == "stdio" {
            return Ok(Self::Stdio);
        }
        if let Some(addr) = trimmed.strip_prefix("tcp:") {
            if addr.is_empty() {
                return Err("`--control tcp:<HOST:PORT>` requires an address".into());
            }
            return Ok(Self::Tcp(addr.to_string()));
        }
        if let Some(path) = trimmed.strip_prefix("unix:") {
            #[cfg(unix)]
            {
                if path.is_empty() {
                    return Err("`--control unix:<PATH>` requires a socket path".into());
                }
                return Ok(Self::Unix(PathBuf::from(path)));
            }
            #[cfg(not(unix))]
            {
                let _ = path;
                return Err("`--control unix:...` is only supported on Unix platforms".into());
            }
        }
        Err(format!(
            "unsupported `--control` endpoint `{raw}` (expected `stdio`, `unix:<PATH>`, or `tcp:<HOST:PORT>`)"
        ))
    }
}

/// Parse `--feed-map <IF=NODE.PORT>` into a [`PortFeedConfig`].
pub fn parse_feed_map(
    raw: &str,
    mode: FeedMode,
    ptp: ExternalPtpMode,
) -> Result<PortFeedConfig, String> {
    let (if_name, target) = raw.split_once('=').ok_or_else(|| {
        format!("invalid `--feed-map` `{raw}`: expected `<IF_NAME>=<NODE>.<PORT>`")
    })?;
    let if_name = if_name.trim();
    if if_name.is_empty() {
        return Err(format!(
            "invalid `--feed-map` `{raw}`: interface name is empty"
        ));
    }
    let (node, port) = target.trim().split_once('.').ok_or_else(|| {
        format!("invalid `--feed-map` `{raw}`: target `{target}` must be `<NODE>.<PORT>`")
    })?;
    let node = node.trim();
    let port = port.trim();
    if node.is_empty() || port.is_empty() {
        return Err(format!(
            "invalid `--feed-map` `{raw}`: node and port must be non-empty"
        ));
    }
    Ok(PortFeedConfig {
        if_name: if_name.to_string(),
        node: node.to_string(),
        port: port.to_string(),
        mode,
        ptp,
        rewrite: None,
        default_pcp: 0,
    })
}

/// Interactive / streaming run configuration for `net-sim`.
pub struct InteractiveOptions {
    pub feed_in: Option<PathBuf>,
    pub feed_out: Option<PathBuf>,
    pub feed_config: Option<FeedConfig>,
    pub speed: f64,
    pub control: Option<ControlEndpoint>,
    pub start_paused: bool,
}

enum FeedMsg {
    Bytes(Vec<u8>),
    Eof,
    Err(String),
}

enum CtrlMsg {
    Request {
        line: String,
        reply: mpsc::SyncSender<Vec<String>>,
    },
    StdioEof,
}

fn spawn_feed_reader(path: PathBuf) -> Result<mpsc::Receiver<FeedMsg>, String> {
    let mut reader: Box<dyn Read + Send> = if path.as_os_str() == "-" {
        Box::new(io::stdin())
    } else {
        let f = File::open(&path)
            .map_err(|e| format!("failed to open PCAPNG feed '{}': {e}", path.display()))?;
        Box::new(f)
    };
    let (tx, rx) = mpsc::sync_channel::<FeedMsg>(64);
    thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => {
                    let _ = tx.send(FeedMsg::Eof);
                    break;
                }
                Ok(n) => {
                    if tx.send(FeedMsg::Bytes(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(FeedMsg::Err(e.to_string()));
                    break;
                }
            }
        }
    });
    Ok(rx)
}

fn open_feed_writer(path: &Path) -> Result<Box<dyn Write>, String> {
    if path.as_os_str() == "-" {
        Ok(Box::new(io::stdout()))
    } else {
        let f = File::create(path).map_err(|e| {
            format!(
                "failed to create PCAPNG feed output '{}': {e}",
                path.display()
            )
        })?;
        Ok(Box::new(io::BufWriter::new(f)))
    }
}

struct SocketCleanup {
    #[cfg(unix)]
    unix_path: Option<PathBuf>,
}

impl Drop for SocketCleanup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(p) = &self.unix_path {
            let _ = fs::remove_file(p);
        }
    }
}

fn serve_stream<R: Read, W: Write>(reader: R, mut writer: W, tx: mpsc::Sender<CtrlMsg>) {
    let mut buf = BufReader::new(reader);
    let mut line = String::new();
    loop {
        line.clear();
        match buf.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let (rtx, rrx) = mpsc::sync_channel::<Vec<String>>(1);
                if tx
                    .send(CtrlMsg::Request {
                        line: trimmed.to_string(),
                        reply: rtx,
                    })
                    .is_err()
                {
                    break;
                }
                let Ok(lines) = rrx.recv() else {
                    break;
                };
                for out_line in lines {
                    if writeln!(writer, "{out_line}").is_err() {
                        return;
                    }
                }
                if writer.flush().is_err() {
                    return;
                }
            }
        }
    }
}

fn spawn_control_server(
    endpoint: &ControlEndpoint,
) -> Result<(mpsc::Receiver<CtrlMsg>, SocketCleanup), String> {
    let (tx, rx) = mpsc::channel::<CtrlMsg>();
    match endpoint {
        ControlEndpoint::Stdio => {
            thread::spawn(move || {
                let stdin = io::stdin();
                let mut stdout = io::stdout();
                let mut buf = BufReader::new(stdin.lock());
                let mut line = String::new();
                loop {
                    line.clear();
                    match buf.read_line(&mut line) {
                        Ok(0) | Err(_) => {
                            let _ = tx.send(CtrlMsg::StdioEof);
                            break;
                        }
                        Ok(_) => {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            let (rtx, rrx) = mpsc::sync_channel::<Vec<String>>(1);
                            if tx
                                .send(CtrlMsg::Request {
                                    line: trimmed.to_string(),
                                    reply: rtx,
                                })
                                .is_err()
                            {
                                break;
                            }
                            let Ok(lines) = rrx.recv() else {
                                break;
                            };
                            for out_line in lines {
                                if writeln!(stdout, "{out_line}").is_err() {
                                    return;
                                }
                            }
                            let _ = stdout.flush();
                        }
                    }
                }
            });
            Ok((
                rx,
                SocketCleanup {
                    #[cfg(unix)]
                    unix_path: None,
                },
            ))
        }
        ControlEndpoint::Tcp(addr) => {
            let listener = TcpListener::bind(addr)
                .map_err(|e| format!("failed to bind control TCP `{addr}`: {e}"))?;
            let local = listener
                .local_addr()
                .map_err(|e| format!("failed to read bound TCP address: {e}"))?;
            eprintln!("control listening on tcp:{local}");
            thread::spawn(move || {
                for conn in listener.incoming().flatten() {
                    let Ok(writer) = conn.try_clone() else {
                        continue;
                    };
                    let tx = tx.clone();
                    thread::spawn(move || serve_stream(conn, writer, tx));
                }
            });
            Ok((
                rx,
                SocketCleanup {
                    #[cfg(unix)]
                    unix_path: None,
                },
            ))
        }
        #[cfg(unix)]
        ControlEndpoint::Unix(path) => {
            use std::os::unix::net::UnixListener;
            if path.exists() {
                let _ = fs::remove_file(path);
            }
            let listener = UnixListener::bind(path).map_err(|e| {
                format!(
                    "failed to bind control Unix socket '{}': {e}",
                    path.display()
                )
            })?;
            eprintln!("control listening on unix:{}", path.display());
            let path_clone = path.clone();
            thread::spawn(move || {
                for conn in listener.incoming().flatten() {
                    let Ok(writer) = conn.try_clone() else {
                        continue;
                    };
                    let tx = tx.clone();
                    thread::spawn(move || serve_stream(conn, writer, tx));
                }
            });
            Ok((
                rx,
                SocketCleanup {
                    unix_path: Some(path_clone),
                },
            ))
        }
    }
}

/// Run a native simulation with PCAPNG feed, wall-clock speed pacing, and/or JSON-lines control.
pub fn run_interactive_net_sim(
    spec: NetSpec,
    stream: Option<(&Path, RunFormat)>,
    capture: Option<CaptureRequest>,
    opts: InteractiveOptions,
) -> Result<(RunSummary, Observer, Option<CaptureResult>), String> {
    let net = Network::from_spec(&spec)?;
    let mut live = LiveSim::new(net)?;
    if let Some((dir, fmt)) = stream {
        live.stream_to(dir, fmt)?;
    }
    let captured_ports = capture.map(|c| live.capture_ports(&c.ports, c.sink));
    if matches!(&captured_ports, Some(p) if p.is_empty()) {
        let all = live.sim().capture_paths();
        let shown: Vec<&str> = all.iter().take(4).map(String::as_str).collect();
        return Err(format!(
            "no port matches the capture globs (ports are named like {}{})",
            shown.join(", "),
            if all.len() > 4 { ", ..." } else { "" }
        ));
    }

    let mut session = ControlSession::new(live);
    session.set_speed(opts.speed)?;
    session.set_paused(opts.start_paused);

    let feed_rx = match (opts.feed_in, opts.feed_config) {
        (Some(path), Some(cfg)) => {
            let resp = session.handle(ControlRequest {
                v: CONTROL_PROTOCOL_VERSION,
                id: "cli-feed-init".into(),
                actor: Some("cli".into()),
                cmd: ControlCommand::FeedConfigure { config: cfg },
            });
            if !resp.ok {
                return Err(resp
                    .error
                    .map_or_else(|| "failed to configure feed".into(), |e| e.message));
            }
            Some(spawn_feed_reader(path)?)
        }
        _ => None,
    };
    let mut feed_writer = match &opts.feed_out {
        Some(p) => Some(open_feed_writer(p)?),
        None => None,
    };

    let is_stdio_control = matches!(opts.control, Some(ControlEndpoint::Stdio));
    let (ctrl_rx, _cleanup) = match &opts.control {
        Some(ep) => {
            let (rx, cleanup) = spawn_control_server(ep)?;
            (Some(rx), Some(cleanup))
        }
        None => (None, None),
    };

    let wall_start = Instant::now();
    let mut pacer = SpeedPacer::new(session.speed(), 0, session.live().sim().now_ns())?;
    let mut last_paused = session.paused();
    let mut last_speed = session.speed();
    let mut stdio_eof = false;
    let mut feed_done = feed_rx.is_none();
    let step_ns = 1_000_000u64;
    let poll_dur = Duration::from_millis(2);

    loop {
        // 1. Drain control requests immediately (even when paused or waiting on feed watermark).
        if let Some(rx) = &ctrl_rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    CtrlMsg::Request { line, reply } => {
                        let resp_json = session.handle_json(&line);
                        let mut out_lines = vec![resp_json];
                        for ev in session.drain_events() {
                            if let Ok(s) = serde_json::to_string(&ev) {
                                out_lines.push(s);
                            }
                        }
                        let _ = reply.send(out_lines);
                    }
                    CtrlMsg::StdioEof => {
                        stdio_eof = true;
                    }
                }
            }
        }

        // Sync pacer on pause/resume or speed changes.
        let now_wall = wall_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        let now_sim = session.live().sim().now_ns();
        if (last_paused && !session.paused()) || (session.speed() != last_speed) {
            pacer.set_speed(session.speed(), now_wall, now_sim)?;
        }
        last_paused = session.paused();
        last_speed = session.speed();

        // 2. Drain available PCAPNG feed bytes while the feeder has headroom.
        //    When paused or paced slower than the producer, stopping here lets the bounded
        //    sync_channel fill and back-pressure the OS pipe without dropping frames.
        if let Some(rx) = &feed_rx {
            while session
                .feeder()
                .is_none_or(|f| f.can_accept(64 * 1024, 1024))
            {
                match rx.try_recv() {
                    Ok(FeedMsg::Bytes(b)) => {
                        session.push_feed_bytes(&b)?;
                    }
                    Ok(FeedMsg::Eof) => {
                        session.mark_feed_eof();
                        feed_done = true;
                        break;
                    }
                    Ok(FeedMsg::Err(e)) => return Err(format!("PCAPNG feed read error: {e}")),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        session.mark_feed_eof();
                        feed_done = true;
                        break;
                    }
                }
            }
        }

        // 3. Advance simulation if running (not paused, not finished).
        let duration_ns = (session.live().sim().duration_s() * 1e9).round() as u64;
        let horizon_ns = session.feeder().map_or(u64::MAX, |f| f.sim_horizon_ns());
        let mut did_work = false;
        if !session.paused() && !session.finished() {
            let wall_ns = wall_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            let cur_ns = session.live().sim().now_ns();
            let target_ns = pacer.target_sim_ns(wall_ns, horizon_ns, duration_ns);
            if target_ns > cur_ns {
                let slice_ns = cur_ns.saturating_add(step_ns).min(target_ns);
                if let Some(feeder) = session.feeder_mut() {
                    let _ = feeder.sim_horizon_ns();
                }
                // Drain feeder and advance via ControlSession's live sim.
                let step_s = slice_ns as f64 * 1e-9;
                let resp = session.handle(ControlRequest {
                    v: CONTROL_PROTOCOL_VERSION,
                    id: String::new(),
                    actor: Some("runner".into()),
                    cmd: ControlCommand::Step {
                        dt_s: None,
                        until_s: Some(step_s),
                    },
                });
                if !resp.ok {
                    return Err(resp
                        .error
                        .map_or_else(|| "simulation step failed".into(), |e| e.message));
                }
                did_work = true;
            }
        }

        // 4. Flush outbound gPTP / SyncCredit PCAPNG bytes.
        if let Some(w) = feed_writer.as_deref_mut() {
            let out = session.poll_feed_tx(false);
            if !out.is_empty() {
                w.write_all(&out).map_err(|e| e.to_string())?;
                w.flush().map_err(|e| e.to_string())?;
            }
        }

        // 5. Exit checks.
        if session.finished() || (is_stdio_control && stdio_eof) {
            break;
        }
        if !session.paused() && session.live().sim().now_ns() >= duration_ns {
            break;
        }

        // 6. Sleep briefly when idle (paused, waiting on feed watermark, or wall-clock paced).
        if !did_work {
            let wait = if !session.paused()
                && session.speed() > 0.0
                && horizon_ns > session.live().sim().now_ns()
            {
                let next_sim = session
                    .live()
                    .sim()
                    .now_ns()
                    .saturating_add(step_ns)
                    .min(horizon_ns);
                let w_ns = wall_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                Duration::from_nanos(pacer.sleep_ns_until(w_ns, next_sim)).min(poll_dur)
            } else {
                poll_dur
            };
            if let Some(rx) = &ctrl_rx {
                if let Ok(msg) = rx.recv_timeout(wait) {
                    match msg {
                        CtrlMsg::Request { line, reply } => {
                            let resp_json = session.handle_json(&line);
                            let mut out_lines = vec![resp_json];
                            for ev in session.drain_events() {
                                if let Ok(s) = serde_json::to_string(&ev) {
                                    out_lines.push(s);
                                }
                            }
                            let _ = reply.send(out_lines);
                        }
                        CtrlMsg::StdioEof => stdio_eof = true,
                    }
                }
            } else if !feed_done {
                if let Some(rx) = &feed_rx {
                    match rx.recv_timeout(wait) {
                        Ok(FeedMsg::Bytes(b)) => {
                            session.push_feed_bytes(&b)?;
                        }
                        Ok(FeedMsg::Eof) => {
                            session.mark_feed_eof();
                            feed_done = true;
                        }
                        Ok(FeedMsg::Err(e)) => return Err(format!("PCAPNG feed read error: {e}")),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            session.mark_feed_eof();
                            feed_done = true;
                        }
                    }
                }
            } else if !wait.is_zero() {
                thread::sleep(wait);
            }
        }
    }

    if let Some(w) = feed_writer.as_deref_mut() {
        let out = session.poll_feed_tx(true);
        if !out.is_empty() {
            w.write_all(&out).map_err(|e| e.to_string())?;
            w.flush().map_err(|e| e.to_string())?;
        }
    }

    let was_paused_eof = is_stdio_control && stdio_eof && session.paused() && !session.finished();
    let mut live = session.into_live();
    let summary = if was_paused_eof {
        live.stop()?
    } else {
        live.finish()?
    };
    let result = match captured_ports {
        None => None,
        Some(ports) => {
            let records = live
                .finish_capture()
                .map_err(|e| format!("packet capture failed: {e}"))?;
            Some(CaptureResult { ports, records })
        }
    };
    let (_, sim, _) = live.into_parts();
    Ok((summary, sim.obs, result))
}
