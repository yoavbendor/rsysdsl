//! Versioned JSON control and orchestration session for AI agents and UI clients.
//!
//! Works identically over native transports (stdin/Unix socket/TCP) and inside `wasm32` Web
//! Workers: pure `std` + `serde` + `serde_json` with no OS-only APIs.

use crate::net::Seconds;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::capture::{RingCaptureHandle, RingCaptureSink};
use crate::check;
use crate::feed::{FeedConfig, FeedStats, PcapNgFeeder};
use crate::net::{codegen, DeviceMut, Egress, Network};
use crate::sim::live::{copy_live_fields, first_structural_difference};
use crate::sim::LiveSim;
use crate::spec::NetSpec;

/// Wire version of [`ControlRequest`] and [`ControlResponse`].
pub const CONTROL_PROTOCOL_VERSION: u32 = 1;

const DEFAULT_CAPTURE_MAX_BYTES: usize = 32 * 1024 * 1024;
const DEFAULT_CAPTURE_MAX_RECORDS: usize = 200_000;

/// How [`ControlCommand::Patch`] and [`ControlCommand::SetSpec`] treat structural changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyMode {
    #[default]
    LiveOnly,
    RestartIfNeeded,
    Restart,
}

/// Patch operation kind (JSON Pointer or named dotted path).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchKind {
    Set,
    Replace,
    Add,
    Remove,
}

/// One mutation inside [`ControlCommand::Patch`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatchOp {
    pub op: PatchKind,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

/// Event stream topics that a client may subscribe to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionTopic {
    Buckets,
    Changes,
    Verdicts,
    FeedStats,
    SimRestarted,
}

/// Request envelope sent by an AI agent, CLI tool, or browser UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlRequest {
    pub v: u32,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(flatten)]
    pub cmd: ControlCommand,
}

/// Read a large value by way of a JSON value. Inside a tagged or flattened type, serde would
/// otherwise compile one more reader for every type in it: 0.35 MiB for a network.
fn from_json_value<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}

/// Supported control commands (`op`-tagged JSON).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ControlCommand {
    Hello,
    GetSchema,
    GetSpec,
    GetState,
    CheckNetwork,
    ExportRust {
        #[serde(default)]
        fn_name: Option<String>,
        #[serde(default)]
        source: Option<String>,
    },
    /// The network as it is now, as SysML.
    ExportSysml,
    Patch {
        ops: Vec<PatchOp>,
        #[serde(default)]
        apply_mode: ApplyMode,
        #[serde(default)]
        dry_run: bool,
        #[serde(default)]
        expected_revision: Option<u64>,
    },
    SetSpec {
        #[serde(deserialize_with = "from_json_value")]
        spec: Box<NetSpec>,
        #[serde(default)]
        apply_mode: ApplyMode,
        #[serde(default)]
        dry_run: bool,
        #[serde(default)]
        expected_revision: Option<u64>,
    },
    SelectBoard {
        board: u32,
    },
    SetMulticastLoad {
        #[serde(default)]
        talker: Option<String>,
        multiplier: f64,
    },
    Reset,
    Pause,
    Resume,
    SetSpeed {
        speed: f64,
    },
    Step {
        #[serde(default)]
        dt_s: Option<f64>,
        #[serde(default)]
        until_s: Option<f64>,
    },
    Stop,
    Finish,
    #[serde(rename = "feed.configure")]
    FeedConfigure {
        config: FeedConfig,
    },
    #[serde(rename = "feed.status")]
    FeedStatus,
    #[serde(rename = "capture.start")]
    CaptureStart {
        ports: Vec<String>,
        #[serde(default)]
        max_bytes: Option<usize>,
        #[serde(default)]
        max_records: Option<usize>,
    },
    #[serde(rename = "capture.stop")]
    CaptureStop,
    #[serde(rename = "capture.snapshot")]
    CaptureSnapshot {
        #[serde(default)]
        ports: Option<Vec<String>>,
        #[serde(default)]
        start_ns: Option<u64>,
        #[serde(default)]
        end_ns: Option<u64>,
    },
    /// The commands that changed the run, each with its simulation time.
    GetLog,
    Subscribe {
        topics: Vec<SubscriptionTopic>,
    },
    Unsubscribe {
        topics: Vec<SubscriptionTopic>,
    },
}

impl ControlCommand {
    /// Whether the run, or what is captured of it, goes on differently after this. A pause, a
    /// speed or a step only changes when the computer calculates it.
    fn changes_the_run(&self) -> bool {
        match self {
            Self::Patch { dry_run, .. } | Self::SetSpec { dry_run, .. } => !dry_run,
            Self::SelectBoard { .. }
            | Self::SetMulticastLoad { .. }
            | Self::Reset
            | Self::Stop
            | Self::Finish
            | Self::FeedConfigure { .. }
            | Self::CaptureStart { .. }
            | Self::CaptureStop => true,
            _ => false,
        }
    }
}

/// A command that changed the run, and when in simulation time: enough to do the same again.
#[derive(Debug, Clone, Serialize)]
pub struct LoggedCommand {
    /// Everything up to and with this time was simulated before the command.
    pub at_ns: u64,
    pub request: ControlRequest,
}

impl LoggedCommand {
    /// Read a line of a log.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let entry: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let at_ns = entry["at_ns"].as_u64().ok_or("`at_ns` is missing")?;
        let request = ControlRequest::from_json(&entry["request"].to_string());
        let request = request.map_err(|e| e.to_string())?;
        Ok(Self { at_ns, request })
    }
}

/// Structured error returned on failed [`ControlResponse`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

/// Correlated response envelope for every [`ControlRequest`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlResponse {
    pub v: u32,
    pub id: String,
    pub ok: bool,
    pub revision: u64,
    pub now_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ControlError>,
}

impl ControlRequest {
    /// Read a request. Call this, not `serde_json::from_str`: that compiles the reader of every
    /// network type once more into the calling crate, half a MiB of the live page.
    pub fn from_json(text: &str) -> serde_json::Result<Self> {
        serde_json::from_str(text)
    }
}

