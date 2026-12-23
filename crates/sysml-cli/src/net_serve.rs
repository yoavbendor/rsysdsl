//! `rsysdsl net-serve`: local HTTP + WebSocket bridge for browser WASM network simulations.
//!
//! Endpoints:
//! - `GET /...`             static files from `--dir` (with optional `--coop-coep` headers)
//! - `GET /health`          JSON status (clients, queued bytes, merged IDBs, backpressure drops)
//! - `GET /ws/sim`          binary PCAPNG stream to WASM + inbound `SyncCredit` & outbound gPTP
//! - `GET /ws/control`      JSON AI-agent control bridge (`?role=sim` for browser, default agent)
//! - `POST /ingest/<if>`    online PCAPNG ingest per sensor interface, min-heap merged by timestamp
//!
//! Backpressure:
//! - Browser WASM sends `SyncCredit` custom blocks back on `/ws/sim`.
//! - When `in_flight_bytes` exhausts the client's advertised `free_bytes` window, `/ws/sim` pauses
//!   sending; `PcapNgHub` fills to `--max-queue-bytes` and blocks upstream `/ingest/<if>` / `--feed`
//!   reads (propagating OS TCP/pipe backpressure to the producer's `write()`), unless
//!   `--drop-on-backpressure` is set.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use clap::Args;
use sysml_net::feed::{
    encode_rsys_custom_block, parse_rsys_custom_block, RsysCustomBlock, PCAPNG_CUSTOM_BLOCK,
};

const BLOCK_SHB: u32 = 0x0A0D_0D0A;
const BLOCK_IDB: u32 = 0x0000_0001;
const BLOCK_EPB: u32 = 0x0000_0006;
const MAGIC_LE: u32 = 0x1A2B_3C4D;
const MAGIC_BE: u32 = 0x4D3C_2B1A;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const INITIAL_CREDIT_WINDOW: u64 = 512 * 1024;
const LOW_WATER_BYTES: u64 = 64 * 1024;

#[derive(Args)]
pub struct NetServeArgs {
    /// Address and port to bind (use `127.0.0.1:0` for an ephemeral port).
    #[arg(long, default_value = "127.0.0.1:8765")]
    pub bind: String,

    /// Optional directory of static files to serve over HTTP (e.g. built `network_live` HTML).
    #[arg(long)]
    pub dir: Option<PathBuf>,

    /// Send Cross-Origin-Opener-Policy and Cross-Origin-Embedder-Policy headers on HTTP responses.
    #[arg(long)]
    pub coop_coep: bool,

    /// Stream an initial PCAPNG file (or `-` for stdin) into `/ws/sim`.
    #[arg(long)]
    pub feed: Option<PathBuf>,

    /// Repeatable per-interface PCAPNG source (`IF=PATH`, e.g. `cam0=cam0.pcapng`), merged by timestamp.
    #[arg(long = "feed-if", value_name = "IF=PATH")]
    pub feed_if: Vec<String>,

    /// Write outbound channeled gPTP + `SyncCredit` PCAPNG bytes received from `/ws/sim` to PATH.
    #[arg(long)]
    pub feed_out: Option<PathBuf>,

    /// Target binary WebSocket batch size in bytes (aligned to PCAPNG block boundaries).
    #[arg(long, default_value_t = 32 * 1024)]
    pub batch_bytes: usize,

    /// Maximum batch flush delay in milliseconds.
    #[arg(long, default_value_t = 5)]
    pub batch_ms: u64,

    /// Maximum queued PCAPNG bytes in the host merge hub before back-pressuring producers.
    #[arg(long, default_value_t = 4 * 1024 * 1024)]
    pub max_queue_bytes: usize,

    /// Drop excess packets when the merge hub is full instead of blocking upstream producers.
    #[arg(long)]
    pub drop_on_backpressure: bool,

    /// Optional shared secret required as `?token=<SECRET>` or `Authorization: Bearer <SECRET>`
    /// on `/ws/sim`, `/ws/control`, and `/ingest/*`.
    #[arg(long)]
    pub token: Option<String>,
}

