//! Native streaming PCAPNG feed and JSON-lines control/orchestration runner for `rsysdsl net-sim`.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use sysml_net::columnar::RunFormat;
use sysml_net::control::{
    ControlCommand, ControlRequest, ControlSession, LoggedCommand, CONTROL_PROTOCOL_VERSION,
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
    /// Where to write each command that changes the run, with its simulation time.
    pub control_log: Option<PathBuf>,
    /// Such a file, to do the same again.
    pub replay: Option<PathBuf>,
}

/// Writes the session's log to a file, as it grows.
struct LogWriter {
    file: File,
    written: usize,
}

impl LogWriter {
    /// The commands that `session` already did are the program's own options.
    fn create(path: &Path, session: &ControlSession) -> Result<Self, String> {
        let file = File::create(path);
        let file = file.map_err(|e| format!("failed to create '{}': {e}", path.display()))?;
        let written = session.log().len();
        Ok(Self { file, written })
    }

    fn follow(&mut self, session: &ControlSession) -> Result<(), String> {
        for entry in &session.log()[self.written..] {
            let line = serde_json::to_string(entry).map_err(|e| e.to_string())?;
            writeln!(self.file, "{line}").map_err(|e| format!("the control log: {e}"))?;
        }
        self.written = session.log().len();
        Ok(())
    }
}

fn read_log(path: &Path) -> Result<VecDeque<LoggedCommand>, String> {
    let shown = path.display();
    let text = fs::read_to_string(path);
    let text = text.map_err(|e| format!("failed to read '{shown}': {e}"))?;
    let entry = |(i, line)| {
        LoggedCommand::from_json(line).map_err(|e| format!("'{shown}' line {}: {e}", i + 1))
    };
    let lines = text.lines().enumerate();
    lines
        .filter(|(_, l)| !l.trim().is_empty())
        .map(entry)
        .collect()
}

enum FeedMsg {
    Bytes(Vec<u8>),
    Eof,
    Err(String),
}

/// Held by a control connection from taking a request to having written its answer, so that the
/// run does not exit on `stop` before the agent has heard back.
type Undelivered = Arc<()>;