impl ControlResponse {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Asynchronous notifications pushed to subscribed clients.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ControlEvent {
    Change {
        t_s: f64,
        actor: String,
        summary: String,
    },
    SimRestarted {
        revision: u64,
        laws_preserved: bool,
        reason: String,
    },
    FeedStats {
        stats: FeedStats,
    },
    Verdicts {
        summary: Value,
    },
}

type BoardLoader = Box<dyn Fn(u32) -> Result<Network, String>>;

struct CaptureState {
    ports: Vec<String>,
    max_bytes: usize,
    max_records: usize,
    handle: RingCaptureHandle,
}

/// Stateful controller owning a [`LiveSim`], optional [`PcapNgFeeder`], and ring capture.
pub struct ControlSession {
    live: LiveSim,
    initial_model: Network,
    revision: u64,
    paused: bool,
    speed: f64,
    finished: bool,
    board_loader: Option<BoardLoader>,
    current_board: Option<u32>,
    board_count: u32,
    feeder: Option<PcapNgFeeder>,
    capture: Option<CaptureState>,
    subscriptions: BTreeSet<SubscriptionTopic>,
    events: Vec<ControlEvent>,
    log: Vec<LoggedCommand>,
}

impl ControlSession {
    pub fn new(live: LiveSim) -> Self {
        let initial_model = live.model().clone();
        Self {
            live,
            initial_model,
            revision: 0,
            paused: false,
            speed: 1.0,
            finished: false,
            board_loader: None,
            current_board: None,
            board_count: 0,
            feeder: None,
            capture: None,
            subscriptions: BTreeSet::new(),
            events: Vec::new(),
            log: Vec::new(),
        }
    }

    /// Attach a board loader so [`ControlCommand::SelectBoard`] and [`ControlCommand::Reset`]
    /// can instantiate compiled-in models (e.g. `examples/network_live`).
    pub fn with_board_loader(
        mut self,
        loader: BoardLoader,
        initial_board: u32,
        board_count: u32,
    ) -> Self {
        self.board_loader = Some(loader);
        self.current_board = Some(initial_board);
        self.board_count = board_count;
        self
    }

    pub fn live(&self) -> &LiveSim {
        &self.live
    }

    pub fn live_mut(&mut self) -> &mut LiveSim {
        &mut self.live
    }

    /// Consume the control session and return its underlying [`LiveSim`].
    pub fn into_live(self) -> LiveSim {
        self.live
    }

    /// Set the paused state directly (used by hosts starting in `--start-paused` mode).
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Set the replay speed multiplier (`0.0` = as fast as possible).
    pub fn set_speed(&mut self, speed: f64) -> Result<(), String> {
        if !speed.is_finite() || speed < 0.0 {
            return Err(format!("speed must be finite and >= 0, got {speed}"));
        }
        self.speed = speed;
        Ok(())
    }

    pub fn feeder(&self) -> Option<&PcapNgFeeder> {
        self.feeder.as_ref()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }

    pub fn finished(&self) -> bool {
        self.finished
    }

    pub fn subscriptions(&self) -> &BTreeSet<SubscriptionTopic> {
        &self.subscriptions
    }

    /// The commands that changed the run until now.
    pub fn log(&self) -> &[LoggedCommand] {
        &self.log
    }

    pub fn drain_events(&mut self) -> Vec<ControlEvent> {
        std::mem::take(&mut self.events)
    }

    /// Push incoming PCAPNG stream bytes into the active feeder.
    pub fn push_feed_bytes(&mut self, chunk: &[u8]) -> Result<usize, String> {
        let feeder = self
            .feeder
            .as_mut()
            .ok_or_else(|| "no PCAPNG feeder is configured".to_string())?;
        let n = feeder.push_bytes(chunk)?;
        if self.subscriptions.contains(&SubscriptionTopic::FeedStats) {
            self.events.push(ControlEvent::FeedStats {
                stats: feeder.stats(),
            });
        }
        Ok(n)
    }

    /// Signal EOF on the active PCAPNG feeder so the simulation horizon unlocks.
    pub fn mark_feed_eof(&mut self) {
        if let Some(feeder) = self.feeder.as_mut() {
            feeder.mark_eof();
            if self.subscriptions.contains(&SubscriptionTopic::FeedStats) {
                self.events.push(ControlEvent::FeedStats {
                    stats: feeder.stats(),
                });
            }
        }
    }

    /// Drain queued external PCAPNG frames up to `up_to_ns` into the live simulator.
    pub fn drain_feed_into(&mut self, up_to_ns: u64) -> Result<usize, String> {
        let Some(feeder) = self.feeder.as_mut() else {
            return Ok(0);
        };
        feeder.drain_into(&mut self.live, up_to_ns)
    }

    /// Serialize outbound gPTP frames and credit blocks from the active feeder.
    pub fn poll_feed_tx(&mut self, force_credit: bool) -> Vec<u8> {
        self.poll_feed_tx_with_speed(self.speed, force_credit)
    }

    /// Serialize outbound gPTP frames and credit blocks with an explicit replay speed.
    pub fn poll_feed_tx_with_speed(&mut self, speed: f64, force_credit: bool) -> Vec<u8> {
        let Some(feeder) = self.feeder.as_mut() else {
            return Vec::new();
        };
        feeder.poll_tx_bytes(&self.live, speed, force_credit)
    }

    /// Encode retained ring-capture frames as PCAPNG bytes.
    pub fn snapshot_capture_bytes(
        &self,
        ports: Option<&[String]>,
        start_ns: Option<u64>,
        end_ns: Option<u64>,
    ) -> Result<Vec<u8>, String> {
        let cap = self
            .capture
            .as_ref()
            .ok_or_else(|| "no ring capture is active".to_string())?;
        cap.handle.snapshot_pcapng(ports, start_ns, end_ns)
    }

    /// Parse a JSON [`ControlRequest`], execute it, and return the serialized [`ControlResponse`].
    pub fn handle_json(&mut self, json_text: &str) -> String {
        let response = match ControlRequest::from_json(json_text) {
            Ok(request) => self.handle(request),
            Err(e) => self.unreadable(&e),
        };
        response.to_json()
    }

    /// The answer to a text that is no [`ControlRequest`].
    pub fn unreadable(&self, e: &serde_json::Error) -> ControlResponse {
        ControlResponse {
            v: CONTROL_PROTOCOL_VERSION,
            id: String::new(),
            ok: false,
            revision: self.revision,
            now_s: self.live.now_s(),
            result: None,
            error: Some(err("invalid_request", e.to_string())),
        }
    }

