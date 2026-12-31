//! End-to-end integration tests for `rsysdsl net-serve`:
//! - Static file serving + `--coop-coep` headers + `/health` + `--token` auth
//! - Multi-sensor `POST /ingest/<if>` timestamp min-heap merge + `/ws/sim` SHB/IDB late-joiner
//!   replay cache + `SyncCredit` backpressure blocking/resuming + `--feed-out`
//! - `/ws/control` bridge (`role=sim` <-> AI-agent client)

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sysml_net::feed::{
    encode_rsys_custom_block, FeedConfig, PcapNgFeeder, PortFeedConfig, RsysCustomBlock,
    SyncCredit, PCAPNG_CUSTOM_BLOCK,
};
use sysml_net::sim::LiveSim;

fn wrap_le(kind: u32, body: &[u8]) -> Vec<u8> {
    let total = (body.len() + 12) as u32;
    let mut b = Vec::with_capacity(total as usize);
    b.extend_from_slice(&kind.to_le_bytes());
    b.extend_from_slice(&total.to_le_bytes());
    b.extend_from_slice(body);
    b.extend_from_slice(&total.to_le_bytes());
    b
}

fn push_opt(body: &mut Vec<u8>, code: u16, val: &[u8]) {
    body.extend_from_slice(&code.to_le_bytes());
    body.extend_from_slice(&(val.len() as u16).to_le_bytes());
    body.extend_from_slice(val);
    while !body.len().is_multiple_of(4) {
        body.push(0);
    }
}

fn build_pcapng(if_name: &str, timestamps_ns: &[u64], payload_byte: u8) -> Vec<u8> {
    let mut out = Vec::new();
    let mut shb = Vec::new();
    shb.extend_from_slice(&0x1A2B_3C4Du32.to_le_bytes());
    shb.extend_from_slice(&1u16.to_le_bytes());
    shb.extend_from_slice(&0u16.to_le_bytes());
    shb.extend_from_slice(&u64::MAX.to_le_bytes());
    out.extend(wrap_le(0x0A0D_0D0A, &shb));

    let mut idb = Vec::new();
    idb.extend_from_slice(&1u16.to_le_bytes());
    idb.extend_from_slice(&0u16.to_le_bytes());
    idb.extend_from_slice(&65535u32.to_le_bytes());
    push_opt(&mut idb, 2, if_name.as_bytes());
    push_opt(&mut idb, 9, &[9]);
    push_opt(&mut idb, 0, &[]);
    out.extend(wrap_le(1, &idb));

    let mut frame = vec![payload_byte; 64];
    frame[0..6].copy_from_slice(&[0x01, 0x00, 0x5e, 0x00, 0x01, 0x01]);
    frame[6..12].copy_from_slice(&[0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0x01]);
    frame[12..14].copy_from_slice(&[0x08, 0x00]);
    for &ts in timestamps_ns {
        let mut epb = Vec::new();
        epb.extend_from_slice(&0u32.to_le_bytes());
        epb.extend_from_slice(&((ts >> 32) as u32).to_le_bytes());
        epb.extend_from_slice(&(ts as u32).to_le_bytes());
        epb.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        epb.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        epb.extend_from_slice(&frame);
        out.extend(wrap_le(6, &epb));
    }
    out
}

fn http_request(addr: &str, req: &[u8]) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(req).unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).unwrap();
    resp
}

fn ws_connect(addr: &str, path: &str) -> (BufReader<TcpStream>, TcpStream) {
    let mut s = TcpStream::connect(addr).unwrap();
    let _ = s.set_nodelay(true);
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut status_line = String::new();
    r.read_line(&mut status_line).unwrap();
    assert!(
        status_line.contains("101"),
        "expected 101 Switching Protocols, got: {status_line}"
    );
    loop {
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        if line == "\r\n" || line == "\n" || line.is_empty() {
            break;
        }
    }
    (r, s)
}