fn wait_delivered(undelivered: &Undelivered) {
    let start = Instant::now();
    while Arc::strong_count(undelivered) > 1 && start.elapsed() < Duration::from_secs(1) {
        thread::sleep(Duration::from_millis(1));
    }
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

/// Answer JSON-lines requests until the peer closes.
fn serve_stream<R: Read, W: Write>(
    reader: R,
    mut writer: W,
    tx: &mpsc::Sender<CtrlMsg>,
    undelivered: &Weak<()>,
) {
    let mut buf = BufReader::new(reader);
    let mut line = String::new();
    loop {
        line.clear();
        if matches!(buf.read_line(&mut line), Ok(0) | Err(_)) {
            return;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // A web page that posts to this port; the commands would be the body of its request.
        if trimmed.contains(" HTTP/1.") && !trimmed.starts_with('{') {
            return;
        }
        let Some(_until_written) = undelivered.upgrade() else {
            return;
        };
        let (rtx, rrx) = mpsc::sync_channel::<Vec<String>>(1);
        let request = CtrlMsg::Request {
            line: trimmed.to_string(),
            reply: rtx,
        };
        if tx.send(request).is_err() {
            return;
        }
        let Ok(lines) = rrx.recv() else {
            return;
        };
        // One write: an answer in pieces waits for the peer's delayed acknowledgement (40 ms).
        let answer: String = lines.into_iter().flat_map(|l| [l, "\n".into()]).collect();
        if writer
            .write_all(answer.as_bytes())
            .and_then(|()| writer.flush())
            .is_err()
        {
            return;
        }
    }
}

fn spawn_control_server(
    endpoint: &ControlEndpoint,
    undelivered: Weak<()>,
) -> Result<(mpsc::Receiver<CtrlMsg>, SocketCleanup), String> {
    let (tx, rx) = mpsc::channel::<CtrlMsg>();
    match endpoint {
        ControlEndpoint::Stdio => {
            thread::spawn(move || {
                serve_stream(io::stdin().lock(), io::stdout(), &tx, &undelivered);
                let _ = tx.send(CtrlMsg::StdioEof);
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
                    let _ = conn.set_nodelay(true);
                    let Ok(writer) = conn.try_clone() else {
                        continue;
                    };
                    let (tx, undelivered) = (tx.clone(), undelivered.clone());
                    thread::spawn(move || serve_stream(conn, writer, &tx, &undelivered));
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
                    let (tx, undelivered) = (tx.clone(), undelivered.clone());
                    thread::spawn(move || serve_stream(conn, writer, &tx, &undelivered));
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
    let mut live = LiveSim::new(Network::from_spec(&spec)?)?;
    if let Some((dir, fmt)) = stream {
        live.stream_to(dir, fmt)?;
    }
    let captured_ports = capture.map(|c| capture_ports(&mut live, c)).transpose()?;
    let mut session = ControlSession::new(live);
    session.set_speed(opts.speed)?;
    session.set_paused(opts.start_paused);
    let feed = opts.feed_in.zip(opts.feed_config);
    let feed = feed.map(|(path, config)| start_feed(&mut session, path, config));
    let feed = feed.transpose()?;
    let feed_out = opts.feed_out.as_deref().map(open_feed_writer);
    let feed_out = feed_out.transpose()?;
    let replay = opts.replay.as_deref().map(read_log).transpose()?;
    let log = opts.control_log.as_deref();
    let log = log.map(|path| LogWriter::create(path, &session));
    let log = log.transpose()?;
    let undelivered = Undelivered::default();
    let control = opts.control.as_ref();
    let control = control.map(|at| spawn_control_server(at, Arc::downgrade(&undelivered)));
    let (control, _cleanup) = control.transpose()?.unzip();

    let mut runner = Runner {
        pace: Pace::new(&session)?,
        session,
        control,
        stdin_closed: false,
        feed_done: feed.is_none(),
        feed,
        feed_out,
        log,
        replay: replay.unwrap_or_default(),
    };
    runner.run()?;
    runner.end(&undelivered)?;

    let mut live = runner.session.into_live();
    let summary = live.finish()?;
    let captured = captured_ports.map(|ports| {
        let records = live.finish_capture();
        let records = records.map_err(|e| format!("packet capture failed: {e}"))?;
        Ok::<_, String>(CaptureResult { ports, records })
    });
    let captured = captured.transpose()?;
    let (_, sim, _) = live.into_parts();
    Ok((summary, sim.obs, captured))
}

fn warn_of_late_packets(session: &ControlSession) {
    let Some(feeder) = session.feeder() else {
        return;
    };
    let late = feeder.stats().out_of_order_clamped;
    if late > 0 {
        let window_ms = feeder.config().reorder_window_ns as f64 * 1e-6;
        eprintln!(
            "warning: {late} packets of the feed were more than {window_ms} ms out of order and \
             were moved to a later time; `--feed-reorder-ms` sets how long to wait for them"
        );
    }
}

/// Starts the capture. Returns the ports that it is at.
fn capture_ports(live: &mut LiveSim, capture: CaptureRequest) -> Result<Vec<String>, String> {
    let ports = live.capture_ports(&capture.ports, capture.sink);
    if !ports.is_empty() {
        return Ok(ports);
    }
    let all = live.sim().capture_paths();
    let shown: Vec<&str> = all.iter().take(4).map(String::as_str).collect();
    Err(format!(
        "no port matches the capture globs (ports are named like {}{})",
        shown.join(", "),
        if all.len() > 4 { ", ..." } else { "" }
    ))
}

/// Sends a command of the tool itself.
fn command(session: &mut ControlSession, actor: &str, cmd: ControlCommand) -> Result<(), String> {
    let response = session.handle(ControlRequest {
        v: CONTROL_PROTOCOL_VERSION,
        id: String::new(),
        actor: Some(actor.into()),
        cmd,
    });
    match response.error {
        _ if response.ok => Ok(()),
        Some(e) => Err(e.message),
        None => Err("the simulator refused a command".into()),
    }
}

fn start_feed(
    session: &mut ControlSession,
    path: PathBuf,
    config: FeedConfig,
) -> Result<mpsc::Receiver<FeedMsg>, String> {
    command(session, "cli", ControlCommand::FeedConfigure { config })?;
    spawn_feed_reader(path)
}

/// How far the simulation may go at one time, so that a command does not wait long.
const STEP_NS: u64 = 1_000_000;
/// How long to wait for something to happen.
const POLL: Duration = Duration::from_millis(2);

/// Simulation time against the time on the wall.
struct Pace {
    start: Instant,
    pacer: SpeedPacer,
    was_paused: bool,
    speed: f64,
    sim_ns: u64,
}

impl Pace {
    fn new(session: &ControlSession) -> Result<Self, String> {
        let sim_ns = session.live().sim().now_ns();
        Ok(Self {
            start: Instant::now(),
            pacer: SpeedPacer::new(session.speed(), 0, sim_ns)?,
            was_paused: session.paused(),
            speed: session.speed(),
            sim_ns,
        })
    }

    fn wall_ns(&self) -> u64 {
        self.start.elapsed().as_nanos().min(u64::MAX as u128) as u64
    }

    /// Starts to count again after a pause, a new speed or a restart (time went back).
    fn follow(&mut self, session: &ControlSession) -> Result<(), String> {
        let sim_ns = session.live().sim().now_ns();
        let goes_on = self.was_paused && !session.paused();
        if goes_on || session.speed() != self.speed || sim_ns < self.sim_ns {
            let wall_ns = self.wall_ns();
            self.pacer.set_speed(session.speed(), wall_ns, sim_ns)?;
        }
        (self.was_paused, self.speed) = (session.paused(), session.speed());
        self.sim_ns = sim_ns;
        Ok(())
    }
}

/// A simulation that is fed, paced and controlled while it runs.
struct Runner {
    session: ControlSession,
    pace: Pace,
    control: Option<mpsc::Receiver<CtrlMsg>>,
    /// Nobody can send a command any more.
    stdin_closed: bool,
    feed: Option<mpsc::Receiver<FeedMsg>>,
    feed_done: bool,
    feed_out: Option<Box<dyn Write>>,
    log: Option<LogWriter>,
    /// The commands of an earlier run that are still to come.
    replay: VecDeque<LoggedCommand>,
}

impl Runner {
    fn run(&mut self) -> Result<(), String> {
        loop {
            // First, so that a paused simulation answers too.
            while let Some(Ok(message)) = self.control.as_ref().map(|rx| rx.try_recv()) {
                self.answer(message);
            }
            self.replay_what_is_due()?;
            self.write_log()?;
            self.pace.follow(&self.session)?;
            self.read_feed()?;
            let end_ns = (self.session.live().sim().duration_s() * 1e9).round() as u64;
            let feeder = self.session.feeder();
            let horizon_ns = feeder.map_or(u64::MAX, |f| f.sim_horizon_ns());
            // Not past the next command to replay.
            let next_ns = self.replay.front().map_or(u64::MAX, |c| c.at_ns);
            let has_moved = self.advance(horizon_ns.min(next_ns), end_ns)?;
            self.write_feed(false)?;
            let is_replaying = self.now_ns() >= next_ns;
            let is_at_end = !self.session.paused() && self.now_ns() >= end_ns && !is_replaying;
            if self.session.finished() || self.stdin_closed || is_at_end {
                return Ok(());
            }
            if !has_moved && !is_replaying {
                self.wait(horizon_ns)?;
            }
        }
    }

    /// After the last step: the end of the log and of the outgoing feed.
    fn end(&mut self, undelivered: &Undelivered) -> Result<(), String> {
        if let Some(next) = self.replay.front() {
            let at_s = next.at_ns as f64 * 1e-9;
            let left = self.replay.len();
            return Err(format!(
                "the run ended before {left} commands of the log, the next at {at_s} s: \
                 use the model and the options that the log is from"
            ));
        }
        wait_delivered(undelivered);
        if self.stdin_closed && self.session.paused() && !self.session.finished() {
            // Nobody can go on with the run: it ends here.
            command(&mut self.session, "runner", ControlCommand::Stop)?;
        }
        self.write_log()?;
        self.write_feed(true)?;
        warn_of_late_packets(&self.session);
        Ok(())
    }

    fn replay_what_is_due(&mut self) -> Result<(), String> {
        while self
            .replay
            .front()
            .is_some_and(|c| c.at_ns <= self.now_ns())
        {
            let Some(LoggedCommand { at_ns, request }) = self.replay.pop_front() else {
                break;
            };
            if let Some(e) = self.session.handle(request).error {
                let at_s = at_ns as f64 * 1e-9;
                return Err(format!(
                    "the command at {at_s} s cannot be replayed: {}",
                    e.message
                ));
            }
        }
        Ok(())
    }

    fn write_log(&mut self) -> Result<(), String> {
        let log = self.log.as_mut();
        log.map_or(Ok(()), |log| log.follow(&self.session))
    }

    fn now_ns(&self) -> u64 {
        self.session.live().sim().now_ns()
    }

    fn answer(&mut self, message: CtrlMsg) {
        let (line, reply) = match message {
            CtrlMsg::Request { line, reply } => (line, reply),
            CtrlMsg::StdioEof => {
                self.stdin_closed = true;
                return;
            }
        };
        let mut lines = vec![self.session.handle_json(&line)];
        let events = self.session.drain_events();
        lines.extend(events.iter().filter_map(|e| serde_json::to_string(e).ok()));
        let _ = reply.send(lines);
    }

    /// Takes what has arrived, while the feeder has room. When it has none, the channel fills
    /// up and the sender waits: no frame is dropped.
    fn read_feed(&mut self) -> Result<(), String> {
        loop {
            let feeder = self.session.feeder();
            let has_room = feeder.is_none_or(|f| f.can_accept(64 * 1024, 1024));
            let Some(rx) = self.feed.as_ref().filter(|_| has_room) else {
                return Ok(());
            };
            match rx.try_recv() {
                Ok(FeedMsg::Bytes(bytes)) => {
                    self.session.push_feed_bytes(&bytes)?;
                }
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Ok(end) => return self.end_feed(Some(end)),
                Err(mpsc::TryRecvError::Disconnected) => return self.end_feed(None),
            }
        }
    }

    fn end_feed(&mut self, message: Option<FeedMsg>) -> Result<(), String> {
        if let Some(FeedMsg::Err(e)) = message {
            return Err(format!("PCAPNG feed read error: {e}"));
        }
        self.session.mark_feed_eof();
        self.feed_done = true;
        Ok(())
    }

    /// Simulates the next piece of time. Returns whether there was one.
    fn advance(&mut self, horizon_ns: u64, end_ns: u64) -> Result<bool, String> {
        if self.session.paused() || self.session.finished() {
            return Ok(false);
        }
        let (now, wall) = (self.now_ns(), self.pace.wall_ns());
        let target = self.pace.pacer.target_sim_ns(wall, horizon_ns, end_ns);
        if target <= now {
            return Ok(false);
        }
        let until_ns = now.saturating_add(STEP_NS).min(target);
        let step = ControlCommand::Step {
            dt_s: None,
            until_s: Some(until_ns as f64 * 1e-9),
        };
        command(&mut self.session, "runner", step)?;
        Ok(true)
    }

    /// Writes the frames that go out of the simulation (gPTP, credits).
    fn write_feed(&mut self, is_last: bool) -> Result<(), String> {
        let Some(out) = &mut self.feed_out else {
            return Ok(());
        };
        let bytes = self.session.poll_feed_tx(is_last);
        if bytes.is_empty() {
            return Ok(());
        }
        let written = out.write_all(&bytes).and_then(|()| out.flush());
        written.map_err(|e| e.to_string())
    }

    /// Waits for a command, for more of the feed, or until it is time for the next step.
    fn wait(&mut self, horizon_ns: u64) -> Result<(), String> {
        let now = self.now_ns();
        let is_paced = !self.session.paused() && self.session.speed() > 0.0;
        let time = match is_paced && horizon_ns > now {
            true => {
                let next = now.saturating_add(STEP_NS).min(horizon_ns);
                let pacer = &self.pace.pacer;
                Duration::from_nanos(pacer.sleep_ns_until(self.pace.wall_ns(), next)).min(POLL)
            }
            false => POLL,
        };
        if let Some(rx) = &self.control {
            if let Ok(message) = rx.recv_timeout(time) {
                self.answer(message);
            }
            return Ok(());
        }
        let Some(rx) = self.feed.as_ref().filter(|_| !self.feed_done) else {
            thread::sleep(time);
            return Ok(());
        };
        match rx.recv_timeout(time) {
            Ok(FeedMsg::Bytes(bytes)) => self.session.push_feed_bytes(&bytes).map(|_| ()),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(()),
            Ok(end) => self.end_feed(Some(end)),
            Err(mpsc::RecvTimeoutError::Disconnected) => self.end_feed(None),
        }
    }
}