    /// Dispatch a typed [`ControlRequest`] and return a correlated [`ControlResponse`].
    pub fn handle(&mut self, req: ControlRequest) -> ControlResponse {
        if req.v != CONTROL_PROTOCOL_VERSION {
            return self.err_resp(
                req.id,
                "unsupported_version",
                format!(
                    "expected control protocol version {CONTROL_PROTOCOL_VERSION}, got {}",
                    req.v
                ),
                None,
            );
        }
        let logged = req.cmd.changes_the_run().then(|| LoggedCommand {
            at_ns: self.live.sim().now_ns(),
            request: req.clone(),
        });
        let actor = req.actor.unwrap_or_else(|| "client".into());
        let outcome = self.dispatch(req.cmd, &actor);
        self.log.extend(logged.filter(|_| outcome.is_ok()));
        match outcome {
            Ok(val) => ControlResponse {
                v: CONTROL_PROTOCOL_VERSION,
                id: req.id,
                ok: true,
                revision: self.revision,
                now_s: self.live.now_s(),
                result: Some(val),
                error: None,
            },
            Err(err) => self.err_resp(req.id, &err.code, err.message, err.detail),
        }
    }

    fn err_resp(
        &self,
        id: String,
        code: &str,
        message: String,
        detail: Option<Value>,
    ) -> ControlResponse {
        ControlResponse {
            v: CONTROL_PROTOCOL_VERSION,
            id,
            ok: false,
            revision: self.revision,
            now_s: self.live.now_s(),
            result: None,
            error: Some(ControlError {
                code: code.to_string(),
                message,
                detail,
            }),
        }
    }

    fn emit_change(&mut self, actor: &str, summary: String) {
        let t_s = self.live.now_s();
        if self.subscriptions.contains(&SubscriptionTopic::Changes) {
            self.events.push(ControlEvent::Change {
                t_s,
                actor: actor.to_string(),
                summary,
            });
        }
    }

    fn dispatch(&mut self, cmd: ControlCommand, actor: &str) -> Result<Value, ControlError> {
        match cmd {
            ControlCommand::Hello => Ok(self.cmd_hello()),
            ControlCommand::GetSchema => Ok(self.cmd_get_schema()),
            ControlCommand::GetSpec => serde_json::to_value(&self.live.sim().spec)
                .map_err(|e| err("internal", e.to_string())),
            ControlCommand::GetState => Ok(self.cmd_get_state()),
            ControlCommand::CheckNetwork => Ok(self.cmd_check_network()),
            ControlCommand::ExportRust { fn_name, source } => {
                let name =
                    fn_name.unwrap_or_else(|| codegen::fn_name_for(&self.live.sim().spec.system));
                let src = source.unwrap_or_else(|| "control-session".into());
                let imported = Network::from_spec(&self.live.sim().spec)
                    .map_err(|e| err("export_failed", e))?;
                let code = codegen::rust_source(&imported, &name, &src)
                    .map_err(|e| err("export_failed", e))?;
                Ok(json!({ "fn_name": name, "source": code }))
            }
            ControlCommand::ExportSysml => {
                let text = Network::from_spec(&self.live.sim().spec)
                    .and_then(|n| n.to_sysml())
                    .map_err(|e| err("export_failed", e))?;
                Ok(json!({ "source": text }))
            }
            ControlCommand::Patch {
                ops,
                apply_mode,
                dry_run,
                expected_revision,
            } => self.cmd_patch(ops, apply_mode, dry_run, expected_revision, actor),
            ControlCommand::SetSpec {
                spec,
                apply_mode,
                dry_run,
                expected_revision,
            } => self.cmd_apply_spec(*spec, apply_mode, dry_run, expected_revision, actor),
            ControlCommand::SelectBoard { board } => self.cmd_select_board(board, actor),
            ControlCommand::SetMulticastLoad { talker, multiplier } => {
                self.cmd_set_multicast_load(talker, multiplier, actor)
            }
            ControlCommand::Reset => self.cmd_reset(actor),
            ControlCommand::Pause => Ok(self.cmd_pause(true, actor)),
            ControlCommand::Resume => Ok(self.cmd_pause(false, actor)),
            ControlCommand::SetSpeed { speed } => {
                if !speed.is_finite() || speed < 0.0 {
                    return Err(err(
                        "invalid_argument",
                        format!("speed must be finite and >= 0, got {speed}"),
                    ));
                }
                self.speed = speed;
                self.emit_change(actor, format!("speed = {speed}"));
                Ok(json!({ "speed": speed }))
            }
            ControlCommand::Step { dt_s, until_s } => self.cmd_step(dt_s, until_s),
            ControlCommand::Stop => {
                let summary = self.live.stop().map_err(|e| err("sim_error", e))?;
                self.finished = true;
                let val =
                    serde_json::to_value(&summary).map_err(|e| err("internal", e.to_string()))?;
                if self.subscriptions.contains(&SubscriptionTopic::Verdicts) {
                    self.events.push(ControlEvent::Verdicts {
                        summary: val.clone(),
                    });
                }
                Ok(val)
            }
            ControlCommand::Finish => {
                let summary = self.live.finish().map_err(|e| err("sim_error", e))?;
                self.finished = true;
                let val =
                    serde_json::to_value(&summary).map_err(|e| err("internal", e.to_string()))?;
                if self.subscriptions.contains(&SubscriptionTopic::Verdicts) {
                    self.events.push(ControlEvent::Verdicts {
                        summary: val.clone(),
                    });
                }
                Ok(val)
            }
            ControlCommand::FeedConfigure { config } => self.cmd_feed_configure(config, actor),
            ControlCommand::GetLog => Ok(json!({ "log": self.log })),
            ControlCommand::FeedStatus => Ok(match &self.feeder {
                Some(f) => json!({ "active": true, "stats": f.stats() }),
                None => json!({ "active": false, "stats": Value::Null }),
            }),
            ControlCommand::CaptureStart {
                ports,
                max_bytes,
                max_records,
            } => self.cmd_capture_start(ports, max_bytes, max_records, actor),
            ControlCommand::CaptureStop => {
                self.capture = None;
                let _ = self.live.finish_capture();
                self.emit_change(actor, "capture stopped".into());
                Ok(json!({ "active": false }))
            }
            ControlCommand::CaptureSnapshot {
                ports,
                start_ns,
                end_ns,
            } => {
                let bytes = self
                    .snapshot_capture_bytes(ports.as_deref(), start_ns, end_ns)
                    .map_err(|e| err("capture_error", e))?;
                Ok(json!({
                    "bytes_len": bytes.len(),
                    "pcapng_base64": encode_base64(&bytes),
                }))
            }
            ControlCommand::Subscribe { topics } => {
                self.subscriptions.extend(topics);
                Ok(json!({ "topics": self.subscriptions }))
            }
            ControlCommand::Unsubscribe { topics } => {
                for t in topics {
                    self.subscriptions.remove(&t);
                }
                Ok(json!({ "topics": self.subscriptions }))
            }
        }
    }

