//! End-to-end CLI tests for `rsysdsl net-sim` native PCAPNG feed (`--feed`, `--feed-out`,
//! `--feed-map`, `--feed-mode`, `--speed`) and JSON-lines control (`--control stdio|tcp|unix`).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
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

/// Any page open in the browser can post to a local port. Its commands must not be carried out.
#[test]
fn a_web_page_cannot_control_a_run() {
    let (mut child, addr) = spawn_with_tcp_control(&[], Stdio::null());
    let mut page = TcpStream::connect(&addr).unwrap();
    page.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let body = r#"{"v":1,"id":"x","op":"stop"}"#;
    let request = format!("POST / HTTP/1.1\r\nOrigin: https://evil.example\r\n\r\n{body}\n");
    page.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    // The end of the stream or a reset: closed either way.
    let _ = page.read_to_string(&mut answer);
    assert_eq!(answer, "");
    Agent::connect(&addr, "agent").ask(r#""op":"stop""#);
    child.wait().unwrap();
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

/// Start `net-sim` paused with a TCP control port and return it with the port's address.
fn spawn_with_tcp_control(extra: &[&str], stdin: Stdio) -> (std::process::Child, String) {
    let mut child = Command::new(bin_path())
        .args([
            "net-sim",
            ref_sysml().to_str().unwrap(),
            "--set",
            "sim.warmup=0",
            "--control",
            "tcp:127.0.0.1:0",
            "--start-paused",
        ])
        .args(extra)
        .current_dir(workspace_root())
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut err = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    while err.read_line(&mut line).unwrap() > 0 {
        if let Some(addr) = line.trim().strip_prefix("control listening on tcp:") {
            let addr = addr.to_string();
            // Keep the pipe open and empty for the rest of the run.
            std::thread::spawn(move || std::io::copy(&mut err, &mut std::io::sink()));
            return (child, addr);
        }
        line.clear();
    }
    let status = child.wait();
    panic!("no control address: {status:?}");
}

struct Agent {
    r: BufReader<TcpStream>,
    w: TcpStream,
    n: usize,
    name: &'static str,
}

impl Agent {
    fn connect(addr: &str, name: &'static str) -> Self {
        let w = TcpStream::connect(addr).unwrap();
        // A patch is checked before it is answered: 3 s in a debug build, more on a busy machine.
        w.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        Self {
            r: BufReader::new(w.try_clone().unwrap()),
            w,
            n: 0,
            name,
        }
    }

    /// Send a command and return its answer, which must be the one to this command.
    fn ask(&mut self, body: &str) -> Value {
        self.n += 1;
        let id = format!("{}-{}", self.name, self.n);
        let request = format!("{{\"v\":1,\"id\":\"{id}\",{body}}}\n");
        self.w.write_all(request.as_bytes()).unwrap();
        let mut line = String::new();
        self.r.read_line(&mut line).unwrap();
        let resp: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(resp["id"], id, "{resp}");
        assert_eq!(resp["ok"], true, "{resp}");
        resp
    }
}

/// Phase 4: two agents inspect and change the run while a sensor streams into it.
#[test]
fn agents_control_a_run_while_a_live_feed_streams() {
    let (mut child, addr) = spawn_with_tcp_control(
        &[
            "--set",
            "sim.duration=60",
            "--feed",
            "-",
            "--feed-map",
            "a1.eth=a1.eth",
            "--speed",
            "1",
        ],
        Stdio::piped(),
    );
    let mut sensor = child.stdin.take().unwrap();
    let (done, stop) = std::sync::mpsc::channel::<()>();
    // One frame per simulated millisecond, about as fast as the clock, until the agents are done.
    let producer = std::thread::spawn(move || {
        let dst = [0x01, 0x00, 0x5e, 0x01, 0x02, 0x03];
        let head = build_test_pcapng("a1.eth", dst, &[]);
        sensor.write_all(&head).unwrap();
        let mut frames = 0;
        while stop.try_recv().is_err() {
            let ts: Vec<u64> = (frames..frames + 5).map(|i| i * 1_000_000).collect();
            frames += 5;
            // Split anywhere: the reads do not follow the blocks.
            for part in build_test_pcapng("a1.eth", dst, &ts)[head.len()..].chunks(217) {
                sensor.write_all(part).unwrap();
                sensor.flush().unwrap();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        frames
    });
    let mut agent = Agent::connect(&addr, "patcher");
    let mut watcher = Agent::connect(&addr, "watcher");
    let revision = agent.ask(r#""op":"resume""#)["revision"].as_u64().unwrap();
    let (seen, sees) = std::sync::mpsc::channel::<()>();
    let watch = std::thread::spawn(move || {
        let (mut last, mut injected) = (0.0, 0);
        loop {
            let state = watcher.ask(r#""op":"get_state""#)["result"].clone();
            let now = state["now_s"].as_f64().unwrap();
            assert!(now >= last, "time went back: {last} -> {now}");
            last = now;
            // A frame is never late: the run stays behind what the feed has delivered.
            if state["feed"]["eof"] == true {
                break;
            }
            let horizon = state["feed"]["watermark_ns"].as_f64().unwrap() * 1e-9;
            assert!(
                now <= horizon + 1e-9,
                "{now} is ahead of the feed ({horizon})"
            );
            let frames = state["feed"]["packets_injected"].as_u64().unwrap();
            if frames > injected {
                injected = frames;
                let _ = seen.send(());
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        watcher
    });
    for i in 1..=2 {
        std::thread::sleep(Duration::from_millis(50));
        let resp = agent.ask(&format!(
            r#""op":"patch","ops":[{{"op":"set","path":"links.trunk.bit_error_rate","value":{i}e-9}}]"#
        ));
        assert_eq!(resp["result"]["restarted"], false);
        assert_eq!(resp["revision"], revision + i);
    }
    // The feed goes on until it was watched while it streamed.
    for _ in 0..4 {
        let seen = sees.recv_timeout(Duration::from_secs(30));
        seen.expect("frames arrive while the feed streams");
    }
    done.send(()).unwrap();
    let frames = producer.join().unwrap();
    let mut watcher = watch.join().unwrap();
    // On a busy machine the run is slower than the clock: it has to go on, not to be there in time.
    let (mut last, mut moved_at) = (0.0, std::time::Instant::now());
    let state = loop {
        let state = watcher.ask(r#""op":"get_state""#)["result"].clone();
        if state["feed"]["packets_injected"] == frames {
            break state;
        }
        let now = state["now_s"].as_f64().unwrap();
        if now > last {
            (last, moved_at) = (now, std::time::Instant::now());
        }
        let is_moving = moved_at.elapsed() < Duration::from_secs(10);
        assert!(is_moving && now < 60.0, "{state}");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(state["feed"]["packets_dropped_backpressure"], 0);
    assert_eq!(state["changes"].as_array().unwrap().len(), 2);
    watcher.ask(r#""op":"stop""#);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
}

/// After a restart the run goes on at its speed from 0; it must not race to where it was.
#[test]
fn reset_starts_the_pacing_again() {
    let (mut child, addr) =
        spawn_with_tcp_control(&["--set", "sim.duration=60", "--speed", "1"], Stdio::null());
    let mut agent = Agent::connect(&addr, "a");
    agent.ask(r#""op":"resume""#);
    std::thread::sleep(Duration::from_millis(700));
    agent.ask(r#""op":"reset""#);
    std::thread::sleep(Duration::from_millis(100));
    let now = agent.ask(r#""op":"get_state""#)["now_s"].as_f64().unwrap();
    assert!(now < 0.5, "{now} s after 0.1 s");
    agent.ask(r#""op":"stop""#);
    assert!(child.wait().unwrap().success());
}

/// The documented client works against a native run over TCP and a Unix socket.
#[test]
fn python_agent_example_drives_a_native_run() {
    let example = workspace_root().join("examples/network_live/agent_control_example.py");
    let run = |address: &str| {
        let out = Command::new("python3")
            .arg(&example)
            .args([address, "--link", "trunk", "--stop"])
            .output()
            .expect("python3");
        let text = String::from_utf8(out.stdout).unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{text}{err}");
        assert!(text.contains("links.trunk.bit_error_rate = 1e-06: restart needed: False"));
        assert!(text.contains("stepped 0.000 s -> 0.100 s"), "{text}");
        assert!(text.contains("running at speed 1, revision 1"), "{text}");
    };
    let (mut child, addr) = spawn_with_tcp_control(&[], Stdio::null());
    run(&format!("tcp:{addr}"));
    assert!(child.wait().unwrap().success());

    #[cfg(unix)]
    {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("sim.sock");
        let endpoint = format!("unix:{}", sock.display());
        let mut child = Command::new(bin_path())
            .args(["net-sim", ref_sysml().to_str().unwrap(), "--start-paused"])
            .args(["--control", &endpoint])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..500 {
            if sock.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        run(&endpoint);
        assert!(child.wait().unwrap().success());
    }
}

type WriteFeed<'a> = &'a dyn Fn(&mut dyn Write);

/// `net-sim` for 0.1 s with `extra`. Returns every state change, the summary and the messages.
fn run_to_log(out: &Path, extra: &[&str], stdin: Option<WriteFeed>) -> [String; 3] {
    let mut child = Command::new(bin_path())
        .args(["net-sim", ref_sysml().to_str().unwrap()])
        .args(["--set", "sim.duration=0.1", "--set", "sim.warmup=0"])
        .args(["--out", out.to_str().unwrap()])
        .args(extra)
        .current_dir(workspace_root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    if let Some(write) = stdin {
        write(&mut pipe);
    }
    drop(pipe);
    let done = child.wait_with_output().unwrap();
    let messages = String::from_utf8(done.stderr).unwrap();
    assert!(done.status.success(), "{messages}");
    let summary = String::from_utf8(done.stdout).unwrap();
    [without_header(out), summary, messages]
}

/// The lines of a run's file, without the first: it repeats the options of the command.
fn without_header(run: &Path) -> String {
    let text = fs::read_to_string(run).unwrap();
    text.split_once('\n').unwrap().1.to_string()
}

/// The result does not depend on how fast the feed comes, nor on the pace of the run.
#[test]
fn a_slow_feed_and_a_paced_run_give_the_same_run() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("in.pcapng");
    // Every third packet is 0.4 ms late in the capture, one is 5 ms late.
    let late = |i: u64| match i {
        40 => 5_000_000,
        i if i % 3 == 2 => 400_000,
        _ => 0,
    };
    let stamps: Vec<u64> = (0..300).map(|i| 1_000 + i * 300_000 - late(i)).collect();
    let bytes = build_test_pcapng("a1.eth", [0x01, 0x00, 0x5e, 0x01, 0x02, 0x03], &stamps);
    fs::write(&file, &bytes).unwrap();
    let map = ["--feed-map", "a1.eth=a1.eth", "--feed-mode", "overlay"];
    let with = |more: &[&'static str]| [&map[..], more].concat();

    let from_file = [&["--feed", file.to_str().unwrap()], &map[..]].concat();
    let whole = run_to_log(&dir.path().join("whole.jsonl"), &from_file, None);
    assert!(whole[1].contains("\"external_delivered\":"), "{}", whole[1]);
    let late = "warning: 1 packets of the feed were more than 1 ms out of order";
    assert!(whole[2].contains(late), "{}", whole[2]);

    let slowly = |pipe: &mut dyn Write| {
        for part in bytes.chunks(997) {
            pipe.write_all(part).unwrap();
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let slow = run_to_log(
        &dir.path().join("slow.jsonl"),
        &with(&["--feed", "-"]),
        Some(&slowly),
    );
    assert!(whole[..2] == slow[..2], "a slow feed gave another run");
    let paced = with(&["--feed", "-", "--speed", "0.7"]);
    let paced = run_to_log(&dir.path().join("paced.jsonl"), &paced, Some(&slowly));
    assert!(whole[..2] == paced[..2], "a paced run is another run");
}

/// Commands that came at any moment are logged with their simulation time, and give the same run
/// again from the log.
#[test]
fn a_logged_run_can_be_replayed() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
    let (log, first, again) = (path("log.jsonl"), path("first.jsonl"), path("again.jsonl"));
    let duration = ["--set", "sim.duration=0.3"];
    let options = [
        &duration[..],
        &["--out", &first, "--control-log", &log, "--speed", "1"],
    ]
    .concat();
    let (child, addr) = spawn_with_tcp_control(&options, Stdio::null());
    let mut agent = Agent::connect(&addr, "agent");
    let set = |path: &str, value: &str| {
        format!(r#""op":"patch","ops":[{{"op":"set","path":"{path}","value":{value}}}]"#)
    };
    agent.ask(&set("links.trunk.propagation_delay_s", "1e-6"));
    agent.ask(r#""op":"resume""#);
    std::thread::sleep(Duration::from_millis(37));
    agent.ask(&set("links.trunk.bit_error_rate", "2e-5"));
    std::thread::sleep(Duration::from_millis(23));
    agent.ask(r#""op":"set_multicast_load","multiplier":2.0"#);
    // Only a look at the change: not in the log.
    let dry = set("links.trunk.bit_error_rate", "0") + r#","dry_run":true"#;
    agent.ask(&dry);
    let logged = agent.ask(r#""op":"get_log""#)["result"]["log"].clone();
    let done = child.wait_with_output().unwrap();
    assert!(done.status.success());

    let text = fs::read_to_string(&log).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(Value::from(lines.clone()), logged);
    assert_eq!(lines.len(), 3, "{text}");
    let times: Vec<u64> = lines.iter().map(|l| l["at_ns"].as_u64().unwrap()).collect();
    assert!(
        times[0] == 0 && 0 < times[1] && times[1] < times[2],
        "{times:?}"
    );

    let replayed = run_to_log(
        Path::new(&again),
        &[&duration[..], &["--replay", &log]].concat(),
        None,
    );
    assert!(
        without_header(Path::new(&first)) == replayed[0],
        "another run"
    );
    assert_eq!(String::from_utf8(done.stdout).unwrap(), replayed[1]);
    // Without the commands it is another run, so the comparison means something.
    let plain = run_to_log(&dir.path().join("plain.jsonl"), &duration, None);
    assert!(plain[0] != replayed[0]);

    // A log of another run: an error, not a wrong result.
    for (line, says) in [
        (
            r#"{"at_ns":900000000,"request":{"v":1,"id":"1","op":"reset"}}"#,
            "ended before 1 commands",
        ),
        (
            r#"{"at_ns":5,"request":{"v":1,"id":"1","op":"select_board","board":9}}"#,
            "cannot be replayed",
        ),
        (
            r#"{"request":{"v":1,"id":"1","op":"reset"}}"#,
            "line 1: `at_ns` is missing",
        ),
    ] {
        fs::write(&log, line).unwrap();
        let run = Command::new(bin_path())
            .args(["net-sim", ref_sysml().to_str().unwrap(), "--replay", &log])
            .args(["--set", "sim.duration=0.01"])
            .current_dir(workspace_root())
            .output()
            .unwrap();
        let messages = String::from_utf8(run.stderr).unwrap();
        assert!(
            !run.status.success() && messages.contains(says),
            "{messages}"
        );
    }
}
