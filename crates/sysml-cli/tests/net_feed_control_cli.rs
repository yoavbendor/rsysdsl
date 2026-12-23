//! End-to-end CLI tests for `rsysdsl net-sim` native PCAPNG feed (`--feed`, `--feed-out`,
//! `--feed-map`, `--feed-mode`, `--speed`) and JSON-lines control (`--control stdio|tcp|unix`).

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rsysdsl"))
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn ref_sysml() -> PathBuf {
    workspace_root().join("crates/sysml-net/sysml/NetSensorsRef.sysml")
}

fn build_test_pcapng(if_name: &str, dst_mac: [u8; 6], timestamps_ns: &[u64]) -> Vec<u8> {
    fn wrap(kind: u32, body: &[u8]) -> Vec<u8> {
        let len = (body.len() + 12) as u32;
        let mut b = Vec::with_capacity(len as usize);
        b.extend_from_slice(&kind.to_le_bytes());
        b.extend_from_slice(&len.to_le_bytes());
        b.extend_from_slice(body);
        b.extend_from_slice(&len.to_le_bytes());
        b
    }
    fn opt(body: &mut Vec<u8>, code: u16, val: &[u8]) {
        body.extend_from_slice(&code.to_le_bytes());
        body.extend_from_slice(&(val.len() as u16).to_le_bytes());
        body.extend_from_slice(val);
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
    }
    let mut out = Vec::new();
    // SHB
    let mut shb = Vec::new();
    shb.extend_from_slice(&0x1A2B_3C4Du32.to_le_bytes());
    shb.extend_from_slice(&1u16.to_le_bytes());
    shb.extend_from_slice(&0u16.to_le_bytes());
    shb.extend_from_slice(&u64::MAX.to_le_bytes());
    out.extend(wrap(0x0A0D_0D0A, &shb));
    // IDB
    let mut idb = Vec::new();
    idb.extend_from_slice(&1u16.to_le_bytes()); // Ethernet
    idb.extend_from_slice(&0u16.to_le_bytes());
    idb.extend_from_slice(&0u32.to_le_bytes());
    opt(&mut idb, 2, if_name.as_bytes());
    opt(&mut idb, 9, &[9]); // decimal ns
    opt(&mut idb, 0, &[]);
    out.extend(wrap(1, &idb));
    // EPBs
    let mut frame = vec![0u8; 64];
    frame[0..6].copy_from_slice(&dst_mac);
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
        while epb.len() % 4 != 0 {
            epb.push(0);
        }
        out.extend(wrap(6, &epb));
    }
    out
}