pub fn cmd_net_serve(args: NetServeArgs) -> ExitCode {
    match run_server(args, None) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

/// Optional shutdown handle for in-process integration tests.
pub fn run_server(args: NetServeArgs, shutdown: Option<Arc<AtomicBool>>) -> Result<(), String> {
    let listener = TcpListener::bind(&args.bind)
        .map_err(|e| format!("failed to bind '{}': {e}", args.bind))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("failed to query local_addr: {e}"))?;
    let ready = serde_json::json!({
        "listening": local_addr.to_string(),
        "ws_sim": format!("ws://{local_addr}/ws/sim"),
        "ws_control": format!("ws://{local_addr}/ws/control"),
        "ingest": format!("http://{local_addr}/ingest/<if_name>"),
    });
    println!("{ready}");
    let _ = io::stdout().flush();

    let hub = Arc::new(PcapNgHub::new(
        args.max_queue_bytes.max(64 * 1024),
        args.drop_on_backpressure,
    ));
    let ctrl_bridge = Arc::new(ControlBridge::new());
    let feed_out = match &args.feed_out {
        Some(p) => {
            let f = File::create(p)
                .map_err(|e| format!("failed to create feed-out '{}': {e}", p.display()))?;
            Some(Arc::new(Mutex::new(io::BufWriter::new(f))))
        }
        None => None,
    };

    // Spawn startup `--feed` / `--feed-if` producer threads.
    if let Some(feed_path) = args.feed.clone() {
        let h = Arc::clone(&hub);
        thread::spawn(move || {
            let _ = stream_path_into_hub(&h, "default", &feed_path);
        });
    }
    for spec in &args.feed_if {
        let (if_name, path_str) = spec
            .split_once('=')
            .ok_or_else(|| format!("invalid --feed-if '{spec}': expected IF=PATH"))?;
        let if_name = if_name.trim().to_string();
        let path = PathBuf::from(path_str.trim());
        if if_name.is_empty() {
            return Err(format!("invalid --feed-if '{spec}': empty interface name"));
        }
        let h = Arc::clone(&hub);
        thread::spawn(move || {
            let _ = stream_path_into_hub(&h, &if_name, &path);
        });
    }

    let state = Arc::new(ServerState {
        hub,
        ctrl_bridge,
        static_dir: args.dir,
        coop_coep: args.coop_coep,
        token: args.token,
        batch_bytes: args.batch_bytes.max(4096),
        batch_ms: args.batch_ms.max(1),
        feed_out,
        sim_clients: AtomicUsize::new(0),
    });

    if shutdown.is_some() {
        let _ = listener.set_nonblocking(true);
    }

    loop {
        if shutdown
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            state.hub.close();
            break;
        }
        match listener.accept() {
            Ok((stream, peer)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_nodelay(true);
                let st = Arc::clone(&state);
                thread::spawn(move || {
                    let _ = handle_connection(stream, peer, st);
                });
            }
            Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(format!("accept error: {e}")),
        }
    }
    Ok(())
}

fn stream_path_into_hub(hub: &PcapNgHub, source_name: &str, path: &Path) -> Result<(), String> {
    let mut framer = PcapNgBlockFramer::new();
    let mut reader: Box<dyn Read> = if path.as_os_str() == "-" {
        Box::new(io::stdin())
    } else {
        let f = File::open(path)
            .map_err(|e| format!("failed to open feed '{}': {e}", path.display()))?;
        Box::new(f)
    };
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                for blk in framer.push(&buf[..n])? {
                    if !hub.push_block(source_name, blk) {
                        return Ok(());
                    }
                }
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

struct ServerState {
    hub: Arc<PcapNgHub>,
    ctrl_bridge: Arc<ControlBridge>,
    static_dir: Option<PathBuf>,
    coop_coep: bool,
    token: Option<String>,
    batch_bytes: usize,
    batch_ms: u64,
    feed_out: Option<Arc<Mutex<io::BufWriter<File>>>>,
    sim_clients: AtomicUsize,
}

impl ServerState {
    fn check_auth(
        &self,
        query: &HashMap<String, String>,
        headers: &HashMap<String, String>,
    ) -> bool {
        let Some(expected) = &self.token else {
            return true;
        };
        if query.get("token").is_some_and(|t| t == expected) {
            return true;
        }
        if let Some(auth) = headers.get("authorization") {
            if let Some(tok) = auth
                .strip_prefix("Bearer ")
                .or_else(|| auth.strip_prefix("bearer "))
            {
                return tok.trim() == expected;
            }
        }
        false
    }
}

// ---------------------------------------------------------------------------------------------
// Minimal HTTP/1.1 + RFC 6455 WebSocket implementation (pure std)
// ---------------------------------------------------------------------------------------------

struct HttpRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
}

fn parse_query(raw: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        out.insert(k.to_string(), v.to_string());
    }
    out
}

