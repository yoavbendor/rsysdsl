//! `rsysdsl net-serve`: local HTTP + WebSocket bridge for browser WASM network simulations.
//!
//! Endpoints:
//! - `GET /...`             static files from `--dir` (with optional `--coop-coep` headers)
//! - `GET /health`          JSON status (clients, queued bytes, merged IDBs, backpressure drops)
//! - `GET /ws/sim`          binary PCAPNG stream to WASM + inbound `SyncCredit` & outbound gPTP
//! - `GET /ws/control`      JSON AI-agent control bridge (`?role=sim` for browser, default agent)
//! - `POST /ingest/<if>`    online PCAPNG ingest per sensor interface, merged by timestamp
//!
//! One page consumes the feed: a page that connects (or reloads) takes it over from the one
//! before it, starting with the cached SHB and IDBs.
//!
//! Merge: a frame is sent once every open source has got as far as its timestamp, so streams that
//! deliver at different moments still come out in order. A source that stays silent holds the
//! others for `--merge-hold-ms` at most; what it sends later than that is moved up to the time
//! already reached and counted (`late_frames`).
//!
//! Backpressure:
//! - Browser WASM sends `SyncCredit` custom blocks back on `/ws/sim`.
//! - When the bytes sent but not consumed use up the page's advertised `free_bytes`, `/ws/sim`
//!   pauses sending; `PcapNgHub` fills to `--max-queue-bytes` and blocks upstream `/ingest/<if>` / `--feed`
//!   reads (propagating OS TCP/pipe backpressure to the producer's `write()`), unless
//!   `--drop-on-backpressure` is set.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use clap::Args;
use sysml_net::feed::{
    convert_timestamp_ns, encode_rsys_custom_block, parse_rsys_custom_block, RsysCustomBlock,
    PCAPNG_CUSTOM_BLOCK,
};