    fn cmd_hello(&self) -> Value {
        json!({
            "protocol_version": CONTROL_PROTOCOL_VERSION,
            "system": self.live.sim().spec.system,
            "capabilities": [
                "get_schema",
                "get_spec",
                "get_state",
                "check_network",
                "export_rust",
                "export_sysml",
                "patch",
                "set_spec",
                "select_board",
                "set_multicast_load",
                "reset",
                "pause",
                "resume",
                "set_speed",
                "step",
                "stop",
                "finish",
                "feed.configure",
                "feed.status",
                "capture.start",
                "capture.stop",
                "capture.snapshot",
                "get_log",
                "subscribe",
                "unsubscribe",
            ],
            "board": self.current_board,
            "board_count": self.board_count,
            "revision": self.revision,
        })
    }

    fn cmd_get_state(&self) -> Value {
        let sim = self.live.sim();
        let mcast_sources: Vec<Value> = self
            .live
            .multicast_sources()
            .into_iter()
            .map(|(node, name, rate_bps)| json!({ "node": node, "name": name, "rate_bps": rate_bps }))
            .collect();
        let clocks: Vec<Value> = (0..sim.spec.domains().count())
            .filter_map(|dom| {
                self.live
                    .domain_gm_sync_info(dom)
                    .map(|(gm_tai_ns, gm_rate_ratio)| {
                        json!({
                            "domain": dom,
                            "name": sim.spec.domain(dom).name,
                            "gm_tai_ns": gm_tai_ns,
                            "gm_rate_ratio": gm_rate_ratio,
                        })
                    })
            })
            .collect();
        let changes: Vec<Value> = self
            .live
            .changes
            .iter()
            .map(|(t, s)| json!({ "t_s": t, "summary": s }))
            .collect();
        json!({
            "system": sim.spec.system,
            "now_s": self.live.now_s(),
            "duration_s": sim.duration_s(),
            "paused": self.paused,
            "speed": self.speed,
            "finished": self.finished,
            "revision": self.revision,
            "multicast_sources": mcast_sources,
            "clocks": clocks,
            "feed": self.feeder.as_ref().map(PcapNgFeeder::stats),
            "capture": self.capture.as_ref().map(|c| c.handle.stats()),
            "changes": changes,
        })
    }

    fn cmd_check_network(&self) -> Value {
        let (findings, bounds) = self.live.check_network();
        let errors = findings.iter().filter(|f| f.is_error()).count();
        json!({ "errors": errors, "findings": findings, "bounds": bounds })
    }

    /// Refuse a change made for another revision of the network than the one that runs.
    fn expect_revision(&self, expected: Option<u64>) -> Result<(), ControlError> {
        match expected {
            Some(expected) if expected != self.revision => Err(err_detail(
                "revision_mismatch",
                format!(
                    "expected revision {expected}, current revision is {}",
                    self.revision
                ),
                json!({ "expected": expected, "current": self.revision }),
            )),
            _ => Ok(()),
        }
    }

    fn cmd_patch(
        &mut self,
        ops: Vec<PatchOp>,
        apply_mode: ApplyMode,
        dry_run: bool,
        expected_revision: Option<u64>,
        actor: &str,
    ) -> Result<Value, ControlError> {
        self.expect_revision(expected_revision)?;
        let old_spec = &self.live.sim().spec;
        let mut doc = serde_json::to_value(old_spec).map_err(|e| err("internal", e.to_string()))?;
        for op in &ops {
            let pointer =
                resolve_patch_path(old_spec, &op.path).map_err(|e| err("invalid_path", e))?;
            apply_json_op(&mut doc, &pointer, op.op, op.value.clone())
                .map_err(|e| err("patch_failed", e))?;
        }
        let new_spec: NetSpec =
            serde_json::from_value(doc).map_err(|e| err("invalid_spec", e.to_string()))?;
        self.cmd_apply_spec(new_spec, apply_mode, dry_run, expected_revision, actor)
    }

