//! End-to-end tests for native `.net` file support in unified `rsysdsl` (`net-check`, `net-sim`
//! with `--pcapng` all ports + `--feed` sensor replay, `net-export`, and `net-import`).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rsysdsl"))
}

const DOT_NET_SRC: &str = r#"
net MiniNet {
  duration 0.3 [s]
  seed 3
  gptp grandmaster ecu1 sync_interval 125 [ms]
  sensor cam1 [eth: 100 Mbps, vlan 10] {
    drift_ppm 10.0
  }
  bridge sw1 [p1, p2: 1 Gbps, vlan 10] {
    shared_buffer 64000
    queue_capacity 32000
  }
  ecu ecu1 [eth: 1 Gbps, vlan 10]
  link c1: cam1.eth <-> sw1.p1 delay 40 [ns]
  link c2: sw1.p2 <-> ecu1.eth delay 40 [ns]
  stream vid: cam1.eth -> ecu1.eth vlan 10 pcp 5 {
    bytes 1200
    period 50 [ms]
    pattern paced
    deadline 5 [ms]
  }
  req sync_ok: sync_accuracy max_offset 1 [us] settle 500 [ms]
  req vid_ok: stream_deadline vid max_loss 0.0
}
"#;

fn count_pcapng_blocks(bytes: &[u8]) -> (usize, usize, usize) {
    let (mut shb, mut idb, mut epb) = (0, 0, 0);
    let mut off = 0;
    while off + 12 <= bytes.len() {
        let block_type = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        let block_len = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as usize;
        if block_len < 12 || off + block_len > bytes.len() {
            break;
        }
        match block_type {
            0x0A0D_0D0A => shb += 1,
            0x0000_0001 => idb += 1,
            0x0000_0006 => epb += 1,
            _ => {}
        }
        off += block_len;
    }
    (shb, idb, epb)
}

/// The time of each packet of a capture of the network above, and the file.
fn packet_times(timebase: &str) -> (Vec<u64>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let (net, pcap) = (dir.path().join("mini.net"), dir.path().join("a.pcapng"));
    fs::write(&net, DOT_NET_SRC).unwrap();
    let out = Command::new(bin_path())
        .args(["net-sim", "--capture-timebase", timebase, "--pcapng"])
        .args([&pcap, &net])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let bytes = fs::read(&pcap).unwrap();
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let (mut times, mut at) = (Vec::new(), 0);
    while at < bytes.len() {
        if word(at) == 6 {
            times.push(u64::from(word(at + 12)) << 32 | u64::from(word(at + 16)));
        }
        at += word(at + 4) as usize;
    }
    (times, bytes)
}

/// Without the computer's own time in it, the same run gives the same file.
#[test]
fn the_packet_times_are_of_the_clock_that_is_asked_for() {
    let (elapsed, file) = packet_times("elapsed");
    assert!(elapsed.windows(2).all(|w| w[0] <= w[1]));
    assert!(*elapsed.last().unwrap() < 1_000_000_000);
    assert_eq!(packet_times("elapsed").1, file);

    let (port, _) = packet_times("port");
    let model_starts = 1_767_225_637;
    assert_eq!(port.len(), elapsed.len());
    assert!(port.iter().all(|t| t / 1_000_000_000 == model_starts));

    let now = || {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        since.unwrap().as_nanos() as u64
    };
    let before = now();
    let (host, _) = packet_times("host");
    let after = now();
    assert_eq!(host.len(), elapsed.len());
    assert!(host.iter().all(|t| (before..=after).contains(t)));
}

