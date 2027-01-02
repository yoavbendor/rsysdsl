//! CLI tests for `rsysdsl net-wasm` (streaming PCAPNG stdin/file feed & capture via `wasmi`).
#![cfg(feature = "net")]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use sysml_net::pcapng::{self, CapturedPacket, LINKTYPE_ETHERNET};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rsysdsl")
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

/// Built by `scripts/build-msysml-playground.py`.
fn playground_wasm() -> PathBuf {
    let wasm = std::env::var_os("RSYSDSL_PLAYGROUND_WASM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            repo_root().join("target/wasm32-unknown-unknown/release/msysml_playground.wasm")
        });
    assert!(wasm.is_file(), "{} is not built", wasm.display());
    wasm
}

fn synthetic_sensor_pcapng(if_name: &str, frames: usize) -> Vec<u8> {
    sensor_frames(if_name, frames, 10_000_000)
}

/// A capture of one frame each `period_ns`.
fn sensor_frames(if_name: &str, frames: usize, period_ns: u64) -> Vec<u8> {
    let mut out = Vec::new();
    pcapng::write_section(&mut out, Some("net-wasm-pipe-test")).expect("shb");
    pcapng::write_interface(&mut out, (LINKTYPE_ETHERNET, 0), if_name, &[]).expect("idb");
    for i in 0..frames {
        let mut frame = vec![0u8; 64];
        frame[0..6].copy_from_slice(&[0xff; 6]);
        frame[6..12].copy_from_slice(&[0x02, 0x00, 0x00, 0x00, 0x00, 0x02]);
        frame[12..14].copy_from_slice(&0x8100u16.to_be_bytes());
        frame[14..16].copy_from_slice(&((5u16 << 13) | 100u16).to_be_bytes());
        frame[16..18].copy_from_slice(&0x0800u16.to_be_bytes());
        frame[18..22].copy_from_slice(b"PIPE");
        frame[22..26].copy_from_slice(&(i as u32).to_be_bytes());
        let pkt = CapturedPacket {
            interface: 0,
            raw_time: (i as u64 + 1) * period_ns,
            original_len: frame.len() as u32,
            bytes: &frame,
        };
        pcapng::write_packet(&mut out, &pkt, &[]).expect("epb");
    }
    out
}

#[test]
fn net_wasm_help_and_missing_wasm_report_clean_errors() {
    let help = Command::new(bin())
        .args(["net-wasm", "--help"])
        .output()
        .expect("run rsysdsl net-wasm --help");
    assert!(help.status.success(), "help failed: {:?}", help);
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("--feed"), "missing --feed in help");
    assert!(stdout.contains("--pcapng"), "missing --pcapng in help");

    let missing = Command::new(bin())
        .args([
            "net-wasm",
            "--wasm",
            "/nonexistent/msysml_playground.wasm",
            "--model",
            "examples/sdv/sdv.msysml",
        ])
        .current_dir(repo_root())
        .output()
        .expect("run rsysdsl net-wasm with missing wasm");
    assert_eq!(missing.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(
        stderr.contains("failed to read wasm"),
        "unexpected stderr: {stderr}"
    );

    let no_map = Command::new(bin())
        .args([
            "net-wasm",
            "--wasm",
            "/nonexistent/msysml_playground.wasm",
            "--model",
            "examples/sdv/sdv.msysml",
            "--feed",
            "-",
        ])
        .current_dir(repo_root())
        .output()
        .expect("run rsysdsl net-wasm with --feed and no --feed-map");
    assert_eq!(no_map.status.code(), Some(2));
    let no_map_err = String::from_utf8_lossy(&no_map.stderr);
    assert!(
        no_map_err.contains("--feed-map"),
        "expected --feed-map hint, got: {no_map_err}"
    );
}