    fn cmd_apply_spec(
        &mut self,
        mut new_spec: NetSpec,
        apply_mode: ApplyMode,
        dry_run: bool,
        expected_revision: Option<u64>,
        actor: &str,
    ) -> Result<Value, ControlError> {
        self.expect_revision(expected_revision)?;
        let old_spec = self.live.sim().spec.clone();
        // Keep endpoint port speeds synchronized if only link.speed_bps changed.
        if old_spec.links.len() == new_spec.links.len() {
            for (ol, nl) in old_spec.links.iter().zip(new_spec.links.iter()) {
                if ol.name == nl.name && ol.speed_bps != nl.speed_bps {
                    let (an, ap) = nl.a;
                    let (bn, bp) = nl.b;
                    if let Some(p) = new_spec.nodes.get_mut(an).and_then(|n| n.ports.get_mut(ap)) {
                        if p.link_speed_bps == old_spec.nodes[an].ports[ap].link_speed_bps {
                            p.link_speed_bps = nl.speed_bps;
                        }
                    }
                    if let Some(p) = new_spec.nodes.get_mut(bn).and_then(|n| n.ports.get_mut(bp)) {
                        if p.link_speed_bps == old_spec.nodes[bn].ports[bp].link_speed_bps {
                            p.link_speed_bps = nl.speed_bps;
                        }
                    }
                }
            }
        }
        let mut probe = new_spec.clone();
        copy_live_fields(&old_spec, &mut probe);
        let structural = probe != old_spec;
        let first_diff = structural.then(|| first_structural_difference(&old_spec, &probe));
        let (findings, _) = check::check_all(&new_spec);
        let errors = findings.iter().filter(|f| f.is_error()).count();

        if structural && apply_mode == ApplyMode::LiveOnly {
            let reason = first_diff.unwrap_or_else(|| "structural field".into());
            if dry_run {
                return Ok(json!({
                    "dry_run": true,
                    "structural": true,
                    "requires_restart": true,
                    "first_difference": reason,
                    "check_errors": errors,
                    "findings": findings,
                }));
            }
            return Err(err_detail(
                "structural_change_required",
                format!("{reason} cannot change during a live run"),
                json!({ "first_difference": reason }),
            ));
        }

        if !structural && apply_mode != ApplyMode::Restart {
            if dry_run {
                let mut probe_net = self.live.model().clone();
                apply_live_spec_to_network(&mut probe_net, &old_spec, &new_spec)
                    .map_err(|e| err("edit_failed", e))?;
                let probe_spec = probe_net.to_spec().map_err(|e| err("edit_failed", e))?;
                if probe_spec.sim.duration_s < Seconds(self.live.now_s()) {
                    return Err(err(
                        "edit_failed",
                        format!(
                            "sim.duration = {} s is before the time the run has reached ({} s)",
                            probe_spec.sim.duration_s,
                            self.live.now_s()
                        ),
                    ));
                }
                return Ok(json!({
                    "dry_run": true,
                    "structural": false,
                    "requires_restart": false,
                    "check_errors": errors,
                    "findings": findings,
                }));
            }
            let changed = self
                .live
                .edit(|net| apply_live_spec_to_network(net, &old_spec, &new_spec))
                .map_err(|e| err("edit_failed", e))?;
            self.revision += 1;
            for line in &changed {
                self.emit_change(actor, line.clone());
            }
            return Ok(json!({
                "applied": true,
                "restarted": false,
                "structural": false,
                "changes": changed,
                "check_errors": errors,
                "findings": findings,
            }));
        }

        // Structural edit or explicit Restart.
        let reason = first_diff.unwrap_or_else(|| "explicit restart".into());
        let new_net = Network::from_spec(&new_spec).map_err(|e| err("invalid_spec", e))?;
        let candidate = LiveSim::new(new_net).map_err(|e| err("sim_error", e))?;
        let laws_preserved = !self.live.model().nodes.iter().any(|n| n.part.has_laws());
        if dry_run {
            return Ok(json!({
                "dry_run": true,
                "structural": structural,
                "requires_restart": true,
                "first_difference": reason,
                "laws_preserved": laws_preserved,
                "check_errors": errors,
                "findings": findings,
            }));
        }
        self.replace_live(candidate, laws_preserved, reason, actor)?;
        Ok(json!({
            "applied": true,
            "restarted": true,
            "structural": structural,
            "laws_preserved": laws_preserved,
            "check_errors": errors,
            "findings": findings,
        }))
    }

    fn replace_live(
        &mut self,
        mut new_live: LiveSim,
        laws_preserved: bool,
        reason: String,
        actor: &str,
    ) -> Result<(), ControlError> {
        if let Some(feeder) = self.feeder.as_mut() {
            feeder
                .apply_port_modes(&mut new_live)
                .map_err(|e| err("feed_error", e))?;
            feeder.attach_ptp_egress(&mut new_live);
        }
        if let Some(cap) = self.capture.as_mut() {
            let (sink, handle) = RingCaptureSink::new(cap.max_bytes, cap.max_records);
            new_live.capture_ports(&cap.ports, Box::new(sink));
            cap.handle = handle;
        }
        self.live = new_live;
        self.finished = false;
        self.revision += 1;
        if self
            .subscriptions
            .contains(&SubscriptionTopic::SimRestarted)
        {
            self.events.push(ControlEvent::SimRestarted {
                revision: self.revision,
                laws_preserved,
                reason: reason.clone(),
            });
        }
        self.emit_change(actor, format!("restarted: {reason}"));
        Ok(())
    }

    fn cmd_select_board(&mut self, board: u32, actor: &str) -> Result<Value, ControlError> {
        let loader = self
            .board_loader
            .as_ref()
            .ok_or_else(|| err("unsupported", "no board loader is configured"))?;
        if board >= self.board_count {
            return Err(err(
                "invalid_argument",
                format!("unknown board {board} (count {})", self.board_count),
            ));
        }
        let net = loader(board).map_err(|e| err("board_error", e))?;
        let new_live = LiveSim::new(net.clone()).map_err(|e| err("sim_error", e))?;
        self.replace_live(new_live, true, format!("selected board {board}"), actor)?;
        self.initial_model = net;
        self.current_board = Some(board);
        Ok(json!({ "board": board, "system": self.live.sim().spec.system }))
    }

    fn cmd_pause(&mut self, paused: bool, actor: &str) -> Value {
        self.paused = paused;
        self.emit_change(actor, if paused { "paused" } else { "resumed" }.into());
        json!({ "paused": paused })
    }

    fn cmd_reset(&mut self, actor: &str) -> Result<Value, ControlError> {
        let net = match (&self.board_loader, self.current_board) {
            (Some(loader), Some(b)) => loader(b).map_err(|e| err("board_error", e))?,
            _ => self.initial_model.clone(),
        };
        let new_live = LiveSim::new(net).map_err(|e| err("sim_error", e))?;
        self.replace_live(new_live, true, "reset".into(), actor)?;
        Ok(json!({ "reset": true }))
    }

    fn cmd_set_multicast_load(
        &mut self,
        talker: Option<String>,
        multiplier: f64,
        actor: &str,
    ) -> Result<Value, ControlError> {
        let target = match talker.as_deref() {
            None => None,
            Some(name) => {
                if let Ok(ix) = name.parse::<usize>() {
                    Some(ix)
                } else {
                    let ix =
                        self.live.sim().spec.node_index(name).ok_or_else(|| {
                            err("invalid_argument", format!("unknown node `{name}`"))
                        })?;
                    Some(ix)
                }
            }
        };
        self.live
            .set_multicast_source_load(target, multiplier)
            .map_err(|e| err("invalid_argument", e))?;
        self.revision += 1;
        self.emit_change(
            actor,
            format!(
                "multicast load {:?} = {multiplier}",
                talker.as_deref().unwrap_or("all")
            ),
        );
        Ok(json!({ "talker": talker, "multiplier": multiplier }))
    }