fn read_http_request(reader: &mut BufReader<TcpStream>) -> io::Result<Option<HttpRequest>> {
    let mut req_line = String::new();
    if reader.read_line(&mut req_line)? == 0 {
        return Ok(None);
    }
    let trimmed = req_line.trim_end_matches(['\r', '\n']);
    let mut parts = trimmed.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/");
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), parse_query(q)),
        None => (target.to_string(), HashMap::new()),
    };
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Ok(Some(HttpRequest {
        method,
        path,
        query,
        headers,
    }))
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
    coop_coep: bool,
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if coop_coep {
        head.push_str(
            "Cross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\n",
        );
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn handle_connection(
    stream: TcpStream,
    _peer: SocketAddr,
    state: Arc<ServerState>,
) -> io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let Some(req) = read_http_request(&mut reader)? else {
        return Ok(());
    };
    let mut writer = stream;

    if req.method == "GET" && req.path == "/health" {
        let (queued_bytes, dropped, idbs) = state.hub.stats();
        let body = serde_json::json!({
            "ok": true,
            "sim_clients": state.sim_clients.load(Ordering::Relaxed),
            "queued_bytes": queued_bytes,
            "dropped_backpressure": dropped,
            "idbs": idbs,
        })
        .to_string();
        return write_http_response(
            &mut writer,
            200,
            "OK",
            "application/json",
            body.as_bytes(),
            state.coop_coep,
        );
    }

    if req.path == "/ws/sim" {
        if !state.check_auth(&req.query, &req.headers) {
            return write_http_response(
                &mut writer,
                401,
                "Unauthorized",
                "text/plain",
                b"unauthorized",
                state.coop_coep,
            );
        }
        return handle_ws_sim(reader, writer, &req, state);
    }

    if req.path == "/ws/control" {
        if !state.check_auth(&req.query, &req.headers) {
            return write_http_response(
                &mut writer,
                401,
                "Unauthorized",
                "text/plain",
                b"unauthorized",
                state.coop_coep,
            );
        }
        return handle_ws_control(reader, writer, &req, state);
    }

    if req.method == "POST" {
        if let Some(if_name) = req.path.strip_prefix("/ingest/") {
            if !state.check_auth(&req.query, &req.headers) {
                return write_http_response(
                    &mut writer,
                    401,
                    "Unauthorized",
                    "text/plain",
                    b"unauthorized",
                    state.coop_coep,
                );
            }
            let if_name = if_name.trim_matches('/');
            if if_name.is_empty() {
                return write_http_response(
                    &mut writer,
                    400,
                    "Bad Request",
                    "text/plain",
                    b"missing interface name",
                    state.coop_coep,
                );
            }
            return handle_ingest(reader, writer, &req, if_name, &state);
        }
    }

    if req.method == "GET" {
        if let Some(dir) = &state.static_dir {
            return serve_static_file(&mut writer, dir, &req.path, state.coop_coep);
        }
    }

    write_http_response(
        &mut writer,
        404,
        "Not Found",
        "text/plain",
        b"not found",
        state.coop_coep,
    )
}

fn serve_static_file(
    writer: &mut TcpStream,
    dir: &Path,
    req_path: &str,
    coop_coep: bool,
) -> io::Result<()> {
    let rel = req_path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    let mut full = dir.to_path_buf();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(c) => full.push(c),
            _ => {
                return write_http_response(
                    writer,
                    403,
                    "Forbidden",
                    "text/plain",
                    b"forbidden",
                    coop_coep,
                );
            }
        }
    }
    let bytes = match fs::read(&full) {
        Ok(b) => b,
        Err(_) => {
            return write_http_response(
                writer,
                404,
                "Not Found",
                "text/plain",
                b"not found",
                coop_coep,
            );
        }
    };
    let ct = match full.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "wasm" => "application/wasm",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        _ => "application/octet-stream",
    };
    write_http_response(writer, 200, "OK", ct, &bytes, coop_coep)
}

fn handle_ingest(
    mut reader: BufReader<TcpStream>,
    mut writer: TcpStream,
    req: &HttpRequest,
    if_name: &str,
    state: &ServerState,
) -> io::Result<()> {
    let content_len = req
        .headers
        .get("content-length")
        .and_then(|v| v.parse::<u64>().ok());
    let mut framer = PcapNgBlockFramer::new();
    let mut remaining = content_len;
    let mut buf = vec![0u8; 64 * 1024];
    let mut blocks = 0u64;
    let mut bytes_in = 0u64;

    loop {
        let to_read = match remaining {
            Some(0) => break,
            Some(rem) => (rem as usize).min(buf.len()),
            None => buf.len(),
        };
        let n = reader.read(&mut buf[..to_read])?;
        if n == 0 {
            break;
        }
        bytes_in += n as u64;
        if let Some(rem) = remaining.as_mut() {
            *rem = rem.saturating_sub(n as u64);
        }
        match framer.push(&buf[..n]) {
            Ok(parsed) => {
                for blk in parsed {
                    blocks += 1;
                    if !state.hub.push_block(if_name, blk) {
                        break;
                    }
                }
            }
            Err(e) => {
                let body = serde_json::json!({ "ok": false, "error": e }).to_string();
                return write_http_response(
                    &mut writer,
                    400,
                    "Bad Request",
                    "application/json",
                    body.as_bytes(),
                    state.coop_coep,
                );
            }
        }
    }

    let body = serde_json::json!({
        "ok": true,
        "if_name": if_name,
        "bytes": bytes_in,
        "blocks": blocks,
    })
    .to_string();
    write_http_response(
        &mut writer,
        200,
        "OK",
        "application/json",
        body.as_bytes(),
        state.coop_coep,
    )
}