#[test]
#[ignore = "needs msysml_playground.wasm: the `pages` job builds it and runs this"]
fn net_wasm_streams_pcapng_from_stdin_and_captures_to_disk() {
    let wasm = playground_wasm();
    let tmp = tempfile::tempdir().expect("tempdir");
    let model_path = tmp.path().join("mini_net.msysml");
    std::fs::write(
        &model_path,
        r#"pkg MiniNet {}
net Mini {
  gptp grandmaster host
  sensor frontCamL [eth: 1 Gbps vlan 100]
  switch swCore [a b: 1 Gbps vlan 100]
  ecu host [eth: 1 Gbps vlan 100]
  link l1 frontCamL.eth <-> swCore.a
  link l2 swCore.b <-> host.eth
  stream cam frontCamL.eth -> host.eth vlan 100 { bytes 512; period 50 ms; deadline 20 ms }
}
"#,
    )
    .expect("write mini_net.msysml");
    let out_pcap = tmp.path().join("mini_capture.pcapng");
    let input_pcap = synthetic_sensor_pcapng("frontCamL", 4);

    let mut child = Command::new(bin())
        .args([
            "net-wasm",
            "--wasm",
            wasm.to_str().expect("wasm path"),
            "--model",
            model_path.to_str().expect("model path"),
            "--duration",
            "0.2",
            "--feed",
            "-",
            "--feed-map",
            "frontCamL=frontCamL.eth",
            "--pcapng",
            out_pcap.to_str().expect("out path"),
            "--capture",
            "*.swCore.*",
        ])
        .current_dir(repo_root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rsysdsl net-wasm");

    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(&input_pcap)
        .expect("write pcapng to stdin");

    let output = child.wait_with_output().expect("wait rsysdsl net-wasm");
    assert!(
        output.status.success(),
        "net-wasm failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let summary: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("valid JSON summary");
    assert!(
        summary["feed_injected"].as_u64().unwrap_or(0) >= 4,
        "expected >= 4 fed frames, got {summary}"
    );
    assert_eq!(
        summary["feed_dropped_backpressure"].as_u64(),
        Some(0),
        "unexpected backpressure drops: {summary}"
    );
    assert_eq!(
        summary["feed_dropped_unmapped"].as_u64(),
        Some(0),
        "unexpected unmapped drops: {summary}"
    );

    let captured = std::fs::read(&out_pcap).expect("read captured pcapng");
    assert_eq!(
        summary["captured_bytes"].as_u64(),
        Some(captured.len() as u64),
        "captured_bytes must match exact on-disk file length (including SHB)"
    );
    let mut off = 0usize;
    let mut le = None;
    let mut found_pipe = 0usize;
    while let Ok(Some((block, next))) = pcapng::next_block(&captured[off..], &mut le) {
        off += next;
        if block.kind == pcapng::PACKET {
            if let Ok(pkt) = CapturedPacket::read(&block) {
                if pkt.bytes.windows(4).any(|w| w == b"PIPE") {
                    found_pipe += 1;
                }
            }
        }
    }
    assert!(
        found_pipe >= 4,
        "expected replayed PIPE frames in captured PCAPNG, found {found_pipe}"
    );

    // Verify failing requirement verdict exits with code 1 (verification failure, not crash).
    let fail_model = tmp.path().join("drop_net.msysml");
    std::fs::write(
        &fail_model,
        r#"pkg DropNet {}
net Drop {
  gptp grandmaster host
  sensor cam [eth: 1 Gbps vlan 100]
  switch sw [a b: 1 Gbps vlan 100] { rule noCam [a] -> drop }
  ecu host [eth: 1 Gbps vlan 100]
  link l1 cam.eth <-> sw.a
  link l2 sw.b <-> host.eth
  stream video cam.eth -> host.eth vlan 100 { bytes 512; period 50 ms; deadline 20 ms }
  req R_VID: stream_deadline video max_loss 0.0
}
"#,
    )
    .expect("write drop_net.msysml");
    let fail_out = Command::new(bin())
        .args([
            "net-wasm",
            "--wasm",
            wasm.to_str().expect("wasm path"),
            "--model",
            fail_model.to_str().expect("fail model"),
            "--duration",
            "0.2",
        ])
        .current_dir(repo_root())
        .output()
        .expect("run failing net-wasm");
    assert_eq!(
        fail_out.status.code(),
        Some(1),
        "expected exit code 1 on failing verdict, stderr={}",
        String::from_utf8_lossy(&fail_out.stderr)
    );
    let fail_json: serde_json::Value =
        serde_json::from_slice(&fail_out.stdout).expect("valid fail JSON");
    assert_eq!(fail_json["verdicts"][0]["status"].as_str(), Some("fail"));
}

/// Each packet of a capture until `until_ns`: when, at which port, its bytes.
fn packets_until(path: &std::path::Path, until_ns: u64) -> Vec<(u64, String, Vec<u8>)> {
    let bytes = std::fs::read(path).expect("read the capture");
    let (mut at, mut section) = (0, None);
    let (mut ports, mut packets) = (Vec::new(), Vec::new());
    while let Ok(Some((block, len))) = pcapng::next_block(&bytes[at..], &mut section) {
        at += len;
        if block.kind == pcapng::INTERFACE {
            let port = pcapng::Interface::read(&block).expect("an interface");
            ports.push(port.name.unwrap_or_default());
        } else if block.kind == pcapng::PACKET {
            let packet = CapturedPacket::read(&block).expect("a packet");
            if packet.raw_time <= until_ns {
                let port = ports[packet.interface as usize].clone();
                packets.push((packet.raw_time, port, packet.bytes.to_vec()));
            }
        }
    }
    packets.sort();
    packets
}

/// The browser's module and the native program calculate the same run: every packet at every port
/// has the same bytes at the same nanosecond. The clocks drift at random and the switch's
/// processor is late at random, so the maths functions take part.
#[test]
#[ignore = "needs msysml_playground.wasm: the `pages` job builds it and runs this"]
fn webassembly_and_native_give_the_same_packets() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = |name: &str| dir.path().join(name).to_str().expect("a path").to_string();
    let (model, sysml) = (path("m.msysml"), path("m.sysml"));
    let (native, browser) = (path("native.pcapng"), path("browser.pcapng"));
    let text = "pkg Same {}
net Mini {
  duration 600 ms
  warmup 0 ms
  gptp grandmaster host
  sensor camera [eth: 1 Gbps vlan 100]
  sensor radar [eth: 100 Mbps vlan 100]
  switch sw [a b c: 1 Gbps vlan 100] { kind time_aware; management }
  ecu host [eth: 1 Gbps vlan 100]
  link l1 camera.eth <-> sw.a
  link l2 sw.b <-> host.eth
  link l3 radar.eth <-> sw.c
  stream cam camera.eth -> host.eth vlan 100 { bytes 20000; period 5 ms; deadline 20 ms }
  stream rad radar.eth -> host.eth vlan 100 { bytes 900; period 1 ms; deadline 20 ms }
}
";
    std::fs::write(&model, text).expect("write the model");
    let wasm = playground_wasm();
    let wasm = wasm.to_str().expect("a path");
    let runs: [&[&str]; 3] = [
        &["emit", &model, "-o", &sysml],
        &["net-sim", &sysml, "--pcapng", &native],
        &[
            "net-wasm",
            "--wasm",
            wasm,
            "--model",
            &model,
            "--duration",
            "0.6",
            "--pcapng",
            &browser,
        ],
    ];
    for args in runs {
        let run = Command::new(bin())
            .args(args)
            .output()
            .expect("run rsysdsl");
        let messages = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{args:?}: {messages}");
    }
    let until_ns = 590_000_000;
    let native = packets_until(native.as_ref(), until_ns);
    let browser = packets_until(browser.as_ref(), until_ns);
    assert!(native.len() > 5_000, "{} packets", native.len());
    assert_eq!(native.len(), browser.len());
    let other = native.iter().zip(&browser).find(|(a, b)| a != b);
    assert!(other.is_none(), "the first packet that differs: {other:?}");
}

const CAMERA: &str = "pkg One {}
net Mini {
  gptp grandmaster host
  sensor cam [eth: 1 Gbps vlan 100]
  switch sw [a b: 1 Gbps vlan 100]
  ecu host [eth: 1 Gbps vlan 100]
  link l1 cam.eth <-> sw.a
  link l2 sw.b <-> host.eth
  stream video cam.eth -> host.eth vlan 100 { bytes 512; period 50 ms; deadline 20 ms }
}
";

/// `rsysdsl net-wasm` of `model` for 0.2 s, with `input` at its standard input.
fn run_model(model: &str, more: &[&str], input: &[u8]) -> std::process::Output {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("m.msysml");
    std::fs::write(&path, model).expect("write the model");
    let mut run = Command::new(bin())
        .args(["net-wasm", "--duration", "0.2", "--wasm"])
        .arg(playground_wasm())
        .arg("--model")
        .arg(&path)
        .args(more)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run rsysdsl");
    let mut stdin = run.stdin.take().expect("stdin");
    // The run writes while it reads, so this has to read while it writes.
    std::thread::scope(|threads| {
        // A run that is refused does not read its input.
        threads.spawn(move || stdin.write_all(input).is_ok());
        run.wait_with_output().expect("the end of the run")
    })
}

fn summary(text: &[u8]) -> serde_json::Value {
    serde_json::from_slice(text).expect("a summary")
}

/// Every frame of a feed of several blocks arrives, and the capture on the standard output is
/// nothing but the capture.
#[test]
#[ignore = "needs msysml_playground.wasm: the `pages` job builds it and runs this"]
fn net_wasm_passes_a_long_feed_on() {
    let feed = sensor_frames("cam", 1_500, 100_000);
    assert!(feed.len() > 2 * 64 * 1024);
    let map = ["--feed", "-", "--feed-map", "cam=cam.eth"];
    let run = run_model(
        CAMERA,
        &[&map[..], &["--pcapng", "-", "--capture", "*.cam.eth"]].concat(),
        &feed,
    );
    let said = summary(&run.stderr);
    assert!(run.status.success(), "{said}");
    assert_eq!(said["feed_injected"], 1_500, "{said}");
    assert_eq!(said["feed_dropped_backpressure"], 0);
    assert_eq!(said["feed_dropped_unmapped"], 0);
    assert_eq!(said["captured_bytes"], run.stdout.len());
    assert_eq!(
        said["capture_ports"].as_array().map(Vec::len),
        Some(1),
        "{said}"
    );
    assert!(
        said["now_s"]
            .as_f64()
            .is_some_and(|s| (0.2..0.21).contains(&s)),
        "{said}"
    );
    let found = run.stdout.windows(4).filter(|w| w == b"PIPE").count();
    assert_eq!(found, 1_500);
}

/// The model's own frames stop where the feed takes their place, and go on beside it.
#[test]
#[ignore = "needs msysml_playground.wasm: the `pages` job builds it and runs this"]
fn net_wasm_replaces_or_overlays() {
    let feed = synthetic_sensor_pcapng("cam", 4);
    let size = |more: &[&str]| {
        let args = [
            &["--feed", "-", "--feed-map", "cam=cam.eth", "--pcapng", "-"],
            more,
        ]
        .concat();
        let run = run_model(CAMERA, &args, &feed);
        assert!(run.status.success());
        assert_eq!(summary(&run.stderr)["feed_injected"], 4);
        run.stdout.len()
    };
    let replaced = size(&[]);
    assert_eq!(size(&["--feed-mode", "replace"]), replaced);
    assert!(size(&["--feed-mode", "overlay"]) > replaced);
}

#[test]
#[ignore = "needs msysml_playground.wasm: the `pages` job builds it and runs this"]
fn net_wasm_counts_what_it_cannot_place() {
    let feed = synthetic_sensor_pcapng("other", 4);
    let run = run_model(CAMERA, &["--feed", "-", "--feed-map", "cam=cam.eth"], &feed);
    let said = summary(&run.stdout);
    assert_eq!(said["feed_injected"], 0);
    assert_eq!(said["feed_dropped_unmapped"], 4, "{said}");
    assert_eq!(said["captured_bytes"], 0);
    assert_eq!(said["capture_ports"], serde_json::json!([]));
}

#[test]
#[ignore = "needs msysml_playground.wasm: the `pages` job builds it and runs this"]
fn net_wasm_says_why_it_does_not_run() {
    let feed = ["--feed", "-", "--feed-map"];
    for (model, more, said) in [
        (
            "pkg One { part Box { attr a = ; } }",
            vec![],
            "failed to compile",
        ),
        (
            "pkg One { part Box { } }",
            vec![],
            "has no `net { ... }` block",
        ),
        (
            CAMERA,
            [&feed[..], &["cam=nothing.eth"]].concat(),
            "net_feed_configure failed",
        ),
        (
            CAMERA,
            vec!["--pcapng", "-", "--capture", "nothing"],
            "no port matches the capture globs `nothing`",
        ),
        (
            CAMERA,
            vec!["--pcapng", "/nonexistent/x"],
            "failed to create",
        ),
        (
            CAMERA,
            [&feed[..], &["cam=cam.eth"]].concat(),
            "net_feed_push failed",
        ),
        (CAMERA, vec!["--fuel", "1000"], "fuel"),
    ] {
        let run = run_model(
            model,
            &more,
            b"this is no capture, and it is long enough to see that",
        );
        let text = String::from_utf8_lossy(&run.stderr);
        assert_eq!(run.status.code(), Some(2), "{said}: {text}");
        assert!(text.contains(said), "{said}: {text}");
        assert!(run.stdout.is_empty());
    }
}