const BLOCK_SHB: u32 = 0x0A0D_0D0A;
const BLOCK_IDB: u32 = 0x0000_0001;
const BLOCK_EPB: u32 = 0x0000_0006;
const MAGIC_LE: u32 = 0x1A2B_3C4D;
const MAGIC_BE: u32 = 0x4D3C_2B1A;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// What a page takes before its first credit: below its default frame limit in minimum frames.
const INITIAL_CREDIT_WINDOW: u64 = 128 * 1024;
/// Do not send into less headroom than this (one jumbo frame), unless the page is empty.
const MIN_SEND_BYTES: u64 = 10 * 1024;
/// Largest PCAPNG block, WebSocket message or HTTP chunk accepted from a peer.
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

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

    /// Stream an initial PCAPNG file (or `-` for stdin) into `/ws/sim`. Its interfaces keep the
    /// names the file gives them.
    #[arg(long)]
    pub feed: Option<PathBuf>,

    /// Repeatable per-interface PCAPNG source (`IF=PATH`, e.g. `cam0=cam0.pcapng`), merged by
    /// timestamp. The interface is known as IF, whatever the file calls it.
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

    /// How long a connected sensor that sends nothing may hold back the frames of the others.
    #[arg(long, default_value_t = 200)]
    pub merge_hold_ms: u64,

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
        Duration::from_millis(args.merge_hold_ms),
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

    // Startup `--feed` / `--feed-if` producers. All are open before the first one is read, so
    // the merge waits for each of them.
    let mut producers = Vec::new();
    if let Some(path) = args.feed.clone() {
        producers.push((KEEP_IF_NAMES.to_string(), path));
    }
    for spec in &args.feed_if {
        let (if_name, path) = spec
            .split_once('=')
            .ok_or_else(|| format!("invalid --feed-if '{spec}': expected IF=PATH"))?;
        if if_name.trim().is_empty() {
            return Err(format!("invalid --feed-if '{spec}': empty interface name"));
        }
        producers.push((if_name.trim().to_string(), PathBuf::from(path.trim())));
    }
    for (_, path) in &producers {
        if path.as_os_str() != "-" && !path.exists() {
            return Err(format!("no such feed '{}'", path.display()));
        }
    }
    let producers: Vec<_> = producers
        .into_iter()
        .map(|(name, path)| (OpenSource::new(&hub, &name), path))
        .collect();
    for (source, path) in producers {
        thread::spawn(move || {
            if let Err(e) = stream_path_into_hub(&source, &path) {
                eprintln!("error: feed '{}': {e}", path.display());
            }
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

fn stream_path_into_hub(source: &OpenSource, path: &Path) -> Result<(), String> {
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
                    if !source.push(blk) {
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

/// Decode `%XX` in a URL parameter; anything malformed stays as it is.
fn percent_decode(raw: &str) -> String {
    let b = raw.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| raw.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query(raw: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        out.insert(percent_decode(k), percent_decode(v));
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
        let hub = state.hub.stats();
        let body = serde_json::json!({
            "ok": true,
            "sim_clients": state.sim_clients.load(Ordering::Relaxed),
            "ingest_open": hub.open_sources,
            "queued_bytes": hub.queued_bytes,
            "dropped_backpressure": hub.dropped_backpressure,
            "late_frames": hub.late_frames,
            "idbs": hub.idbs,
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
            let if_name = percent_decode(if_name.trim_matches('/'));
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
            return handle_ingest(reader, writer, &req, &if_name, &state);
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
        // Browsers ask for one on their own; a missing icon is not an error on the page.
        Err(_) if rel == "favicon.ico" => {
            return write_http_response(writer, 204, "No Content", "image/x-icon", b"", coop_coep);
        }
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

/// A request body: `Content-Length`, chunked (`curl -T -` from a live pipe), or up to the close.
struct BodyReader {
    inner: BufReader<TcpStream>,
    left: Option<u64>,
    chunked: bool,
}

impl BodyReader {
    fn new(inner: BufReader<TcpStream>, req: &HttpRequest) -> Self {
        let chunked = req
            .headers
            .get("transfer-encoding")
            .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        let left = if chunked {
            Some(0)
        } else {
            req.headers
                .get("content-length")
                .and_then(|v| v.parse::<u64>().ok())
        };
        Self {
            inner,
            left,
            chunked,
        }
    }

    /// The next chunk's size line; the CRLF that ends the chunk before it is skipped.
    fn next_chunk(&mut self) -> io::Result<u64> {
        let mut line = String::new();
        while line.trim().is_empty() {
            line.clear();
            if (&mut self.inner).take(1024).read_line(&mut line)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        let size = line.split(';').next().unwrap_or("").trim();
        u64::from_str_radix(size, 16)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP chunk size"))
    }
}

impl Read for BodyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.chunked && self.left == Some(0) {
            let n = self.next_chunk()?;
            self.left = Some(n);
            // The last chunk has size 0; from here on `left` stays 0 and the body has ended.
            self.chunked = n > 0;
        }
        let want = match self.left {
            Some(0) => return Ok(0),
            Some(left) => buf.len().min(usize::try_from(left).unwrap_or(usize::MAX)),
            None => buf.len(),
        };
        let n = self.inner.read(&mut buf[..want])?;
        if let Some(left) = self.left.as_mut() {
            *left -= n as u64;
        }
        Ok(n)
    }
}

fn handle_ingest(
    reader: BufReader<TcpStream>,
    mut writer: TcpStream,
    req: &HttpRequest,
    if_name: &str,
    state: &ServerState,
) -> io::Result<()> {
    if req
        .headers
        .get("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
    {
        writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    let source = OpenSource::new(&state.hub, if_name);
    let mut body = BodyReader::new(reader, req);
    let mut framer = PcapNgBlockFramer::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut blocks = 0u64;
    let mut bytes_in = 0u64;

    loop {
        let n = body.read(&mut buf)?;
        if n == 0 {
            break;
        }
        bytes_in += n as u64;
        let pushed = framer.push(&buf[..n]).and_then(|parsed| {
            for blk in parsed {
                blocks += 1;
                if !source.push(blk) {
                    return Err("the server is shutting down".into());
                }
            }
            Ok(())
        });
        if let Err(e) = pushed {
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
    drop(source);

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

/// Flow control towards one page. `sent` and `consumed` count the bytes of this connection, so a
/// credit that crosses a batch on the way does not hide that batch.
struct CreditState {
    free_bytes: u64,
    page_idle: bool,
    sent: u64,
    consumed: u64,
    closed: bool,
}

impl CreditState {
    /// Bytes that may be sent now, or `None` while the page has to catch up.
    fn allowance(&self) -> Option<usize> {
        let in_flight = self.sent.saturating_sub(self.consumed);
        let room = self.free_bytes.saturating_sub(in_flight);
        // An idle page gets a batch even into a small window, or it would wait for ever.
        let ok = room >= MIN_SEND_BYTES || (room > 0 && self.page_idle && in_flight == 0);
        ok.then_some(room as usize)
    }
}

fn handle_ws_sim(
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    req: &HttpRequest,
    state: Arc<ServerState>,
) -> io::Result<()> {
    let mut writer = writer;
    if !ws_handshake(req, &mut writer)? {
        return Ok(());
    }
    let socket = writer.try_clone()?;
    state.sim_clients.fetch_add(1, Ordering::Relaxed);
    let writer = Arc::new(Mutex::new(writer));

    // This page takes the feed over. The cached SHB and all IDBs come first, so a page that was
    // reloaded mid-stream decodes what follows.
    let (page, preamble, mut sent_idbs) = state.hub.attach_page();
    let credit = Arc::new((
        Mutex::new(CreditState {
            free_bytes: INITIAL_CREDIT_WINDOW,
            page_idle: true,
            sent: preamble.len() as u64,
            consumed: 0,
            closed: false,
        }),
        Condvar::new(),
    ));

    let r_credit = Arc::clone(&credit);
    let r_writer = Arc::clone(&writer);
    let r_feed_out = state.feed_out.clone();
    let reader_handle =
        thread::spawn(move || read_page_messages(reader, &r_writer, &r_credit, r_feed_out));

    let send = |bytes: &[u8]| {
        let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
        ws_write_frame(&mut *w, WsOpcode::Binary, bytes)
    };
    let batch_wait = Duration::from_millis(state.batch_ms);
    let mut open = send(&preamble).is_ok();
    // Credit-paced, block-boundary batched frames. Without credit nothing is taken from the hub,
    // which fills up and blocks the producers.
    while open {
        let allowed_bytes = {
            let (lock, cv) = &*credit;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if g.closed || !state.hub.is_current(page) {
                    break None;
                }
                if let Some(n) = g.allowance() {
                    break Some(n);
                }
                let (ng, _) = cv
                    .wait_timeout(g, Duration::from_millis(20))
                    .unwrap_or_else(|e| e.into_inner());
                g = ng;
            }
        };
        let Some(allowed_bytes) = allowed_bytes else {
            break;
        };

        let max_batch = state.batch_bytes.min(allowed_bytes);
        let Some(batch) = state.hub.pop_batch(page, sent_idbs, max_batch, batch_wait) else {
            break;
        };
        sent_idbs = batch.idb_count;
        for bytes in [&batch.new_idbs, &batch.frames] {
            if bytes.is_empty() {
                continue;
            }
            {
                let (lock, _) = &*credit;
                let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                g.sent += bytes.len() as u64;
            }
            open = open && send(bytes).is_ok();
        }
    }

    {
        let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
        let _ = ws_write_frame(&mut *w, WsOpcode::Close, &[]);
    }
    // Give the page a moment to answer the close, then let go of it either way.
    {
        let (lock, cv) = &*credit;
        let g = lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = cv.wait_timeout_while(g, Duration::from_secs(1), |g| !g.closed);
    }
    let _ = socket.shutdown(Shutdown::Both);
    let _ = reader_handle.join();
    state.sim_clients.fetch_sub(1, Ordering::Relaxed);
    Ok(())
}

/// Receive `SyncCredit` and outbound gPTP PCAPNG blocks from the page until it goes away.
fn read_page_messages(
    reader: BufReader<TcpStream>,
    writer: &Mutex<TcpStream>,
    credit: &(Mutex<CreditState>, Condvar),
    feed_out: Option<Arc<Mutex<io::BufWriter<File>>>>,
) {
    let (lock, cv) = credit;
    let mut messages = WsReader::new(reader);
    let mut framer = PcapNgBlockFramer::new();
    while let Ok(Some((op, payload))) = messages.next() {
        match op {
            WsOpcode::Binary => {
                if let Some(out_file) = &feed_out {
                    let mut f = out_file.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = f.write_all(&payload);
                    let _ = f.flush();
                }
                for blk in framer.push(&payload).unwrap_or_default() {
                    if blk.kind != PCAPNG_CUSTOM_BLOCK {
                        continue;
                    }
                    let body = &blk.raw[8..blk.raw.len() - 4];
                    if let Ok(Some(RsysCustomBlock::SyncCredit(c))) = parse_rsys_custom_block(body)
                    {
                        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                        g.free_bytes = c.free_bytes as u64;
                        g.page_idle = c.queued_frames == 0;
                        g.consumed = c.consumed_bytes;
                        cv.notify_all();
                    }
                }
            }
            WsOpcode::Ping => {
                let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
                let _ = ws_write_frame(&mut *w, WsOpcode::Pong, &payload);
            }
            WsOpcode::Close => break,
            _ => {}
        }
    }
    lock.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
    cv.notify_all();
}

// ---------------------------------------------------------------------------------------------
// `/ws/control` bridge (sim tab <-> AI-agent clients)
// ---------------------------------------------------------------------------------------------

type ControlJob = (String, mpsc::SyncSender<String>);

/// The attached page, with the number its registration got.
struct ControlBridge {
    sim: Mutex<(u64, Option<mpsc::Sender<ControlJob>>)>,
}

impl ControlBridge {
    fn new() -> Self {
        Self {
            sim: Mutex::new((0, None)),
        }
    }

    /// The newest page takes the agents' commands; the one before it is let go.
    fn register_sim(&self) -> (u64, mpsc::Receiver<ControlJob>) {
        let (tx, rx) = mpsc::channel();
        let mut g = self.sim.lock().unwrap_or_else(|e| e.into_inner());
        *g = (g.0 + 1, Some(tx));
        (g.0, rx)
    }

    /// Only the page that is still attached detaches: a reloaded page's old connection ends
    /// after the new one has registered.
    fn unregister_sim(&self, id: u64) {
        let mut g = self.sim.lock().unwrap_or_else(|e| e.into_inner());
        if g.0 == id {
            g.1 = None;
        }
    }

    fn forward(&self, req_json: String) -> String {
        // Errors carry the request's id, as the simulation's own answers do.
        let id = serde_json::from_str::<serde_json::Value>(&req_json)
            .ok()
            .and_then(|v| v["id"].as_str().map(str::to_string))
            .unwrap_or_default();
        let fail = |code: &str, message: &str| {
            serde_json::json!({
                "v": 1,
                "id": id,
                "ok": false,
                "error": { "code": code, "message": message }
            })
            .to_string()
        };
        let tx = self.sim.lock().unwrap_or_else(|e| e.into_inner()).1.clone();
        let Some(tx) = tx else {
            return fail(
                "no_sim_connected",
                "no browser simulation is currently attached to /ws/control?role=sim",
            );
        };
        let (rtx, rrx) = mpsc::sync_channel(1);
        let gone = || fail("sim_disconnected", "the simulation page went away");
        if tx.send((req_json, rtx)).is_err() {
            return gone();
        }
        drop(tx);
        match rrx.recv_timeout(Duration::from_secs(10)) {
            Ok(reply) => reply,
            Err(mpsc::RecvTimeoutError::Disconnected) => gone(),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                fail("timeout", "simulation did not reply within 10s")
            }
        }
    }
}

/// Hand agents' commands to the page one at a time until it goes away or is replaced.
fn serve_sim_control(
    messages: &mut WsReader<BufReader<TcpStream>>,
    writer: &mut TcpStream,
    jobs: &mpsc::Receiver<ControlJob>,
) {
    while let Ok((req_json, reply_tx)) = jobs.recv() {
        if ws_write_frame(writer, WsOpcode::Text, req_json.as_bytes()).is_err() {
            return;
        }
        loop {
            match messages.next() {
                Ok(Some((WsOpcode::Text, payload))) => {
                    let _ = reply_tx.send(String::from_utf8_lossy(&payload).into_owned());
                    break;
                }
                Ok(Some((WsOpcode::Ping, payload))) => {
                    let _ = ws_write_frame(writer, WsOpcode::Pong, &payload);
                }
                Ok(Some((WsOpcode::Pong, _))) => {}
                _ => return,
            }
        }
    }
}

fn handle_ws_control(
    reader: BufReader<TcpStream>,
    mut writer: TcpStream,
    req: &HttpRequest,
    state: Arc<ServerState>,
) -> io::Result<()> {
    if !ws_handshake(req, &mut writer)? {
        return Ok(());
    }
    let mut messages = WsReader::new(reader);
    if req.query.get("role").is_some_and(|r| r == "sim") {
        let (id, jobs) = state.ctrl_bridge.register_sim();
        serve_sim_control(&mut messages, &mut writer, &jobs);
        state.ctrl_bridge.unregister_sim(id);
        let _ = ws_write_frame(&mut writer, WsOpcode::Close, &[]);
        return Ok(());
    }

    // Agent client: each text frame is forwarded to the attached sim tab.
    while let Ok(Some((op, payload))) = messages.next() {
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
            if total < 12 || !total.is_multiple_of(4) || total > MAX_MESSAGE_BYTES {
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

/// Source name whose interfaces keep the names their capture gives them: `--feed` and
/// `POST /ingest/*`. Any other source is one sensor, and its interfaces are known by its name.
const KEEP_IF_NAMES: &str = "*";

/// How far one producer has got, for the merge.
struct Source {
    /// Open streams under this name.
    open: usize,
    /// Pushes waiting for room: such a source has frames, it is not silent.
    waiting: usize,
    last_ts_ns: Option<u64>,
    last_seen: Instant,
}

/// One interface of a source: its number in the merged stream and its timestamp format.
#[derive(Clone, Copy)]
struct SourceIf {
    merged_id: u32,
    tsresol: u8,
    tsoffset_s: i64,
}

struct HubInner {
    shb: Vec<u8>,
    idbs: Vec<Vec<u8>>,
    sources: HashMap<String, Source>,
    if_map: HashMap<(String, u32), SourceIf>,
    source_if_count: HashMap<String, u32>,
    heap: BinaryHeap<Reverse<MergedBlock>>,
    queued_bytes: usize,
    seq: u64,
    /// The page the feed goes to: the last one that attached.
    page: u64,
    /// Time of the last frame sent to that page.
    sent_ts_ns: u64,
    late_frames: u64,
    closed: bool,
}

impl HubInner {
    /// Whether an open source may still deliver a frame earlier than `ts_ns`.
    fn must_wait(&self, ts_ns: u64, hold: Duration) -> bool {
        self.sources.values().any(|s| {
            s.open > 0
                && s.last_ts_ns.is_none_or(|t| t < ts_ns)
                && (s.waiting > 0 || s.last_seen.elapsed() < hold)
        })
    }

    /// Whether the earliest queued frame can go.
    fn ready(&self, hold: Duration) -> bool {
        self.heap
            .peek()
            .is_some_and(|Reverse(top)| self.closed || !self.must_wait(top.ts_ns, hold))
    }

    /// Whether the merge is behind for lack of `source`'s frames: they get in even when the queue
    /// is full, as nothing leaves it without them.
    fn waits_for(&self, source: &str) -> bool {
        match (self.heap.peek(), self.sources.get(source)) {
            (None, _) => true,
            (Some(Reverse(top)), Some(s)) => s.last_ts_ns.is_none_or(|t| t < top.ts_ns),
            _ => false,
        }
    }

    /// The merged interface with this description, added if it is new.
    fn merged_if(&mut self, idb: Vec<u8>) -> u32 {
        let ix = self.idbs.iter().position(|b| *b == idb);
        ix.unwrap_or_else(|| {
            self.idbs.push(idb);
            self.idbs.len() - 1
        }) as u32
    }
}

pub struct HubStats {
    pub open_sources: usize,
    pub queued_bytes: usize,
    pub dropped_backpressure: u64,
    pub late_frames: u64,
    pub idbs: usize,
}

/// What [`PcapNgHub::pop_batch`] takes from the hub for a page.
pub struct Batch {
    pub new_idbs: Vec<u8>,
    /// Interfaces the page knows once it has `new_idbs`.
    pub idb_count: usize,
    pub frames: Vec<u8>,
}

/// Thread-safe PCAPNG header cache + bounded multi-stream timestamp merger. Everything it sends
/// is little-endian with nanosecond timestamps.
pub struct PcapNgHub {
    inner: Mutex<HubInner>,
    cv: Condvar,
    max_queue_bytes: usize,
    drop_on_backpressure: bool,
    merge_hold: Duration,
    dropped_backpressure: AtomicU64,
}

/// A producer's stream, open from its first request to its last block.
struct OpenSource {
    hub: Arc<PcapNgHub>,
    name: String,
}

impl OpenSource {
    fn new(hub: &Arc<PcapNgHub>, name: &str) -> Self {
        let mut g = hub.lock();
        let source = g.sources.entry(name.to_string()).or_insert(Source {
            open: 0,
            waiting: 0,
            last_ts_ns: None,
            last_seen: Instant::now(),
        });
        if source.open == 0 {
            source.last_ts_ns = None;
        }
        source.open += 1;
        source.last_seen = Instant::now();
        Self {
            hub: Arc::clone(hub),
            name: name.to_string(),
        }
    }

    fn push(&self, blk: RawPcapBlock) -> bool {
        self.hub.push_block(&self.name, blk)
    }
}

impl Drop for OpenSource {
    fn drop(&mut self) {
        let mut g = self.hub.lock();
        if let Some(s) = g.sources.get_mut(&self.name) {
            s.open -= 1;
            if s.open == 0 {
                g.sources.remove(&self.name);
            }
        }
        self.hub.cv.notify_all();
    }
}

impl PcapNgHub {
    pub fn new(max_queue_bytes: usize, drop_on_backpressure: bool, merge_hold: Duration) -> Self {
        Self {
            inner: Mutex::new(HubInner {
                shb: canonical_le_shb(),
                idbs: Vec::new(),
                sources: HashMap::new(),
                if_map: HashMap::new(),
                source_if_count: HashMap::new(),
                heap: BinaryHeap::new(),
                queued_bytes: 0,
                seq: 0,
                page: 0,
                sent_ts_ns: 0,
                late_frames: 0,
                closed: false,
            }),
            cv: Condvar::new(),
            max_queue_bytes,
            drop_on_backpressure,
            merge_hold,
            dropped_backpressure: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HubInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn close(&self) {
        self.lock().closed = true;
        self.cv.notify_all();
    }

    pub fn stats(&self) -> HubStats {
        let g = self.lock();
        HubStats {
            open_sources: g.sources.values().map(|s| s.open).sum(),
            queued_bytes: g.queued_bytes,
            dropped_backpressure: self.dropped_backpressure.load(Ordering::Relaxed),
            late_frames: g.late_frames,
            idbs: g.idbs.len(),
        }
    }

    /// Give the feed to a new page: its number, the SHB and IDBs so far, and how many IDBs those
    /// are. The page starts its own clock, so frames of any time can follow.
    pub fn attach_page(&self) -> (u64, Vec<u8>, usize) {
        let mut g = self.lock();
        g.page += 1;
        g.sent_ts_ns = 0;
        let mut header = g.shb.clone();
        for idb in &g.idbs {
            header.extend_from_slice(idb);
        }
        self.cv.notify_all();
        (g.page, header, g.idbs.len())
    }

    /// Whether `page` still has the feed.
    pub fn is_current(&self, page: u64) -> bool {
        self.lock().page == page
    }

    /// Push a parsed block from `source_name`. Blocks if the hub is full and
    /// `!drop_on_backpressure`; returns `false` if the hub was closed.
    pub fn push_block(&self, source_name: &str, blk: RawPcapBlock) -> bool {
        let mut g = self.lock();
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
                let count = g.source_if_count.entry(source_name.into()).or_insert(0);
                let local_id = *count;
                *count += 1;
                let meta = parse_idb_meta(&blk.raw, blk.le);
                let label = match (source_name, meta.name) {
                    (KEEP_IF_NAMES, Some(own)) => own,
                    _ => source_name.to_string(),
                };
                let merged_id = g.merged_if(canonical_le_idb(meta.linktype, meta.snaplen, &label));
                g.if_map.insert(
                    (source_name.to_string(), local_id),
                    SourceIf {
                        merged_id,
                        tsresol: meta.tsresol,
                        tsoffset_s: meta.tsoffset_s,
                    },
                );
                self.cv.notify_all();
                true
            }
            BLOCK_EPB => {
                if blk.raw.len() < 32 {
                    return true;
                }
                let local_if = read_u32(&blk.raw[8..12], blk.le);
                let key = (source_name.to_string(), local_if);
                let iface = match g.if_map.get(&key).copied() {
                    Some(v) => v,
                    None => {
                        // Synthesize a default Ethernet/ns IDB if producer omitted IDB.
                        let v = SourceIf {
                            merged_id: g.merged_if(canonical_le_idb(1, 65535, source_name)),
                            tsresol: 9,
                            tsoffset_s: 0,
                        };
                        g.if_map.insert(key, v);
                        v
                    }
                };
                let (ts_ns, raw) = rewrite_epb_to_le_ns(&blk.raw, blk.le, iface);
                self.enqueue(g, source_name, ts_ns, raw)
            }
            _ => true,
        }
    }

    fn enqueue(
        &self,
        mut g: MutexGuard<'_, HubInner>,
        source_name: &str,
        ts_ns: u64,
        raw: Vec<u8>,
    ) -> bool {
        let mut waiting = false;
        while !g.closed
            && g.queued_bytes + raw.len() > self.max_queue_bytes
            && !g.waits_for(source_name)
        {
            if self.drop_on_backpressure {
                self.dropped_backpressure.fetch_add(1, Ordering::Relaxed);
                return true;
            }
            if !waiting {
                waiting = true;
                if let Some(s) = g.sources.get_mut(source_name) {
                    s.waiting += 1;
                }
            }
            g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        if let Some(s) = g.sources.get_mut(source_name) {
            s.waiting -= usize::from(waiting);
            s.last_seen = Instant::now();
            s.last_ts_ns = s.last_ts_ns.max(Some(ts_ns));
        }
        if g.closed {
            return false;
        }
        g.seq += 1;
        let seq = g.seq;
        g.queued_bytes += raw.len();
        g.heap.push(Reverse(MergedBlock { ts_ns, seq, raw }));
        self.cv.notify_all();
        true
    }

    /// Take up to `max_bytes` of frames in time order for `page`, waiting up to `max_wait` for
    /// something to send. `None` once the page lost the feed or the hub closed and ran empty.
    pub fn pop_batch(
        &self,
        page: u64,
        seen_idbs: usize,
        max_bytes: usize,
        max_wait: Duration,
    ) -> Option<Batch> {
        let deadline = Instant::now() + max_wait;
        let mut g = self.lock();
        while !g.closed && g.page == page && g.idbs.len() <= seen_idbs && !g.ready(self.merge_hold)
        {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let (ng, _) = self
                .cv
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        }
        if g.page != page || (g.closed && g.heap.is_empty()) {
            return None;
        }

        let new_idbs = g.idbs[seen_idbs..].concat();
        let mut frames = Vec::new();
        while g.ready(self.merge_hold) {
            let next = g.heap.peek().map_or(0, |Reverse(top)| top.raw.len());
            if !frames.is_empty() && frames.len() + next > max_bytes {
                break;
            }
            let Some(Reverse(mut item)) = g.heap.pop() else {
                break;
            };
            g.queued_bytes = g.queued_bytes.saturating_sub(item.raw.len());
            if item.ts_ns < g.sent_ts_ns {
                g.late_frames += 1;
                set_epb_timestamp(&mut item.raw, g.sent_ts_ns);
            } else {
                g.sent_ts_ns = item.ts_ns;
            }
            frames.extend_from_slice(&item.raw);
        }
        if !frames.is_empty() {
            frames.extend_from_slice(&encode_rsys_custom_block(
                &RsysCustomBlock::CaptureWatermark {
                    up_to_ns: g.sent_ts_ns,
                },
            ));
            self.cv.notify_all();
        }
        Some(Batch {
            new_idbs,
            idb_count: g.idbs.len(),
            frames,
        })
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

fn canonical_le_idb(linktype: u16, snaplen: u32, name: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(32 + name.len());
    body.extend_from_slice(&linktype.to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(&snaplen.to_le_bytes());
    push_le_opt(&mut body, 2, name.as_bytes());
    push_le_opt(&mut body, 9, &[9]);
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

struct IdbMeta {
    linktype: u16,
    snaplen: u32,
    name: Option<String>,
    tsresol: u8,
    tsoffset_s: i64,
}

fn parse_idb_meta(raw: &[u8], le: bool) -> IdbMeta {
    let mut meta = IdbMeta {
        linktype: 1,
        snaplen: 65535,
        name: None,
        tsresol: 6,
        tsoffset_s: 0,
    };
    if raw.len() < 20 {
        return meta;
    }
    meta.linktype = read_u16(&raw[8..10], le);
    meta.snaplen = read_u32(&raw[12..16], le);
    let mut off = 16;
    let end = raw.len() - 4;
    while off + 4 <= end {
        let code = read_u16(&raw[off..off + 2], le);
        let len = read_u16(&raw[off + 2..off + 4], le) as usize;
        off += 4;
        if code == 0 || off + len > end {
            break;
        }
        let val = &raw[off..off + len];
        match code {
            2 => {
                let name = String::from_utf8_lossy(val);
                let name = name.trim_end_matches('\0');
                meta.name = (!name.is_empty()).then(|| name.to_string());
            }
            9 if len >= 1 => meta.tsresol = val[0],
            14 if len >= 8 => {
                let b: [u8; 8] = val[..8].try_into().unwrap();
                meta.tsoffset_s = if le {
                    i64::from_le_bytes(b)
                } else {
                    i64::from_be_bytes(b)
                };
            }
            _ => {}
        }
        off += (len + 3) & !3;
    }
    meta
}

/// The EPB for the merged stream, little-endian with its time in ns, and that time.
fn rewrite_epb_to_le_ns(raw: &[u8], le: bool, iface: SourceIf) -> (u64, Vec<u8>) {
    let ts_hi = read_u32(&raw[12..16], le) as u64;
    let ts_lo = read_u32(&raw[16..20], le) as u64;
    let cap_len = (read_u32(&raw[20..24], le) as usize).min(raw.len() - 32);
    let orig_len = read_u32(&raw[24..28], le);
    let ts_ns = convert_timestamp_ns((ts_hi << 32) | ts_lo, iface.tsresol, iface.tsoffset_s)
        .map_or(0, |ns| ns.clamp(0, u64::MAX as i128) as u64);
    let mut body = Vec::with_capacity(24 + cap_len);
    body.extend_from_slice(&iface.merged_id.to_le_bytes());
    body.extend_from_slice(&[0; 8]);
    body.extend_from_slice(&(cap_len as u32).to_le_bytes());
    body.extend_from_slice(&orig_len.to_le_bytes());
    body.extend_from_slice(&raw[28..28 + cap_len]);
    while !body.len().is_multiple_of(4) {
        body.push(0);
    }
    let mut block = wrap_le_block(BLOCK_EPB, &body);
    set_epb_timestamp(&mut block, ts_ns);
    (ts_ns, block)
}

fn set_epb_timestamp(block: &mut [u8], ts_ns: u64) {
    block[12..16].copy_from_slice(&((ts_ns >> 32) as u32).to_le_bytes());
    block[16..20].copy_from_slice(&(ts_ns as u32).to_le_bytes());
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

/// Reads whole WebSocket messages: fragments are joined, and control frames between them are
/// handed out as they come.
pub struct WsReader<R> {
    inner: R,
    partial: Option<(WsOpcode, Vec<u8>)>,
}

impl<R: Read> WsReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            partial: None,
        }
    }

    /// The next message, or `None` when the peer has closed the connection.
    pub fn next(&mut self) -> io::Result<Option<(WsOpcode, Vec<u8>)>> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
        loop {
            let mut hdr = [0u8; 2];
            match self.inner.read_exact(&mut hdr) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(e) => return Err(e),
            }
            let payload = self.payload(hdr[1])?;
            let op = match hdr[0] & 0x0f {
                0 => None,
                1 => Some(WsOpcode::Text),
                2 => Some(WsOpcode::Binary),
                8 => return Ok(Some((WsOpcode::Close, payload))),
                9 => return Ok(Some((WsOpcode::Ping, payload))),
                10 => return Ok(Some((WsOpcode::Pong, payload))),
                _ => return Err(bad("unknown WebSocket opcode")),
            };
            let message = match (op, self.partial.take()) {
                (Some(op), None) => (op, payload),
                (None, Some((op, mut start))) => {
                    start.extend_from_slice(&payload);
                    (op, start)
                }
                _ => return Err(bad("unexpected WebSocket fragment")),
            };
            if message.1.len() > MAX_MESSAGE_BYTES {
                return Err(bad("WebSocket message too large"));
            }
            if hdr[0] & 0x80 != 0 {
                return Ok(Some(message));
            }
            self.partial = Some(message);
        }
    }

    fn payload(&mut self, len_byte: u8) -> io::Result<Vec<u8>> {
        let len = match len_byte & 0x7f {
            126 => {
                let mut ext = [0u8; 2];
                self.inner.read_exact(&mut ext)?;
                u16::from_be_bytes(ext) as u64
            }
            127 => {
                let mut ext = [0u8; 8];
                self.inner.read_exact(&mut ext)?;
                u64::from_be_bytes(ext)
            }
            n => n as u64,
        };
        if len > MAX_MESSAGE_BYTES as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "WebSocket frame too large",
            ));
        }
        let mut mask = [0u8; 4];
        if len_byte & 0x80 != 0 {
            self.inner.read_exact(&mut mask)?;
        }
        let mut payload = vec![0u8; len as usize];
        self.inner.read_exact(&mut payload)?;
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
        Ok(payload)
    }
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