fn ws_handshake(req: &HttpRequest, writer: &mut TcpStream) -> io::Result<bool> {
    let Some(key) = req.headers.get("sec-websocket-key") else {
        write_http_response(
            writer,
            400,
            "Bad Request",
            "text/plain",
            b"missing Sec-WebSocket-Key",
            false,
        )?;
        return Ok(false);
    };
    let accept = ws_accept_key(key);
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    writer.write_all(resp.as_bytes())?;
    writer.flush()?;
    Ok(true)
}

struct CreditState {
    free_bytes: u64,
    in_flight: u64,
    closed: bool,
}

fn handle_ws_sim(
    mut reader: BufReader<TcpStream>,
    writer: TcpStream,
    req: &HttpRequest,
    state: Arc<ServerState>,
) -> io::Result<()> {
    let mut writer = writer;
    if !ws_handshake(req, &mut writer)? {
        return Ok(());
    }
    state.sim_clients.fetch_add(1, Ordering::Relaxed);
    let writer = Arc::new(Mutex::new(writer));
    let credit = Arc::new((
        Mutex::new(CreditState {
            free_bytes: INITIAL_CREDIT_WINDOW,
            in_flight: 0,
            closed: false,
        }),
        Condvar::new(),
    ));

    // Replay cached SHB + all IDBs immediately so browser reloads mid-stream decode cleanly.
    let preamble = state.hub.header_bytes();
    if !preamble.is_empty() {
        let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
        if ws_write_frame(&mut *w, WsOpcode::Binary, &preamble).is_err() {
            state.sim_clients.fetch_sub(1, Ordering::Relaxed);
            return Ok(());
        }
    }

    // Reader thread: receives SyncCredit + outbound gPTP PCAPNG blocks from the browser WASM.
    let r_credit = Arc::clone(&credit);
    let r_writer = Arc::clone(&writer);
    let r_feed_out = state.feed_out.clone();
    let reader_handle = thread::spawn(move || {
        let mut framer = PcapNgBlockFramer::new();
        while let Ok(Some((op, payload))) = ws_read_frame(&mut reader) {
            match op {
                WsOpcode::Binary => {
                    if let Some(out_file) = &r_feed_out {
                        let mut f = out_file.lock().unwrap_or_else(|e| e.into_inner());
                        let _ = f.write_all(&payload);
                        let _ = f.flush();
                    }
                    if let Ok(blocks) = framer.push(&payload) {
                        for blk in blocks {
                            if blk.kind == PCAPNG_CUSTOM_BLOCK && blk.raw.len() >= 12 {
                                let body = &blk.raw[8..blk.raw.len() - 4];
                                if let Ok(Some(RsysCustomBlock::SyncCredit(c))) =
                                    parse_rsys_custom_block(body)
                                {
                                    let (lock, cv) = &*r_credit;
                                    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                                    g.free_bytes = c.free_bytes as u64;
                                    g.in_flight = 0;
                                    cv.notify_all();
                                }
                            }
                        }
                    }
                }
                WsOpcode::Ping => {
                    let mut w = r_writer.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = ws_write_frame(&mut *w, WsOpcode::Pong, &payload);
                }
                WsOpcode::Close => break,
                _ => {}
            }
        }
        let (lock, cv) = &*r_credit;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.closed = true;
        cv.notify_all();
    });

    // Sender loop: credit-paced, block-boundary batched binary WS frames.
    let batch_wait = Duration::from_millis(state.batch_ms);
    let mut sent_idbs = state.hub.idb_count();
    loop {
        // Wait until client has credit headroom (blocks sending -> hub fills -> blocks producers).
        let allowed_bytes = {
            let (lock, cv) = &*credit;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !g.closed && (g.free_bytes < LOW_WATER_BYTES || g.in_flight >= g.free_bytes) {
                let (ng, _) = cv
                    .wait_timeout(g, Duration::from_millis(20))
                    .unwrap_or_else(|e| e.into_inner());
                g = ng;
            }
            if g.closed {
                break;
            }
            g.free_bytes.saturating_sub(g.in_flight) as usize
        };

        let max_batch = state.batch_bytes.min(allowed_bytes.max(4096));
        let (new_idbs, batch, hub_closed) = state.hub.pop_batch(sent_idbs, max_batch, batch_wait);
        if !new_idbs.is_empty() {
            sent_idbs = state.hub.idb_count();
            let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
            if ws_write_frame(&mut *w, WsOpcode::Binary, &new_idbs).is_err() {
                break;
            }
        }
        if !batch.is_empty() {
            let len = batch.len() as u64;
            let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
            if ws_write_frame(&mut *w, WsOpcode::Binary, &batch).is_err() {
                break;
            }
            let (lock, _) = &*credit;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            g.in_flight = g.in_flight.saturating_add(len);
        } else if hub_closed {
            break;
        }
    }

    {
        let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
        let _ = ws_write_frame(&mut *w, WsOpcode::Close, &[]);
    }
    let _ = reader_handle.join();
    state.sim_clients.fetch_sub(1, Ordering::Relaxed);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// `/ws/control` bridge (sim tab <-> AI-agent clients)
// ---------------------------------------------------------------------------------------------

struct ControlBridge {
    sim_tx: Mutex<Option<mpsc::Sender<(String, mpsc::SyncSender<String>)>>>,
}

impl ControlBridge {
    fn new() -> Self {
        Self {
            sim_tx: Mutex::new(None),
        }
    }

    fn register_sim(&self) -> mpsc::Receiver<(String, mpsc::SyncSender<String>)> {
        let (tx, rx) = mpsc::channel();
        *self.sim_tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        rx
    }

    fn unregister_sim(&self) {
        *self.sim_tx.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn forward(&self, req_json: String) -> String {
        let tx = self
            .sim_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(tx) = tx else {
            return serde_json::json!({
                "v": 1,
                "id": "",
                "ok": false,
                "error": {
                    "code": "no_sim_connected",
                    "message": "no browser simulation is currently attached to /ws/control?role=sim"
                }
            })
            .to_string();
        };
        let (rtx, rrx) = mpsc::sync_channel(1);
        if tx.send((req_json, rtx)).is_err() {
            return serde_json::json!({
                "v": 1,
                "id": "",
                "ok": false,
                "error": { "code": "sim_disconnected", "message": "simulation control channel closed" }
            })
            .to_string();
        }
        rrx.recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|_| {
                serde_json::json!({
                    "v": 1,
                    "id": "",
                    "ok": false,
                    "error": { "code": "timeout", "message": "simulation did not reply within 10s" }
                })
                .to_string()
            })
    }
}

fn handle_ws_control(
    mut reader: BufReader<TcpStream>,
    mut writer: TcpStream,
    req: &HttpRequest,
    state: Arc<ServerState>,
) -> io::Result<()> {
    if !ws_handshake(req, &mut writer)? {
        return Ok(());
    }
    let is_sim = req.query.get("role").is_some_and(|r| r == "sim");
    if is_sim {
        let rx = state.ctrl_bridge.register_sim();
        while let Ok((req_json, reply_tx)) = rx.recv() {
            if ws_write_frame(&mut writer, WsOpcode::Text, req_json.as_bytes()).is_err() {
                break;
            }
            match ws_read_frame(&mut reader) {
                Ok(Some((WsOpcode::Text, payload))) => {
                    let resp = String::from_utf8_lossy(&payload).into_owned();
                    let _ = reply_tx.send(resp);
                }
                Ok(Some((WsOpcode::Ping, payload))) => {
                    let _ = ws_write_frame(&mut writer, WsOpcode::Pong, &payload);
                }
                _ => break,
            }
        }
        state.ctrl_bridge.unregister_sim();
        let _ = ws_write_frame(&mut writer, WsOpcode::Close, &[]);
        return Ok(());
    }

    // Agent client: each text frame is forwarded to the attached sim tab.
    while let Ok(Some((op, payload))) = ws_read_frame(&mut reader) {
        match op {
            WsOpcode::Text => {
                let text = String::from_utf8_lossy(&payload).into_owned();
                let resp = state.ctrl_bridge.forward(text);
                if ws_write_frame(&mut writer, WsOpcode::Text, resp.as_bytes()).is_err() {
                    break;
                }
            }
            WsOpcode::Ping => {
                if ws_write_frame(&mut writer, WsOpcode::Pong, &payload).is_err() {
                    break;
                }
            }
            WsOpcode::Close => break,
            _ => {}
        }
    }
    let _ = ws_write_frame(&mut writer, WsOpcode::Close, &[]);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// PCAPNG block-boundary framer + late-joiner header cache + multi-stream min-heap merger
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct RawPcapBlock {
    pub kind: u32,
    pub le: bool,
    pub raw: Vec<u8>,
}

/// Splits arbitrary byte chunks into complete 4-byte-aligned PCAPNG blocks.
pub struct PcapNgBlockFramer {
    buf: Vec<u8>,
    le: bool,
}

impl PcapNgBlockFramer {
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            le: true,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<RawPcapBlock>, String> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut off = 0usize;
        while self.buf.len().saturating_sub(off) >= 12 {
            let kind_le = u32::from_le_bytes(self.buf[off..off + 4].try_into().unwrap());
            let le = if kind_le == BLOCK_SHB {
                let magic = u32::from_le_bytes(self.buf[off + 8..off + 12].try_into().unwrap());
                if magic == MAGIC_LE {
                    self.le = true;
                    true
                } else if magic == MAGIC_BE {
                    self.le = false;
                    false
                } else {
                    return Err(format!("invalid PCAPNG SHB byte-order magic 0x{magic:08x}"));
                }
            } else {
                self.le
            };
            let kind = read_u32(&self.buf[off..off + 4], le);
            let total = read_u32(&self.buf[off + 4..off + 8], le) as usize;
            if total < 12 || !total.is_multiple_of(4) {
                return Err(format!("invalid PCAPNG block length {total}"));
            }
            if self.buf.len() - off < total {
                break;
            }
            let raw = self.buf[off..off + total].to_vec();
            out.push(RawPcapBlock { kind, le, raw });
            off += total;
        }
        if off > 0 {
            self.buf.drain(..off);
        }
        Ok(out)
    }
}

#[derive(Debug, Clone)]
struct MergedBlock {
    ts_ns: u64,
    seq: u64,
    raw: Vec<u8>,
}

impl PartialEq for MergedBlock {
    fn eq(&self, other: &Self) -> bool {
        self.ts_ns == other.ts_ns && self.seq == other.seq
    }
}
impl Eq for MergedBlock {}
impl PartialOrd for MergedBlock {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for MergedBlock {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.ts_ns, self.seq).cmp(&(other.ts_ns, other.seq))
    }
}