#[test]
fn cli_dot_net_check_export_import_pcapng_and_feed() {
    let dir = tempfile::tempdir().unwrap();
    let net_path = dir.path().join("mini.net");
    let pcap_path = dir.path().join("all_ports.pcapng");
    let feed_out = dir.path().join("replayed.pcapng");
    let sysml_out = dir.path().join("exported.sysml");
    let rust_out = dir.path().join("imported.rs");
    fs::write(&net_path, DOT_NET_SRC).unwrap();

    // `net-check`
    let out = Command::new(bin_path())
        .args(["net-check", net_path.to_str().unwrap()])
        .output()
        .expect("run rsysdsl net-check");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    // `net-sim --pcapng` (default captures every port: cam1.eth, sw1.p1, sw1.p2, ecu1.eth)
    let out = Command::new(bin_path())
        .args([
            "net-sim",
            net_path.to_str().unwrap(),
            "--pcapng",
            pcap_path.to_str().unwrap(),
        ])
        .output()
        .expect("run rsysdsl net-sim --pcapng");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let bytes = fs::read(&pcap_path).expect("read pcapng");
    let (shb, idb, epb) = count_pcapng_blocks(&bytes);
    assert_eq!(shb, 1, "expected 1 SHB");
    assert!(idb >= 4, "expected >= 4 IDB port interfaces, got {idb}");
    assert!(epb > 0, "expected captured EPB frames, got 0");

    // `net-sim --feed` replays the captured sensor frames back into the simulation
    let out = Command::new(bin_path())
        .args([
            "net-sim",
            net_path.to_str().unwrap(),
            "--feed",
            pcap_path.to_str().unwrap(),
            "--feed-map",
            "MiniNet.cam1.eth=cam1.eth",
            "--feed-mode",
            "replace",
            "--feed-out",
            feed_out.to_str().unwrap(),
        ])
        .output()
        .expect("run rsysdsl net-sim --feed");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let replayed = fs::read(&feed_out).expect("read feed-out");
    let (r_shb, _, r_epb) = count_pcapng_blocks(&replayed);
    assert_eq!(r_shb, 1);
    assert!(r_epb > 0);

    // `net-export`
    let out = Command::new(bin_path())
        .args([
            "net-export",
            net_path.to_str().unwrap(),
            "-o",
            sysml_out.to_str().unwrap(),
        ])
        .output()
        .expect("run rsysdsl net-export");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(fs::read_to_string(&sysml_out)
        .unwrap()
        .contains("SysmlStdNet"));

    // `net-import`
    let out = Command::new(bin_path())
        .args([
            "net-import",
            net_path.to_str().unwrap(),
            "-o",
            rust_out.to_str().unwrap(),
        ])
        .output()
        .expect("run rsysdsl net-import");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(fs::read_to_string(&rust_out).unwrap().contains("pub fn "));
}

/// Two bursts into one port of a tenth of the speed: most of the video is lost.
const OVERLOADED: &str = r#"
net ADASNet {
  duration 1.0 [s]
  seed 7
  gptp grandmaster ecu1 sync_interval 125 [ms] kp 0.7 ki 0.4
  sensor cam1 [eth: 1 Gbps, vlan 10] {
    drift_ppm 12.0
    start_offset 20 [us]
  }
  sensor cam2 [eth: 1 Gbps, vlan 10] {
    drift_ppm 12.0
    start_offset 20 [us]
  }
  bridge sw1 [p1, p2, p3: 1 Gbps, vlan 10] {
    shared_buffer 64000
    queue_capacity 32000
  }
  ecu ecu1 [eth: 100 Mbps, vlan 10]
  link c1: cam1.eth <-> sw1.p1 delay 50 [ns]
  link c3: cam2.eth <-> sw1.p3 delay 50 [ns]
  link c2: sw1.p2 <-> ecu1.eth delay 50 [ns]
  stream video: cam1.eth -> ecu1.eth vlan 10 pcp 5 {
    bytes 400000
    period 33.333 [ms]
    pattern single_burst
    deadline 5 [ms]
  }
  stream video2: cam2.eth -> ecu1.eth vlan 10 pcp 5 {
    bytes 400000
    period 33.333 [ms]
    pattern single_burst
    deadline 5 [ms]
  }
  req sync_ok: sync_accuracy max_offset 1 [us] settle 500 [ms]
  req vid_ok: stream_deadline video max_loss 0.0
}
"#;

/// The page shows what `net-sim` finds, and not a picture of its own.
#[test]
fn the_page_of_an_overloaded_network_says_that_it_fails() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.net");
    let page = dir.path().join("a.html");
    fs::write(&file, OVERLOADED).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(bin_path()).args(args).output().unwrap();
        let error = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{error}");
        (
            serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
            error,
        )
    };
    let (file, out) = (file.to_str().unwrap(), page.to_str().unwrap());
    let (_, said) = run(&["paint", file, "-o", out, "--title", "Too much"]);
    assert!(said.contains("fail: vid_ok"), "{said}");
    let html = fs::read_to_string(&page).unwrap();
    assert!(html.contains("Too much"));

    let (summary, _) = run(&["net-sim", file]);
    let requirements = summary["requirements"].as_array().unwrap();
    let video = requirements.iter().find(|r| r["id"] == "vid_ok").unwrap();
    let measured = serde_json::to_string(&video["measured"]).unwrap();
    assert!(html.contains(&measured), "{measured}");
}