fn ws_send_masked(w: &mut TcpStream, opcode: u8, payload: &[u8]) {
    let mask = [0x12u8, 0x34, 0x56, 0x78];
    let mut frame = Vec::with_capacity(14 + payload.len());
    frame.push(0x80 | opcode);
    let len = payload.len();
    if len < 126 {
        frame.push(0x80 | (len as u8));
    } else if len <= u16::MAX as usize {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (i, &b) in payload.iter().enumerate() {
        frame.push(b ^ mask[i & 3]);
    }
    w.write_all(&frame).unwrap();
    w.flush().unwrap();
}

fn ws_recv_server_frame(r: &mut BufReader<TcpStream>) -> (u8, Vec<u8>) {
    let mut hdr = [0u8; 2];
    r.read_exact(&mut hdr).unwrap();
    let op = hdr[0] & 0x0f;
    let len7 = (hdr[1] & 0x7f) as u64;
    let len = if len7 < 126 {
        len7 as usize
    } else if len7 == 126 {
        let mut ext = [0u8; 2];
        r.read_exact(&mut ext).unwrap();
        u16::from_be_bytes(ext) as usize
    } else {
        let mut ext = [0u8; 8];
        r.read_exact(&mut ext).unwrap();
        u64::from_be_bytes(ext) as usize
    };
    let mut payload = vec![0u8; len];
    if len > 0 {
        r.read_exact(&mut payload).unwrap();
    }
    (op, payload)
}

fn extract_epb_timestamps(bytes: &[u8]) -> Vec<u64> {
    let mut out = Vec::new();
    let mut off = 0;
    while off + 12 <= bytes.len() {
        let kind = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        let len = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as usize;
        assert!(len >= 12 && off + len <= bytes.len());
        if kind == 6 && len >= 32 {
            let hi = u32::from_le_bytes(bytes[off + 12..off + 16].try_into().unwrap()) as u64;
            let lo = u32::from_le_bytes(bytes[off + 16..off + 20].try_into().unwrap()) as u64;
            out.push((hi << 32) | lo);
        }
        off += len;
    }
    out
}

#[test]
fn net_serve_http_ws_ingest_merge_cache_credit_and_control_bridge() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("index.html"), "<html>ok</html>").unwrap();
    let feed_out = tmp.path().join("out_ptp.pcapng");

    let mut child = Command::new(env!("CARGO_BIN_EXE_rsysdsl"))
        .args([
            "net-serve",
            "--bind",
            "127.0.0.1:0",
            "--dir",
            tmp.path().to_str().unwrap(),
            "--coop-coep",
            "--token",
            "secret123",
            "--feed-out",
            feed_out.to_str().unwrap(),
            "--batch-ms",
            "5",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdout_reader = BufReader::new(child.stdout.take().unwrap());
    let mut ready_line = String::new();
    stdout_reader.read_line(&mut ready_line).unwrap();
    let ready: serde_json::Value = serde_json::from_str(&ready_line).unwrap();
    let addr = ready["listening"].as_str().unwrap().to_string();

    // 1. Static file serving + COOP/COEP headers + /health
    let idx = http_request(&addr, b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(idx.contains("200 OK"));
    assert!(idx.contains("Cross-Origin-Opener-Policy: same-origin"));
    assert!(idx.contains("Cross-Origin-Embedder-Policy: require-corp"));
    assert!(idx.contains("<html>ok</html>"));

    // 2. Token auth enforced on /ingest/*
    let unauth = http_request(
        &addr,
        b"POST /ingest/cam0 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n",
    );
    assert!(unauth.contains("401 Unauthorized"));

    // 3. Ingest two sensor streams out of timestamp order -> verify min-heap merge
    let pcap_a = build_pcapng("cam0", &[3_000_000, 10_000_000], 0xaa);
    let pcap_b = build_pcapng("cam1", &[1_000_000, 5_000_000], 0xbb);
    let post_a = [
        format!(
            "POST /ingest/cam0?token=secret123 HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
            pcap_a.len()
        )
        .into_bytes(),
        pcap_a,
    ]
    .concat();
    let post_b = [
        format!(
            "POST /ingest/cam1 HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret123\r\nContent-Length: {}\r\n\r\n",
            pcap_b.len()
        )
        .into_bytes(),
        pcap_b,
    ]
    .concat();
    assert!(http_request(&addr, &post_a).contains("200 OK"));
    assert!(http_request(&addr, &post_b).contains("200 OK"));

    // 4. Connect /ws/sim: should receive SHB+2 IDBs preamble, then timestamp-sorted EPBs + Watermark
    let (mut sim_r, mut sim_w) = ws_connect(&addr, "/ws/sim?token=secret123");
    let (op1, preamble) = ws_recv_server_frame(&mut sim_r);
    assert_eq!(op1, 2); // binary
    assert_eq!(&preamble[0..4], &0x0A0D_0D0Au32.to_le_bytes());

    let (op2, batch) = ws_recv_server_frame(&mut sim_r);
    assert_eq!(op2, 2);
    let ts = extract_epb_timestamps(&batch);
    assert_eq!(ts, vec![1_000_000, 3_000_000, 5_000_000, 10_000_000]);
    assert!(
        batch
            .windows(4)
            .any(|w| w == PCAPNG_CUSTOM_BLOCK.to_le_bytes()),
        "expected RSYS Watermark custom block in merged WS batch"
    );

    // Send SyncCredit back from browser -> verifies credit reader + --feed-out persistence
    let credit = encode_rsys_custom_block(&RsysCustomBlock::SyncCredit(SyncCredit {
        consumed_bytes: 1024,
        free_bytes: 2 * 1024 * 1024,
        queued_frames: 0,
        sim_now_ns: 10_000_000,
        gm_tai_ns: 10_000_000,
        gm_rate_ratio: 1.0,
        replay_speed: 1.0,
    }));
    ws_send_masked(&mut sim_w, 2, &credit);
    std::thread::sleep(Duration::from_millis(40));
    let out_len = std::fs::metadata(&feed_out).unwrap().len();
    assert!(
        out_len >= credit.len() as u64,
        "expected --feed-out to record outbound SyncCredit bytes (got {out_len}, expected >= {})",
        credit.len()
    );
    drop(sim_r);
    drop(sim_w);

    // 5. Late-joiner / browser reload reconnects to /ws/sim -> still receives cached SHB + 2 IDBs
    let (mut reload_r, _reload_w) = ws_connect(&addr, "/ws/sim?token=secret123");
    let (op_reload, reload_preamble) = ws_recv_server_frame(&mut reload_r);
    assert_eq!(op_reload, 2);
    assert_eq!(&reload_preamble[0..4], &0x0A0D_0D0Au32.to_le_bytes());
    assert_eq!(reload_preamble, preamble);

    // 6. /ws/control bridge: sim tab registers with ?role=sim, AI agent sends command & receives reply
    let (mut sim_ctrl_r, mut sim_ctrl_w) =
        ws_connect(&addr, "/ws/control?role=sim&token=secret123");
    std::thread::sleep(Duration::from_millis(20));
    let (mut agent_r, mut agent_w) = ws_connect(&addr, "/ws/control?token=secret123");

    let sim_thread = std::thread::spawn(move || {
        let (op, req) = ws_recv_server_frame(&mut sim_ctrl_r);
        assert_eq!(op, 1);
        let req_str = String::from_utf8(req).unwrap();
        assert!(req_str.contains("\"hello\""));
        let reply = r#"{"v":1,"id":"a1","ok":true,"result":{"protocol":1}}"#;
        ws_send_masked(&mut sim_ctrl_w, 1, reply.as_bytes());
    });

    ws_send_masked(&mut agent_w, 1, br#"{"v":1,"id":"a1","op":"hello"}"#);
    let (op_resp, resp_bytes) = ws_recv_server_frame(&mut agent_r);
    assert_eq!(op_resp, 1);
    let resp_str = String::from_utf8(resp_bytes).unwrap();
    assert!(resp_str.contains("\"ok\":true"));
    sim_thread.join().unwrap();

    // 7. /health reflects merged IDBs
    let health = http_request(&addr, b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(health.contains("\"idbs\":2"));

    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn net_serve_ws_credit_backpressure_stalls_and_resumes() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rsysdsl"))
        .args([
            "net-serve",
            "--bind",
            "127.0.0.1:0",
            "--max-queue-bytes",
            "65536",
            "--batch-bytes",
            "4096",
            "--batch-ms",
            "5",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdout_reader = BufReader::new(child.stdout.take().unwrap());
    let mut ready_line = String::new();
    stdout_reader.read_line(&mut ready_line).unwrap();
    let ready: serde_json::Value = serde_json::from_str(&ready_line).unwrap();
    let addr = ready["listening"].as_str().unwrap().to_string();

    let (mut sim_r, mut sim_w) = ws_connect(&addr, "/ws/sim");
    // Read initial SHB preamble
    let (op0, _) = ws_recv_server_frame(&mut sim_r);
    assert_eq!(op0, 2);

    // Advertise 0 free_bytes -> server must pause sending new EPBs
    let stall_credit = encode_rsys_custom_block(&RsysCustomBlock::SyncCredit(SyncCredit {
        consumed_bytes: 0,
        free_bytes: 0,
        queued_frames: 4096,
        sim_now_ns: 0,
        gm_tai_ns: 0,
        gm_rate_ratio: 1.0,
        replay_speed: 0.1,
    }));
    ws_send_masked(&mut sim_w, 2, &stall_credit);
    std::thread::sleep(Duration::from_millis(30));

    // Ingest a small PCAPNG while stalled
    let pcap = build_pcapng("cam0", &[1_000_000, 2_000_000], 0xcc);
    let post = [
        format!(
            "POST /ingest/cam0 HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
            pcap.len()
        )
        .into_bytes(),
        pcap,
    ]
    .concat();
    assert!(http_request(&addr, &post).contains("200 OK"));

    // Confirm nothing arrives on /ws/sim while stalled
    sim_r
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(120)))
        .unwrap();
    let mut probe = [0u8; 2];
    match sim_r.read_exact(&mut probe) {
        Ok(()) => panic!(
            "expected read timeout while stalled by SyncCredit(free_bytes=0), but received bytes {probe:02x?}"
        ),
        Err(err) => assert!(
            err.kind() == std::io::ErrorKind::WouldBlock
                || err.kind() == std::io::ErrorKind::TimedOut,
            "expected read timeout while stalled by SyncCredit(free_bytes=0), got {err}"
        ),
    }

    // Grant credit -> server immediately resumes and delivers IDB + EPBs
    sim_r
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let resume_credit = encode_rsys_custom_block(&RsysCustomBlock::SyncCredit(SyncCredit {
        consumed_bytes: 0,
        free_bytes: 512 * 1024,
        queued_frames: 0,
        sim_now_ns: 0,
        gm_tai_ns: 0,
        gm_rate_ratio: 1.0,
        replay_speed: 1.0,
    }));
    ws_send_masked(&mut sim_w, 2, &resume_credit);

    let mut received_ts = Vec::new();
    for _ in 0..3 {
        let (op, frame) = ws_recv_server_frame(&mut sim_r);
        assert_eq!(op, 2);
        received_ts.extend(extract_epb_timestamps(&frame));
        if received_ts.len() >= 2 {
            break;
        }
    }
    assert_eq!(received_ts, vec![1_000_000, 2_000_000]);

    let _ = child.kill();
    let _ = child.wait();
}

// ---------------------------------------------------------------------------------------------
// End-to-end hardening: the consumer below is the real feeder and simulator over the socket, as
// the browser page runs them, so its credits are the ones the page would send.
// ---------------------------------------------------------------------------------------------

struct Server {
    child: std::process::Child,
    addr: String,
}

impl Server {
    fn start(args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rsysdsl"))
            .args(["net-serve", "--bind", "127.0.0.1:0"])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let ready: serde_json::Value = serde_json::from_str(&line).unwrap();
        let addr = ready["listening"].as_str().unwrap().to_string();
        Self { child, addr }
    }

    fn health(&self) -> serde_json::Value {
        let resp = http_request(&self.addr, b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n");
        serde_json::from_str(resp.split("\r\n\r\n").nth(1).unwrap()).unwrap()
    }

    fn wait_health(&self, what: &str, ok: impl Fn(&serde_json::Value) -> bool) {
        let start = Instant::now();
        while !ok(&self.health()) {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "never saw {what}: {}",
                self.health()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Open `POST /ingest/<if>` and leave the body open: a sensor that is still streaming.
    fn open_ingest(&self, if_name: &str) -> TcpStream {
        let mut s = TcpStream::connect(&self.addr).unwrap();
        s.write_all(
            format!(
                "POST /ingest/{if_name} HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n"
            )
            .as_bytes(),
        )
        .unwrap();
        s
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn send_chunk(s: &mut TcpStream, bytes: &[u8]) {
    s.write_all(format!("{:x}\r\n", bytes.len()).as_bytes())
        .unwrap();
    s.write_all(bytes).unwrap();
    s.write_all(b"\r\n").unwrap();
}

fn end_ingest(mut s: TcpStream) -> String {
    s.write_all(b"0\r\n\r\n").unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).unwrap();
    assert!(resp.contains("200 OK"), "{resp}");
    resp
}

/// SHB + IDB, then the frames alone, so that a test can send them apart.
fn split_pcapng(if_name: &str, ts: &[u64]) -> (Vec<u8>, Vec<u8>) {
    let all = build_pcapng(if_name, ts, 0x11);
    let head = build_pcapng(if_name, &[], 0x11).len();
    (all[..head].to_vec(), all[head..].to_vec())
}

/// The page: the real feeder and simulator behind `/ws/sim`.
struct Page {
    r: BufReader<TcpStream>,
    w: TcpStream,
    feeder: PcapNgFeeder,
    live: LiveSim,
    raw_ts: Vec<u64>,
}

impl Page {
    fn open(addr: &str, interfaces: &[&str]) -> Self {
        let (r, w) = ws_connect(addr, "/ws/sim");
        r.get_ref()
            .set_read_timeout(Some(Duration::from_millis(30)))
            .unwrap();
        let ports = interfaces
            .iter()
            .map(|name| PortFeedConfig {
                if_name: name.to_string(),
                node: "a1".into(),
                port: "eth".into(),
                mode: Default::default(),
                ptp: Default::default(),
                rewrite: None,
                default_pcp: 0,
            })
            .collect();
        let feeder = PcapNgFeeder::new(FeedConfig {
            ports,
            ..FeedConfig::default()
        })
        .unwrap();
        let mut page = Self {
            r,
            w,
            feeder,
            live: LiveSim::new(sysml_net::net::reference::baseline8()).unwrap(),
            raw_ts: Vec::new(),
        };
        page.send_credit(true);
        page
    }

    fn send_credit(&mut self, force: bool) {
        let tx = self.feeder.poll_tx_bytes(&self.live, 1.0, force);
        if !tx.is_empty() {
            ws_send_masked(&mut self.w, 2, &tx);
        }
    }

    /// Take one message if there is one. Decoding errors fail the test.
    fn receive(&mut self) -> bool {
        match self.r.fill_buf() {
            Ok(b) if !b.is_empty() => {}
            _ => return false,
        }
        self.r
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (op, payload) = ws_recv_server_frame(&mut self.r);
        self.r
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(30)))
            .unwrap();
        if op != 2 {
            return false;
        }
        self.raw_ts.extend(extract_epb_timestamps(&payload));
        self.feeder.push_bytes(&payload).expect("page decodes");
        self.send_credit(false);
        true
    }

    /// Consume everything received so far, as a running simulation does.
    fn consume(&mut self) {
        self.feeder.drain_into(&mut self.live, u64::MAX).unwrap();
        self.send_credit(false);
    }

    fn run_until_frames(&mut self, n: usize) {
        let start = Instant::now();
        while self.raw_ts.len() < n {
            self.receive();
            self.consume();
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "stuck at {} of {n} frames",
                self.raw_ts.len()
            );
        }
    }
}

fn assert_ordered(ts: &[u64]) {
    if let Some(i) = ts.windows(2).position(|w| w[1] < w[0]) {
        panic!("frame {} at {} follows {}", i + 1, ts[i + 1], ts[i]);
    }
}

/// Phase 4: slow consumer. The page stops reading its queue, the producer must stop too, nothing
/// may be dropped, and the page's own credits must start the flow again.
#[test]
fn stalled_page_pauses_the_producer_and_recovers_without_loss() {
    const FRAMES: usize = 20_000;
    let server = Server::start(&["--max-queue-bytes", "65536"]);
    let mut page = Page::open(&server.addr, &["cam0"]);

    let addr = server.addr.clone();
    let producer = std::thread::spawn(move || {
        let ts: Vec<u64> = (0..FRAMES as u64).map(|i| i * 1_000).collect();
        let body = build_pcapng("cam0", &ts, 0xcc);
        let head = format!(
            "POST /ingest/cam0 HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let mut s = TcpStream::connect(&addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        s.write_all(head.as_bytes()).unwrap();
        s.write_all(&body).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp
    });

    // Stalled: take what comes, simulate nothing.
    let mut quiet = 0;
    while quiet < 5 {
        quiet = if page.receive() { 0 } else { quiet + 1 };
    }
    let held = page.raw_ts.len();
    assert!(held > 0 && held < FRAMES, "{held} frames sent to a stall");
    assert_eq!(page.feeder.stats().packets_dropped_backpressure, 0);
    assert!(!producer.is_finished(), "the producer was not paused");
    let queued = server.health()["queued_bytes"].as_u64().unwrap();
    assert!(queued <= 65_536 + 128, "host queue grew to {queued} bytes");

    // Recovered: the simulation runs again. Nobody hands the server a credit from outside.
    page.run_until_frames(FRAMES);
    assert!(producer.join().unwrap().contains("200 OK"));
    let stats = page.feeder.stats();
    assert_eq!(stats.packets_dropped_backpressure, 0);
    assert_eq!(stats.packets_injected as usize, FRAMES);
    assert_ordered(&page.raw_ts);
}

/// Phase 4: reload mid-stream. The new page decodes from the replayed headers, gets the rest of
/// the feed, and is the one an agent's command reaches.
#[test]
fn page_reload_mid_stream_recovers_feed_and_control() {
    let server = Server::start(&[]);
    let mut sensor = server.open_ingest("cam0");
    let ts: Vec<u64> = (1..=100).map(|i| i * 1_000_000).collect();
    let (head, frames) = split_pcapng("cam0", &ts);
    let one = frames.len() / 100;

    let mut first = Page::open(&server.addr, &["cam0"]);
    let (_ctrl1_r, ctrl1_w) = ws_connect(&server.addr, "/ws/control?role=sim");
    send_chunk(&mut sensor, &head);
    send_chunk(&mut sensor, &frames[..40 * one]);
    first.run_until_frames(40);

    // Reload: the browser opens the new connections about when it drops the old ones.
    let mut second = Page::open(&server.addr, &["cam0"]);
    let (mut ctrl2_r, mut ctrl2_w) = ws_connect(&server.addr, "/ws/control?role=sim");
    drop(first);
    drop(ctrl1_w);
    std::thread::sleep(Duration::from_millis(50));

    send_chunk(&mut sensor, &frames[40 * one..]);
    second.run_until_frames(60);
    assert_eq!(second.raw_ts, ts[40..], "the new page gets the rest");
    assert_eq!(second.feeder.stats().packets_dropped_unmapped, 0);
    end_ingest(sensor);

    let page = std::thread::spawn(move || {
        let (_, req) = ws_recv_server_frame(&mut ctrl2_r);
        assert!(String::from_utf8(req).unwrap().contains("get_state"));
        ws_send_masked(&mut ctrl2_w, 1, br#"{"v":1,"id":"r1","ok":true}"#);
    });
    let (mut agent_r, mut agent_w) = ws_connect(&server.addr, "/ws/control");
    ws_send_masked(&mut agent_w, 1, br#"{"v":1,"id":"r1","op":"get_state"}"#);
    let (_, resp) = ws_recv_server_frame(&mut agent_r);
    let resp: serde_json::Value = serde_json::from_slice(&resp).unwrap();
    assert_eq!(resp["ok"], true, "{resp}");
    page.join().unwrap();
}

/// A page that is replaced must not go on taking frames from the one that replaced it.
#[test]
fn newest_page_gets_the_whole_feed() {
    let server = Server::start(&[]);
    let _old = Page::open(&server.addr, &["cam0"]);
    let mut new = Page::open(&server.addr, &["cam0"]);
    let ts: Vec<u64> = (1..=50).map(|i| i * 1_000_000).collect();
    let (head, frames) = split_pcapng("cam0", &ts);
    let mut sensor = server.open_ingest("cam0");
    send_chunk(&mut sensor, &head);
    for frame in frames.chunks(frames.len() / 50) {
        send_chunk(&mut sensor, frame);
        std::thread::sleep(Duration::from_millis(1));
    }
    new.run_until_frames(50);
    assert_eq!(new.raw_ts, ts);
    end_ingest(sensor);
}

/// Phase 4: sensors that stream at the same time but deliver at different moments still come out
/// in time order, and none is lost.
#[test]
fn concurrent_sensor_streams_merge_in_time_order() {
    let server = Server::start(&["--merge-hold-ms", "5000"]);
    let mut page = Page::open(&server.addr, &["cam0", "cam1", "lidar"]);
    let names = ["cam0", "cam1", "lidar"];
    let sensors: Vec<TcpStream> = names.iter().map(|n| server.open_ingest(n)).collect();
    server.wait_health("three open sensors", |h| h["ingest_open"] == 3);
    let producers: Vec<_> = sensors
        .into_iter()
        .enumerate()
        .map(|(k, mut s)| {
            std::thread::spawn(move || {
                let ts: Vec<u64> = (0..200)
                    .map(|i| 1_000_000 + i * 30_000 + k as u64)
                    .collect();
                let (head, frames) = split_pcapng("eth0", &ts);
                // Each sensor lags the one before it, in both start and rhythm.
                std::thread::sleep(Duration::from_millis(60 * k as u64));
                send_chunk(&mut s, &head);
                for part in frames.chunks(frames.len() / 200 * (7 + 6 * k)) {
                    send_chunk(&mut s, part);
                    std::thread::sleep(Duration::from_millis(1 + k as u64));
                }
                end_ingest(s);
            })
        })
        .collect();
    page.run_until_frames(600);
    for p in producers {
        p.join().unwrap();
    }
    assert_ordered(&page.raw_ts);
    let stats = page.feeder.stats();
    assert_eq!(stats.packets_injected, 600);
    // Every capture calls its interface eth0; the page knows them by their ingest names.
    assert_eq!(stats.packets_dropped_unmapped, 0);
    assert_eq!(server.health()["late_frames"], 0);
}

/// A sensor that is connected but silent delays the others by the hold, not for ever, and its
/// late frames keep the output in order.
#[test]
fn silent_sensor_does_not_hold_the_others_for_ever() {
    let server = Server::start(&["--merge-hold-ms", "50"]);
    let mut page = Page::open(&server.addr, &["cam0", "cam1"]);
    let mut silent = server.open_ingest("cam1");
    let mut talking = server.open_ingest("cam0");
    server.wait_health("two open sensors", |h| h["ingest_open"] == 2);
    let (head, frames) = split_pcapng("cam0", &[5_000_000, 6_000_000]);
    send_chunk(&mut talking, &head);
    send_chunk(&mut talking, &frames);
    page.run_until_frames(2);
    let (head, frames) = split_pcapng("cam1", &[1_000_000]);
    send_chunk(&mut silent, &head);
    send_chunk(&mut silent, &frames);
    page.run_until_frames(3);
    assert_ordered(&page.raw_ts);
    assert_eq!(server.health()["late_frames"], 1);
    end_ingest(silent);
    end_ingest(talking);
}

/// A full host queue must not deadlock the sensor whose frames the merge is waiting for.
#[test]
fn full_queue_still_admits_the_sensor_the_merge_waits_for() {
    let server = Server::start(&["--max-queue-bytes", "65536", "--merge-hold-ms", "60000"]);
    let mut page = Page::open(&server.addr, &["cam0", "cam1"]);
    let cam1 = server.open_ingest("cam1");
    let mut cam0 = server.open_ingest("cam0");
    server.wait_health("two open sensors", |h| h["ingest_open"] == 2);
    let ts: Vec<u64> = (0..2_000).map(|i| i * 1_000).collect();
    let stream = build_pcapng("cam0", &ts, 1);
    let fast = std::thread::spawn(move || {
        send_chunk(&mut cam0, &stream);
        end_ingest(cam0);
    });
    server.wait_health("a full queue", |h| {
        h["queued_bytes"].as_u64().unwrap() > 60_000
    });
    let mut cam1 = cam1;
    let late = std::thread::spawn(move || {
        send_chunk(&mut cam1, &build_pcapng("cam1", &ts, 2));
        end_ingest(cam1);
    });
    page.run_until_frames(4_000);
    fast.join().unwrap();
    late.join().unwrap();
    assert_ordered(&page.raw_ts);
}

/// Captures carry wall-clock time. The page's horizon must stay in simulation time, or the
/// simulation runs ahead of frames still on their way.
#[test]
fn wall_clock_captures_do_not_unlock_the_horizon() {
    let server = Server::start(&[]);
    let mut page = Page::open(&server.addr, &["cam0"]);
    let t0 = 1_767_225_637_000_000_000u64;
    let mut sensor = server.open_ingest("cam0");
    send_chunk(&mut sensor, &build_pcapng("cam0", &[t0, t0 + 2_000_000], 0));
    page.run_until_frames(2);
    // The next packet may have the time of the last one.
    assert_eq!(page.feeder.sim_horizon_ns(), 1_999_999);
    end_ingest(sensor);
}

/// A token is a URL parameter: the page percent-encodes it.
#[test]
fn token_is_percent_decoded() {
    let server = Server::start(&["--token", "a+b/c=="]);
    let get = |token: &str| {
        http_request(
            &server.addr,
            format!(
                "POST /ingest/cam0?token={token} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n"
            )
            .as_bytes(),
        )
    };
    assert!(get("a%2Bb%2Fc%3D%3D").contains("200 OK"));
    assert!(get("a%2Bb").contains("401"));
}

/// The answer to a page of `origin` that opens `path`.
fn status_for_page(addr: &str, path: &str, origin: &str) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let request = format!(
        "{path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: {origin}\r\nContent-Length: 0\r\n\
         Upgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    s.write_all(request.as_bytes()).unwrap();
    let mut status = String::new();
    BufReader::new(s).read_line(&mut status).unwrap();
    status.split(' ').nth(1).unwrap().to_string()
}

const DOORS: [&str; 3] = [
    "GET /ws/sim",
    "GET /ws/control?role=sim",
    "POST /ingest/cam0",
];

/// Any page open in the browser can reach a local server: only local pages get in.
#[test]
fn a_foreign_page_is_refused() {
    let server = Server::start(&["--allow-origin", "https://sim.example"]);
    let port = server.addr.rsplit(':').next().unwrap();
    // The third: a name that its owner pointed at this computer.
    let foreign = [
        "https://evil.example".to_string(),
        "null".to_string(),
        format!("http://evil.example:{port}"),
        "http://localhost.evil.example".to_string(),
        "http://127.0.0.1.evil.example".to_string(),
        "http://127.0.0.1@evil.example".to_string(),
    ];
    let local = [
        format!("http://{}", server.addr),
        "http://localhost:3000".to_string(),
        "http://[::1]:3000".to_string(),
        "https://sim.example".to_string(),
    ];
    for door in DOORS {
        for origin in &foreign {
            let status = status_for_page(&server.addr, door, origin);
            assert_eq!(status, "403", "{door} from {origin}");
        }
        for origin in &local {
            let status = status_for_page(&server.addr, door, origin);
            assert!(
                ["101", "200"].contains(&status.as_str()),
                "{door} from {origin}: {status}"
            );
        }
    }
}

/// Whoever knows the secret may come from anywhere.
#[test]
fn a_page_with_the_token_is_let_in() {
    let server = Server::start(&["--token", "s"]);
    let ask = |door| status_for_page(&server.addr, door, "https://elsewhere.example");
    assert_eq!(ask("GET /ws/control?token=s"), "101");
    assert_eq!(ask("GET /ws/control"), "401");
}