struct HubInner {
    shb: Vec<u8>,
    idbs: Vec<Vec<u8>>,
    /// Maps `(source_name, local_if_id)` -> `(merged_if_id, tsresol)`
    if_map: HashMap<(String, u32), (u32, u8)>,
    source_if_count: HashMap<String, u32>,
    heap: BinaryHeap<Reverse<MergedBlock>>,
    queued_bytes: usize,
    seq: u64,
    max_ts_ns: u64,
    closed: bool,
}

/// Thread-safe PCAPNG header cache + bounded multi-stream timestamp min-heap merger.
pub struct PcapNgHub {
    inner: Mutex<HubInner>,
    cv: Condvar,
    max_queue_bytes: usize,
    drop_on_backpressure: bool,
    dropped_backpressure: AtomicU64,
}

impl PcapNgHub {
    pub fn new(max_queue_bytes: usize, drop_on_backpressure: bool) -> Self {
        Self {
            inner: Mutex::new(HubInner {
                shb: canonical_le_shb(),
                idbs: Vec::new(),
                if_map: HashMap::new(),
                source_if_count: HashMap::new(),
                heap: BinaryHeap::new(),
                queued_bytes: 0,
                seq: 0,
                max_ts_ns: 0,
                closed: false,
            }),
            cv: Condvar::new(),
            max_queue_bytes,
            drop_on_backpressure,
            dropped_backpressure: AtomicU64::new(0),
        }
    }