    fn cmd_step(&mut self, dt_s: Option<f64>, until_s: Option<f64>) -> Result<Value, ControlError> {
        let now_s = self.live.now_s();
        let requested_s = match (dt_s, until_s) {
            (Some(dt), None) => {
                if !dt.is_finite() || dt < 0.0 {
                    return Err(err("invalid_argument", format!("invalid dt_s {dt}")));
                }
                now_s + dt
            }
            (None, Some(u)) => {
                if !u.is_finite() || u < now_s {
                    return Err(err(
                        "invalid_argument",
                        format!("until_s {u} is before now_s {now_s}"),
                    ));
                }
                u
            }
            (None, None) => now_s + 0.01,
            (Some(_), Some(_)) => {
                return Err(err(
                    "invalid_argument",
                    "specify either dt_s or until_s, not both",
                ));
            }
        };
        let requested_ns = (requested_s * 1e9).round() as u64;
        let clamped_ns = if let Some(feeder) = self.feeder.as_ref() {
            requested_ns.min(feeder.sim_horizon_ns())
        } else {
            requested_ns
        };
        let injected = if let Some(feeder) = self.feeder.as_mut() {
            feeder
                .drain_into(&mut self.live, clamped_ns)
                .map_err(|e| err("feed_error", e))?
        } else {
            0
        };
        let target_s = (clamped_ns as f64 * 1e-9).min(self.live.sim().duration_s());
        self.live
            .run_until(target_s)
            .map_err(|e| err("sim_error", e))?;
        Ok(json!({
            "now_s": self.live.now_s(),
            "requested_s": requested_s,
            "clamped_by_feed": clamped_ns < requested_ns,
            "injected": injected,
        }))
    }

    fn cmd_feed_configure(
        &mut self,
        mut config: FeedConfig,
        actor: &str,
    ) -> Result<Value, ControlError> {
        // The run may be under way: the feed's first packet is due now, not in the past.
        let now_ns = (self.live.now_s() * 1e9).round() as u64;
        config.t_anchor_ns = config.t_anchor_ns.max(now_ns);
        let feeder = PcapNgFeeder::new(config).map_err(|e| err("feed_error", e))?;
        feeder
            .apply_port_modes(&mut self.live)
            .map_err(|e| err("feed_error", e))?;
        feeder.attach_ptp_egress(&mut self.live);
        let stats = feeder.stats();
        self.feeder = Some(feeder);
        self.revision += 1;
        self.emit_change(actor, "feed configured".into());
        Ok(json!({ "active": true, "stats": stats }))
    }

