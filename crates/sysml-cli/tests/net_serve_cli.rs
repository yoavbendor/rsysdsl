//! End-to-end integration tests for `rsysdsl net-serve`:
//! - Static file serving + `--coop-coep` headers + `/health` + `--token` auth
//! - Multi-sensor `POST /ingest/<if>` timestamp min-heap merge + `/ws/sim` SHB/IDB late-joiner
//!   replay cache + `SyncCredit` backpressure blocking/resuming + `--feed-out`
//! - `/ws/control` bridge (`role=sim` <-> AI-agent client)

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::Duration;

use sysml_net::feed::{encode_rsys_custom_block, RsysCustomBlock, SyncCredit, PCAPNG_CUSTOM_BLOCK};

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