    pub fn close(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.closed = true;
        self.cv.notify_all();
    }

    pub fn stats(&self) -> (usize, u64, usize) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (
            g.queued_bytes,
            self.dropped_backpressure.load(Ordering::Relaxed),
            g.idbs.len(),
        )
    }

    pub fn idb_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .idbs
            .len()
    }

    /// Canonical SHB + all cached IDBs for late-joining / reloading WebSocket clients.
    pub fn header_bytes(&self) -> Vec<u8> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = g.shb.clone();
        for idb in &g.idbs {
            out.extend_from_slice(idb);
        }
        out
    }

    /// Push a parsed block from `source_name`. Blocks if the hub is full and
    /// `!drop_on_backpressure`; returns `false` if the hub was closed.
    pub fn push_block(&self, source_name: &str, blk: RawPcapBlock) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.closed {
            return false;
        }
        match blk.kind {
            BLOCK_SHB => {
                // Reset local interface numbering for this source on a new section.
                g.source_if_count.insert(source_name.to_string(), 0);
                true
            }
            BLOCK_IDB => {
                let local_id = *g.source_if_count.get(source_name).unwrap_or(&0);
                g.source_if_count
                    .insert(source_name.to_string(), local_id + 1);
                let (linktype, snaplen, tsresol) = parse_idb_meta(&blk.raw, blk.le);
                let key = (source_name.to_string(), local_id);
                if !g.if_map.contains_key(&key) {
                    let merged_id = g.idbs.len() as u32;
                    let if_label = extract_idb_name(&blk.raw, blk.le)
                        .unwrap_or_else(|| source_name.to_string());
                    g.idbs
                        .push(canonical_le_idb(linktype, snaplen, &if_label, tsresol));
                    g.if_map.insert(key, (merged_id, tsresol));
                    self.cv.notify_all();
                }
                true
            }
            BLOCK_EPB => {
                if blk.raw.len() < 32 {
                    return true;
                }
                let local_if = read_u32(&blk.raw[8..12], blk.le);
                let key = (source_name.to_string(), local_if);
                let (merged_if, tsresol) = match g.if_map.get(&key).copied() {
                    Some(v) => v,
                    None => {
                        // Synthesize a default Ethernet/ns IDB if producer omitted IDB.
                        let merged_id = g.idbs.len() as u32;
                        g.idbs.push(canonical_le_idb(1, 65535, source_name, 9));
                        g.if_map.insert(key, (merged_id, 9));
                        (merged_id, 9)
                    }
                };
                let (ts_ns, rewritten) = rewrite_epb_to_le(&blk.raw, blk.le, merged_if, tsresol);
                let sz = rewritten.len();

                while !g.closed && g.queued_bytes + sz > self.max_queue_bytes && !g.heap.is_empty()
                {
                    if self.drop_on_backpressure {
                        self.dropped_backpressure.fetch_add(1, Ordering::Relaxed);
                        return true;
                    }
                    g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
                }
                if g.closed {
                    return false;
                }
                g.seq += 1;
                let seq = g.seq;
                g.queued_bytes += sz;
                if ts_ns > g.max_ts_ns {
                    g.max_ts_ns = ts_ns;
                }
                g.heap.push(Reverse(MergedBlock {
                    ts_ns,
                    seq,
                    raw: rewritten,
                }));
                self.cv.notify_all();
                true
            }
            _ => true,
        }
    }

    /// Pop up to `max_bytes` of complete 4-byte-aligned PCAPNG blocks ordered by timestamp,
    /// returning `(new_idbs_since_seen, epb_batch_with_watermark, closed)`.
    pub fn pop_batch(
        &self,
        seen_idbs: usize,
        max_bytes: usize,
        max_wait: Duration,
    ) -> (Vec<u8>, Vec<u8>, bool) {
        let deadline = Instant::now() + max_wait;
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        while !g.closed && g.heap.is_empty() && g.idbs.len() <= seen_idbs {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (ng, _) = self
                .cv
                .wait_timeout(g, deadline.saturating_duration_since(now))
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        }

        let mut new_idbs = Vec::new();
        if g.idbs.len() > seen_idbs {
            for idb in &g.idbs[seen_idbs..] {
                new_idbs.extend_from_slice(idb);
            }
        }

        let mut batch = Vec::new();
        let mut last_ts = None;
        while let Some(Reverse(top)) = g.heap.peek() {
            if !batch.is_empty() && batch.len() + top.raw.len() > max_bytes {
                break;
            }
            let Reverse(item) = g.heap.pop().unwrap();
            g.queued_bytes = g.queued_bytes.saturating_sub(item.raw.len());
            last_ts = Some(item.ts_ns);
            batch.extend_from_slice(&item.raw);
        }
        if let Some(ts) = last_ts {
            batch.extend_from_slice(&encode_rsys_custom_block(&RsysCustomBlock::Watermark {
                up_to_ns: ts,
            }));
            self.cv.notify_all();
        }
        (new_idbs, batch, g.closed)
    }
}