    fn cmd_capture_start(
        &mut self,
        ports: Vec<String>,
        max_bytes: Option<usize>,
        max_records: Option<usize>,
        actor: &str,
    ) -> Result<Value, ControlError> {
        let max_b = max_bytes.unwrap_or(DEFAULT_CAPTURE_MAX_BYTES);
        let max_r = max_records.unwrap_or(DEFAULT_CAPTURE_MAX_RECORDS);
        let (sink, handle) = RingCaptureSink::new(max_b, max_r);
        let globs = if ports.is_empty() {
            vec!["*".into()]
        } else {
            ports
        };
        let matched = self.live.capture_ports(&globs, Box::new(sink));
        self.capture = Some(CaptureState {
            ports: matched.clone(),
            max_bytes: max_b,
            max_records: max_r,
            handle,
        });
        self.emit_change(actor, format!("capture started ({} ports)", matched.len()));
        Ok(json!({ "active": true, "ports": matched }))
    }
}

fn err(code: &str, message: impl Into<String>) -> ControlError {
    ControlError {
        code: code.to_string(),
        message: message.into(),
        detail: None,
    }
}

fn err_detail(code: &str, message: impl Into<String>, detail: Value) -> ControlError {
    ControlError {
        code: code.to_string(),
        message: message.into(),
        detail: Some(detail),
    }
}

/// What a `patch` may change while the run goes on.
fn live_editable() -> Value {
    json!([
        { "path": "nodes.<node>.egress_shaper", "unit": "bit/s, B" },
        { "path": "nodes.<node>.clock.drift_ppm", "unit": "ppm" },
        { "path": "nodes.<node>.other_clocks.<clock>.drift_ppm", "unit": "ppm" },
        { "path": "nodes.<node>.bridge.shared_buffer_b", "unit": "B" },
        { "path": "nodes.<node>.bridge.fabric_latency", "unit": "s" },
        { "path": "nodes.<node>.bridge.management.<time>.mean", "unit": "s", "time": [
            "ptp_receive", "ptp_transmit", "timestamp_read", "servo_update", "table_write",
            "background_work", "flash_sector_write"
        ] },
        { "path": "nodes.<node>.bridge.management.background_period_s", "unit": "s" },
        { "path": "nodes.<node>.bridge.management.queue_limit", "unit": "tasks" },
        { "path": "nodes.<node>.bridge.management.ptp_first", "unit": "bool" },
        { "path": "nodes.<node>.bridge.management.boot_time_s", "unit": "s" },
        { "path": "nodes.<node>.bridge.management.link_speed_bps", "unit": "bit/s" },
        { "path": "nodes.<node>.bridge.management.multicast.<value>", "unit": "s, B or bool", "value": [
            "message_work.mean", "forward_work.mean", "memory_b", "membership_b",
            "query_interval_s", "max_response_s", "software_forwarding"
        ] },
        { "path": "nodes.<node>.bridge.management.events", "unit": "list; events later than now take effect" },
        { "path": "nodes.<node>.processor.<value>", "unit": "s, B or bit/s", "value": [
            "memory_b", "receive_work.mean", "send_work.mean", "copy_rate_bps"
        ] },
        { "path": "nodes.<node>.processor.workloads", "unit": "list" },
        { "path": "nodes.<node>.ports.<port>.pcp_to_queue", "unit": "queue[8]" },
        { "path": "nodes.<node>.ports.<port>.queue_capacity_b", "unit": "B[8]" },
        { "path": "nodes.<node>.ports.<port>.max_frames", "unit": "frames" },
        { "path": "nodes.<node>.ports.<port>.link_speed_bps", "unit": "bit/s" },
        { "path": "links.<link>.propagation_delay_s", "unit": "s" },
        { "path": "links.<link>.delay_asymmetry_s", "unit": "s" },
        { "path": "links.<link>.bit_error_rate", "unit": "1" },
        { "path": "links.<link>.speed_bps", "unit": "bit/s" },
        { "path": "sim.duration_s", "unit": "s" }
    ])
}

impl ControlSession {
    fn cmd_get_schema(&self) -> Value {
        let spec = &self.live.sim().spec;
        let nodes: Vec<&str> = spec.nodes.iter().map(|n| n.name.as_str()).collect();
        let ports: Vec<String> = spec
            .nodes
            .iter()
            .flat_map(|n| {
                n.ports
                    .iter()
                    .map(move |p| format!("{}.{}", n.name, p.name))
            })
            .collect();
        let links: Vec<&str> = spec.links.iter().map(|l| l.name.as_str()).collect();
        let streams: Vec<&str> = spec.streams.iter().map(|s| s.name.as_str()).collect();
        let domains: Vec<&str> = spec.domains().map(|d| d.name.as_str()).collect();
        json!({
            "protocol_version": CONTROL_PROTOCOL_VERSION,
            "topology": {
                "nodes": nodes,
                "ports": ports,
                "links": links,
                "streams": streams,
                "domains": domains,
            },
            "live_editable": live_editable(),
            "structural_requires_restart": [
                "nodes (add/remove/kind/mac/vlans/l2/tcam/host)",
                "links (add/remove/endpoints)",
                "streams",
                "gptp / other_domains",
                "mipi_channels",
                "pipelines / services",
                "requirements",
                "sim.seed / sim.warmup_s / sim.trace_level"
            ],
            "path_syntax": ["RFC 6902 JSON Pointer (/links/0/bit_error_rate)", "Named dotted path (links.trunk.bit_error_rate)"]
        })
    }
}

/// For a list of the network whose elements have names: what one is called, and the place of
/// `name` in it.
fn place_in(spec: &NetSpec, list: &str, name: &str) -> Option<(&'static str, Option<usize>)> {
    use crate::spec::RequirementSpec::{StreamDeadline, SyncAccuracy};
    fn at<T>(list: &[T], is_it: impl Fn(&T) -> bool) -> Option<usize> {
        list.iter().position(is_it)
    }
    Some(match list {
        "links" => ("link", at(&spec.links, |l| l.name == name)),
        "streams" => ("stream", at(&spec.streams, |s| s.name == name)),
        "other_domains" => ("domain", at(&spec.other_domains, |d| d.name == name)),
        "mipi_channels" => ("MIPI channel", at(&spec.mipi_channels, |m| m.name == name)),
        "pipelines" => ("pipeline", at(&spec.pipelines, |p| p.name == name)),
        "services" => ("service", at(&spec.services, |s| s.name == name)),
        "requirements" => (
            "requirement",
            at(&spec.requirements, |r| match r {
                SyncAccuracy { id, .. } | StreamDeadline { id, .. } => id == name,
            }),
        ),
        _ => return None,
    })
}

fn resolve_patch_path(spec: &NetSpec, path: &str) -> Result<Vec<String>, String> {
    if let Some(stripped) = path.strip_prefix('/') {
        return Ok(stripped
            .split('/')
            .map(|seg| seg.replace("~1", "/").replace("~0", "~"))
            .collect());
    }
    let parts: Vec<&str> = path.split('.').collect();
    if parts.is_empty() || parts[0].is_empty() {
        return Err(format!("empty patch path `{path}`"));
    }
    let mut out = Vec::with_capacity(parts.len());
    if let [list, name, rest @ ..] = &parts[..] {
        if let Some((what, place)) = place_in(spec, list, name) {
            let place = place.ok_or_else(|| format!("unknown {what} `{name}`"))?;
            out.extend([list.to_string(), place.to_string()]);
            out.extend(rest.iter().map(|&seg| seg.into()));
            return Ok(out);
        }
    }
    match parts[0] {
        "nodes" if parts.len() >= 2 => {
            let ni = spec
                .node_index(parts[1])
                .ok_or_else(|| format!("unknown node `{}`", parts[1]))?;
            out.push("nodes".into());
            out.push(ni.to_string());
            if parts.len() >= 4 && parts[2] == "ports" {
                let pi = spec.nodes[ni]
                    .ports
                    .iter()
                    .position(|p| p.name == parts[3])
                    .ok_or_else(|| format!("node `{}` has no port `{}`", parts[1], parts[3]))?;
                out.push("ports".into());
                out.push(pi.to_string());
                for &seg in &parts[4..] {
                    out.push(seg.into());
                }
            } else if parts.len() >= 4 && parts[2] == "other_clocks" {
                let ci = spec.nodes[ni]
                    .other_clocks
                    .iter()
                    .position(|c| c.name == parts[3])
                    .ok_or_else(|| format!("node `{}` has no clock `{}`", parts[1], parts[3]))?;
                out.push("other_clocks".into());
                out.push(ci.to_string());
                for &seg in &parts[4..] {
                    out.push(seg.into());
                }
            } else {
                for &seg in &parts[2..] {
                    out.push(seg.into());
                }
            }
        }
        _ => {
            for &seg in &parts {
                out.push(seg.into());
            }
        }
    }
    Ok(out)
}

fn apply_json_op(
    root: &mut Value,
    segments: &[String],
    kind: PatchKind,
    value: Option<Value>,
) -> Result<(), String> {
    if segments.is_empty() {
        return Err("empty path segments".into());
    }
    let mut cur = root;
    for seg in &segments[..segments.len() - 1] {
        cur = match cur {
            Value::Object(map) => map
                .get_mut(seg)
                .ok_or_else(|| format!("missing object key `{seg}`"))?,
            Value::Array(arr) => {
                let ix: usize = seg
                    .parse()
                    .map_err(|_| format!("invalid array index `{seg}`"))?;
                arr.get_mut(ix)
                    .ok_or_else(|| format!("array index {ix} out of bounds"))?
            }
            _ => return Err(format!("cannot traverse through scalar at `{seg}`")),
        };
    }
    let leaf = &segments[segments.len() - 1];
    match kind {
        PatchKind::Remove => match cur {
            Value::Object(map) => {
                map.remove(leaf)
                    .ok_or_else(|| format!("missing key `{leaf}` to remove"))?;
            }
            Value::Array(arr) => {
                let ix: usize = leaf
                    .parse()
                    .map_err(|_| format!("invalid array index `{leaf}`"))?;
                if ix >= arr.len() {
                    return Err(format!("array index {ix} out of bounds"));
                }
                arr.remove(ix);
            }
            _ => return Err(format!("cannot remove `{leaf}` from scalar")),
        },
        PatchKind::Set | PatchKind::Replace | PatchKind::Add => {
            let val = value.ok_or_else(|| "patch op requires `value`".to_string())?;
            match cur {
                Value::Object(map) => {
                    if kind == PatchKind::Replace && !map.contains_key(leaf) {
                        return Err(format!("missing key `{leaf}` to replace"));
                    }
                    map.insert(leaf.clone(), val);
                }
                Value::Array(arr) => {
                    if leaf == "-" && kind == PatchKind::Add {
                        arr.push(val);
                    } else {
                        let ix: usize = leaf
                            .parse()
                            .map_err(|_| format!("invalid array index `{leaf}`"))?;
                        if kind == PatchKind::Add && ix <= arr.len() {
                            arr.insert(ix, val);
                        } else if ix < arr.len() {
                            arr[ix] = val;
                        } else {
                            return Err(format!("array index {ix} out of bounds"));
                        }
                    }
                }
                _ => return Err(format!("cannot assign `{leaf}` on scalar")),
            }
        }
    }
    Ok(())
}

fn apply_live_spec_to_network(
    net: &mut Network,
    old_spec: &NetSpec,
    new_spec: &NetSpec,
) -> Result<(), String> {
    for (a, b) in old_spec.nodes.iter().zip(&new_spec.nodes) {
        if a == b {
            continue;
        }
        let part = net
            .node_mut(&b.name)
            .ok_or_else(|| format!("missing node `{}` in model", b.name))?;
        let dev = part.device_mut();
        match dev {
            DeviceMut::Bridge(br) => {
                if let (Some(x), Some(y)) = (&a.bridge, &b.bridge) {
                    if x.shared_buffer_b != y.shared_buffer_b {
                        br.shared_buffer_b = y.shared_buffer_b;
                    }
                    if x.fabric_latency != y.fabric_latency {
                        br.fabric_latency = y.fabric_latency;
                    }
                    if x.management != y.management {
                        br.management.clone_from(&y.management);
                    }
                }
                if a.clock.drift_ppm != b.clock.drift_ppm {
                    br.clock.drift_ppm = b.clock.drift_ppm;
                }
                apply_port_live_updates(
                    &mut br.egress,
                    br.ports.iter_mut(),
                    &a.ports,
                    &b.ports,
                    &b.name,
                )?;
            }
            other => {
                let st = other
                    .station_mut()
                    .ok_or_else(|| format!("node `{}` has no end station", b.name))?;
                if a.egress_shaper != b.egress_shaper {
                    st.nic.shaping_rate_bps = b.egress_shaper.map(|sh| sh.rate_bps);
                    if let Some(sh) = b.egress_shaper {
                        st.nic.shaping_burst_b = sh.burst_b;
                    }
                }
                if a.processor != b.processor {
                    st.processor.clone_from(&b.processor);
                }
                if a.clock.drift_ppm != b.clock.drift_ppm {
                    st.clock.drift_ppm = b.clock.drift_ppm;
                }
                for (ac, bc) in a.other_clocks.iter().zip(&b.other_clocks) {
                    if ac.clock.drift_ppm != bc.clock.drift_ppm {
                        if let Some(mc) = st.other_clocks.iter_mut().find(|c| c.name == bc.name) {
                            mc.clock.drift_ppm = bc.clock.drift_ppm;
                        }
                    }
                }
                let ports = std::iter::once(&mut st.eth).chain(&mut st.other_ports);
                apply_port_live_updates(&mut st.egress, ports, &a.ports, &b.ports, &b.name)?;
            }
        }
    }
    for (a, b) in old_spec.links.iter().zip(&new_spec.links) {
        if a == b {
            continue;
        }
        let link = net.link_mut(&b.name)?;
        link.propagation_delay_s = b.propagation_delay_s;
        link.delay_asymmetry_s = b.delay_asymmetry_s;
        link.bit_error_rate = b.bit_error_rate;
    }
    if old_spec.sim.duration_s != new_spec.sim.duration_s {
        net.sim.duration_s = new_spec.sim.duration_s;
    }
    Ok(())
}

fn apply_port_live_updates<'a>(
    egress: &mut Egress,
    ports: impl Iterator<Item = &'a mut crate::net::EthPort>,
    old_ports: &[crate::spec::PortSpec],
    new_ports: &[crate::spec::PortSpec],
    node_name: &str,
) -> Result<(), String> {
    let mut model_ports: Vec<&mut crate::net::EthPort> = ports.collect();
    let any_pcp_changed = old_ports
        .iter()
        .zip(new_ports)
        .any(|(p, q)| p.pcp_to_queue != q.pcp_to_queue);
    if any_pcp_changed {
        if let Some(shared_map) = egress.pcp_to_queue.take() {
            for mp in &mut model_ports {
                mp.pcp_to_queue = Some(shared_map);
            }
        }
        for (p, q) in old_ports.iter().zip(new_ports) {
            if p.pcp_to_queue != q.pcp_to_queue {
                if let Some(mp) = model_ports.iter_mut().find(|mp| mp.name == q.name) {
                    mp.pcp_to_queue = q.pcp_to_queue;
                }
            }
        }
    }
    let any_cap_changed = old_ports
        .iter()
        .zip(new_ports)
        .any(|(p, q)| p.queue_capacity_b != q.queue_capacity_b);
    if any_cap_changed {
        let first = new_ports[0].queue_capacity_b[0];
        let uniform = new_ports
            .iter()
            .all(|q| q.queue_capacity_b.iter().all(|c| *c == first));
        if !uniform {
            return Err(format!(
                "{node_name}: Network requires a uniform queue_capacity_b across all queues and ports"
            ));
        }
        egress.queue_capacity_b = first;
    }
    let any_max_frames_changed = old_ports
        .iter()
        .zip(new_ports)
        .any(|(p, q)| p.max_frames != q.max_frames);
    if any_max_frames_changed {
        let first = new_ports[0].max_frames;
        let uniform = new_ports.iter().all(|q| q.max_frames == first);
        if !uniform {
            return Err(format!(
                "{node_name}: Network requires a uniform max_frames across all ports"
            ));
        }
        egress.max_frames = first;
    }
    for (p, q) in old_ports.iter().zip(new_ports) {
        if p.link_speed_bps != q.link_speed_bps {
            if let Some(mp) = model_ports.iter_mut().find(|mp| mp.name == q.name) {
                mp.link_speed_bps = q.link_speed_bps;
            }
        }
    }
    Ok(())
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}