#[test]
fn net_sim_file_feed_replace_and_feed_out_pcapng() {
    let dir = tempfile::tempdir().unwrap();
    let in_pcap = dir.path().join("in.pcapng");
    let out_pcap = dir.path().join("out.pcapng");
    // Multicast dst MAC reaches end stations across baseline8's L2-less bridges.
    let bytes = build_test_pcapng(
        "a1.eth",
        [0x01, 0x00, 0x5e, 0x01, 0x02, 0x03],
        &[1_000_000, 20_000_000],
    );
    fs::write(&in_pcap, &bytes).unwrap();

    let out = Command::new(bin_path())
        .args([
            "net-sim",
            ref_sysml().to_str().unwrap(),
            "--set",
            "sim.duration=0.05",
            "--set",
            "sim.warmup=0",
            "--feed",
            in_pcap.to_str().unwrap(),
            "--feed-map",
            "a1.eth=a1.eth",
            "--feed-mode",
            "replace",
            "--feed-out",
            out_pcap.to_str().unwrap(),
        ])
        .current_dir(workspace_root())
        .output()
        .expect("run rsysdsl net-sim --feed");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let summary: Value = serde_json::from_slice(&out.stdout).expect("summary JSON");
    assert!(
        summary["external_delivered"].as_u64().unwrap() >= 2,
        "expected external frames delivered: {summary}"
    );
    let sa1 = summary["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "sa1")
        .unwrap();
    assert_eq!(sa1["frames_released"].as_u64().unwrap(), 0);

    let out_bytes = fs::read(&out_pcap).expect("read --feed-out");
    assert!(out_bytes.len() >= 28);
    assert_eq!(&out_bytes[0..4], &0x0A0D_0D0Au32.to_le_bytes());
}

#[test]
fn net_sim_stdin_pipe_feed_overlay_mode() {
    let bytes = build_test_pcapng("a1.eth", [0x01, 0x00, 0x5e, 0x01, 0x02, 0x04], &[2_000_000]);
    let mut child = Command::new(bin_path())
        .args([
            "net-sim",
            ref_sysml().to_str().unwrap(),
            "--set",
            "sim.duration=0.15",
            "--set",
            "sim.warmup=0",
            "--feed",
            "-",
            "--feed-map",
            "a1.eth=a1.eth",
            "--feed-mode",
            "overlay",
            "--feed-ptp",
            "ignore",
        ])
        .current_dir(workspace_root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rsysdsl net-sim --feed -");
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let summary: Value = serde_json::from_slice(&out.stdout).expect("summary JSON");
    assert!(summary["external_delivered"].as_u64().unwrap() >= 1);
    let sa1 = summary["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "sa1")
        .unwrap();
    assert!(
        sa1["frames_released"].as_u64().unwrap() > 0,
        "overlay mode should preserve synthetic sa1 stream"
    );
}

#[test]
fn net_sim_control_stdio_json_lines() {
    let script = concat!(
        "{\"v\":1,\"id\":\"1\",\"op\":\"hello\"}\n",
        "{\"v\":1,\"id\":\"2\",\"op\":\"get_schema\"}\n",
        "{\"v\":1,\"id\":\"3\",\"op\":\"patch\",\"ops\":[{\"op\":\"set\",\"path\":\"links.trunk.bit_error_rate\",\"value\":1e-6}]}\n",
        "{\"v\":1,\"id\":\"4\",\"op\":\"step\",\"dt_s\":0.01}\n",
        "{\"v\":1,\"id\":\"5\",\"op\":\"stop\"}\n"
    );
    let mut child = Command::new(bin_path())
        .args([
            "net-sim",
            ref_sysml().to_str().unwrap(),
            "--set",
            "sim.duration=0.2",
            "--set",
            "sim.warmup=0",
            "--control",
            "stdio",
            "--start-paused",
        ])
        .current_dir(workspace_root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rsysdsl net-sim --control stdio");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    let responses: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("valid JSON line"))
        .collect();
    assert_eq!(responses.len(), 5, "stdout: {stdout}");
    for (i, r) in responses.iter().enumerate() {
        assert_eq!(r["ok"], true, "response {i} failed: {r}");
    }
    assert!(responses[3]["now_s"].as_f64().unwrap() >= 0.009);
}

#[test]
fn net_sim_control_tcp_socket() {
    let mut child = Command::new(bin_path())
        .args([
            "net-sim",
            ref_sysml().to_str().unwrap(),
            "--set",
            "sim.duration=0.2",
            "--set",
            "sim.warmup=0",
            "--control",
            "tcp:127.0.0.1:0",
            "--start-paused",
        ])
        .current_dir(workspace_root())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rsysdsl net-sim --control tcp");

    let stderr = child.stderr.take().unwrap();
    let mut err_reader = BufReader::new(stderr);
    let mut addr = None;
    let mut line = String::new();
    while err_reader.read_line(&mut line).unwrap_or(0) > 0 {
        if let Some(rest) = line.trim().strip_prefix("control listening on tcp:") {
            addr = Some(rest.to_string());
            break;
        }
        line.clear();
    }
    let addr = addr.expect("did not see control listening on tcp:...");
    let mut stream = TcpStream::connect(&addr).expect("connect to control tcp");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut sock_reader = BufReader::new(stream.try_clone().unwrap());

    for cmd in [
        r#"{"v":1,"id":"t1","op":"hello"}"#,
        r#"{"v":1,"id":"t2","op":"step","dt_s":0.01}"#,
        r#"{"v":1,"id":"t3","op":"stop"}"#,
    ] {
        writeln!(stream, "{cmd}").unwrap();
        stream.flush().unwrap();
        let mut resp_line = String::new();
        sock_reader.read_line(&mut resp_line).unwrap();
        let resp: Value = serde_json::from_str(&resp_line).unwrap();
        assert_eq!(resp["ok"], true, "cmd {cmd} failed: {resp}");
    }
    drop(sock_reader);
    drop(stream);

    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let summary: Value = serde_json::from_slice(&out.stdout).expect("summary JSON");
    assert_eq!(summary["system"], "baseline8");
}

#[cfg(unix)]
#[test]
fn net_sim_control_unix_socket_and_cleanup() {
    use std::os::unix::net::UnixStream;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("ctrl.sock");
    let mut child = Command::new(bin_path())
        .args([
            "net-sim",
            ref_sysml().to_str().unwrap(),
            "--set",
            "sim.duration=0.2",
            "--set",
            "sim.warmup=0",
            "--control",
            &format!("unix:{}", sock_path.display()),
            "--start-paused",
        ])
        .current_dir(workspace_root())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rsysdsl net-sim --control unix");

    let stderr = child.stderr.take().unwrap();
    let mut err_reader = BufReader::new(stderr);
    let mut ready = false;
    let mut line = String::new();
    while err_reader.read_line(&mut line).unwrap_or(0) > 0 {
        if line.contains("control listening on unix:") {
            ready = true;
            break;
        }
        line.clear();
    }
    assert!(ready, "did not see unix control listening message");
    let mut stream = UnixStream::connect(&sock_path).expect("connect to control unix socket");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut sock_reader = BufReader::new(stream.try_clone().unwrap());

    for cmd in [
        r#"{"v":1,"id":"u1","op":"get_state"}"#,
        r#"{"v":1,"id":"u2","op":"stop"}"#,
    ] {
        writeln!(stream, "{cmd}").unwrap();
        stream.flush().unwrap();
        let mut resp_line = String::new();
        sock_reader.read_line(&mut resp_line).unwrap();
        let resp: Value = serde_json::from_str(&resp_line).unwrap();
        assert_eq!(resp["ok"], true, "cmd {cmd} failed: {resp}");
    }
    drop(sock_reader);
    drop(stream);

    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(
        !sock_path.exists(),
        "unix socket file should be cleaned up on exit"
    );
}

#[test]
fn net_sim_rejects_invalid_feed_and_control_flags() {
    let sysml = ref_sysml();
    let s = sysml.to_str().unwrap();
    for args in [
        vec![
            "net-sim",
            s,
            "--control",
            "stdio",
            "--feed",
            "-",
            "--feed-map",
            "a1.eth=a1.eth",
        ],
        vec!["net-sim", s, "--feed", "/nonexistent.pcapng"], // missing --feed-map
        vec![
            "net-sim",
            s,
            "--feed",
            "/nonexistent.pcapng",
            "--feed-map",
            "badmap",
        ],
        vec!["net-sim", s, "--control", "unknown:123"],
        vec!["net-sim", s, "--speed", "-1"],
    ] {
        let out = Command::new(bin_path())
            .args(&args)
            .current_dir(workspace_root())
            .output()
            .expect("run invalid net-sim args");
        assert!(
            !out.status.success(),
            "expected failure for args {args:?}, got success"
        );
    }
}