fn read_u16(b: &[u8], le: bool) -> u16 {
    let a: [u8; 2] = b[0..2].try_into().unwrap();
    if le {
        u16::from_le_bytes(a)
    } else {
        u16::from_be_bytes(a)
    }
}

fn read_u32(b: &[u8], le: bool) -> u32 {
    let a: [u8; 4] = b[0..4].try_into().unwrap();
    if le {
        u32::from_le_bytes(a)
    } else {
        u32::from_be_bytes(a)
    }
}

fn canonical_le_shb() -> Vec<u8> {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&MAGIC_LE.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(&u64::MAX.to_le_bytes());
    wrap_le_block(BLOCK_SHB, &body)
}

fn canonical_le_idb(linktype: u16, snaplen: u32, name: &str, tsresol: u8) -> Vec<u8> {
    let mut body = Vec::with_capacity(32 + name.len());
    body.extend_from_slice(&linktype.to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(&snaplen.to_le_bytes());
    push_le_opt(&mut body, 2, name.as_bytes());
    push_le_opt(&mut body, 9, &[tsresol]);
    push_le_opt(&mut body, 0, &[]);
    wrap_le_block(BLOCK_IDB, &body)
}

fn push_le_opt(body: &mut Vec<u8>, code: u16, val: &[u8]) {
    body.extend_from_slice(&code.to_le_bytes());
    body.extend_from_slice(&(val.len() as u16).to_le_bytes());
    body.extend_from_slice(val);
    while !body.len().is_multiple_of(4) {
        body.push(0);
    }
}

fn wrap_le_block(kind: u32, body: &[u8]) -> Vec<u8> {
    let total = (body.len() + 12) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(body);
    out.extend_from_slice(&total.to_le_bytes());
    out
}

fn parse_idb_meta(raw: &[u8], le: bool) -> (u16, u32, u8) {
    if raw.len() < 20 {
        return (1, 65535, 6);
    }
    let linktype = read_u16(&raw[8..10], le);
    let snaplen = read_u32(&raw[12..16], le);
    let mut tsresol = 6u8;
    let mut off = 16;
    let end = raw.len().saturating_sub(4);
    while off + 4 <= end {
        let code = read_u16(&raw[off..off + 2], le);
        let len = read_u16(&raw[off + 2..off + 4], le) as usize;
        off += 4;
        if code == 0 || off + len > end {
            break;
        }
        if code == 9 && len >= 1 {
            tsresol = raw[off];
        }
        off += (len + 3) & !3;
    }
    (linktype, snaplen, tsresol)
}

fn extract_idb_name(raw: &[u8], le: bool) -> Option<String> {
    if raw.len() < 20 {
        return None;
    }
    let mut off = 16;
    let end = raw.len().saturating_sub(4);
    while off + 4 <= end {
        let code = read_u16(&raw[off..off + 2], le);
        let len = read_u16(&raw[off + 2..off + 4], le) as usize;
        off += 4;
        if code == 0 || off + len > end {
            break;
        }
        if code == 2 && len > 0 {
            let s = String::from_utf8_lossy(&raw[off..off + len])
                .trim_end_matches('\0')
                .to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
        off += (len + 3) & !3;
    }
    None
}

fn rewrite_epb_to_le(raw: &[u8], le: bool, merged_if: u32, tsresol: u8) -> (u64, Vec<u8>) {
    let ts_hi = read_u32(&raw[12..16], le) as u64;
    let ts_lo = read_u32(&raw[16..20], le) as u64;
    let cap_len = read_u32(&raw[20..24], le);
    let orig_len = read_u32(&raw[24..28], le);
    let raw_ts = (ts_hi << 32) | ts_lo;
    let ts_ns = if tsresol & 0x80 == 0 {
        let exp = tsresol as u32;
        if exp <= 9 {
            raw_ts.saturating_mul(10u64.pow(9 - exp))
        } else {
            raw_ts / 10u64.pow((exp - 9).min(18))
        }
    } else {
        raw_ts
    };
    let pkt_end = (28 + cap_len as usize).min(raw.len().saturating_sub(4));
    let mut body = Vec::with_capacity(20 + (pkt_end - 28) + 4);
    body.extend_from_slice(&merged_if.to_le_bytes());
    body.extend_from_slice(&(ts_hi as u32).to_le_bytes());
    body.extend_from_slice(&(ts_lo as u32).to_le_bytes());
    body.extend_from_slice(&cap_len.to_le_bytes());
    body.extend_from_slice(&orig_len.to_le_bytes());
    body.extend_from_slice(&raw[28..pkt_end]);
    while !body.len().is_multiple_of(4) {
        body.push(0);
    }
    (ts_ns, wrap_le_block(BLOCK_EPB, &body))
}

// ---------------------------------------------------------------------------------------------
// RFC 6455 WebSocket framing + SHA-1 + Base64
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsOpcode {
    Text = 1,
    Binary = 2,
    Close = 8,
    Ping = 9,
    Pong = 10,
}

pub fn ws_write_frame<W: Write>(w: &mut W, opcode: WsOpcode, payload: &[u8]) -> io::Result<()> {
    let mut header = Vec::with_capacity(10);
    header.push(0x80 | (opcode as u8));
    let len = payload.len();
    if len < 126 {
        header.push(len as u8);
    } else if len <= u16::MAX as usize {
        header.push(126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    w.write_all(&header)?;
    w.write_all(payload)?;
    w.flush()
}

pub fn ws_read_frame<R: Read>(r: &mut R) -> io::Result<Option<(WsOpcode, Vec<u8>)>> {
    let mut hdr = [0u8; 2];
    match r.read_exact(&mut hdr) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let op_code = hdr[0] & 0x0f;
    let masked = (hdr[1] & 0x80) != 0;
    let len7 = (hdr[1] & 0x7f) as u64;
    let len: usize = if len7 < 126 {
        len7 as usize
    } else if len7 == 126 {
        let mut ext = [0u8; 2];
        r.read_exact(&mut ext)?;
        u16::from_be_bytes(ext) as usize
    } else {
        let mut ext = [0u8; 8];
        r.read_exact(&mut ext)?;
        u64::from_be_bytes(ext) as usize
    };
    let mask = if masked {
        let mut m = [0u8; 4];
        r.read_exact(&mut m)?;
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0u8; len];
    if len > 0 {
        r.read_exact(&mut payload)?;
    }
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i & 3];
        }
    }
    let op = match op_code {
        1 => WsOpcode::Text,
        2 => WsOpcode::Binary,
        8 => WsOpcode::Close,
        9 => WsOpcode::Ping,
        10 => WsOpcode::Pong,
        _ => WsOpcode::Binary,
    };
    Ok(Some((op, payload)))
}

pub fn ws_accept_key(sec_key: &str) -> String {
    let mut input = Vec::with_capacity(sec_key.len() + WS_GUID.len());
    input.extend_from_slice(sec_key.trim().as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    base64_encode(&sha1(&input))
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}
