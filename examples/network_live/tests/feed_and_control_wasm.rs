//! Integration tests for the `network_live` WASM feed, control, and ring-capture ABI.

use serde_json::json;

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

fn build_pcapng(if_name: &str, timestamps_ns: &[u64]) -> Vec<u8> {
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

    let mut frame = vec![0u8; 64];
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

#[test]
fn wasm_feed_control_and_ring_capture_round_trip() {
    assert_eq!(network_live::live_select_model(0), 0);
    let init_json = network_live::init(20).unwrap();
    let init_val: serde_json::Value = serde_json::from_str(&init_json).unwrap();
    let first_port = &init_val["bundle"]["ports"][0];
    let node_idx = first_port["node"].as_u64().unwrap() as usize;
    let node_name = init_val["bundle"]["nodes"][node_idx]["name"]
        .as_str()
        .unwrap()
        .to_string();
    let port_name = first_port["name"].as_str().unwrap().to_string();

    // 1. ControlSession via live_control
    let hello_resp: serde_json::Value = serde_json::from_str(
        &network_live::control_json(&json!({"v": 1, "id": "h1", "op": "hello"}).to_string())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(hello_resp["ok"], true);

    // 2. Enable bounded ring capture
    let cap_cfg = network_live::capture_ring_enable(256 * 1024, 500).unwrap();
    assert!(cap_cfg.contains("max_bytes") || cap_cfg.contains("ports"));

    // 3. Configure PCAPNG feeder on the first node/port
    let feed_cfg = json!({
        "ports": [{
            "if_name": node_name,
            "node": node_name,
            "port": port_name,
            "mode": "replace",
            "ptp": "channel",
            "default_pcp": 0,
            "rewrite": null
        }],
        "feed_scale": 1.0
    });
    let _ = network_live::feed_configure(&feed_cfg.to_string()).unwrap();

    // Before pushing bytes, watermark is 0 so step(1) returns 0 rows (waits for feed).
    let (rows_empty, done_before) = network_live::step(1).unwrap();
    assert_eq!(rows_empty, "[]");
    assert!(!done_before);

    // Push PCAPNG with 2 packets and mark EOF
    let pcap = build_pcapng(&node_name, &[1_000_000, 5_000_000]);
    let push_info: serde_json::Value =
        serde_json::from_str(&network_live::feed_push(&pcap).unwrap()).unwrap();
    assert_eq!(push_info["parsed"], 2);
    assert_eq!(push_info["dropped_backpressure"], 0);
    let _ = network_live::feed_mark_eof().unwrap();

    // Now step(2) advances cleanly and emits SyncCredit via feed_poll_tx
    let (rows_json, _) = network_live::step(2).unwrap();
    let rows: Vec<serde_json::Value> = serde_json::from_str(&rows_json).unwrap();
    assert_eq!(rows.len(), 2);

    let tx_bytes = network_live::feed_poll_tx(1.0, true);
    assert!(tx_bytes.len() > 32);
    assert_eq!(&tx_bytes[0..4], &0x0A0D_0D0Au32.to_le_bytes());

    // Drain ring capture snapshot as PCAPNG
    let ring_pcap = network_live::capture_ring_drain().unwrap();
    assert!(ring_pcap.len() >= 28);
    assert_eq!(&ring_pcap[0..4], &0x0A0D_0D0Au32.to_le_bytes());
}

fn control(req: serde_json::Value) -> serde_json::Value {
    serde_json::from_str(&network_live::control_json(&req.to_string()).unwrap()).unwrap()
}

fn effects() -> serde_json::Value {
    serde_json::from_str(&network_live::control_effects().unwrap()).unwrap()
}

fn first_port(init_json: &str) -> (String, String) {
    let v: serde_json::Value = serde_json::from_str(init_json).unwrap();
    let port = &v["bundle"]["ports"][0];
    let node = &v["bundle"]["nodes"][port["node"].as_u64().unwrap() as usize];
    (
        node["name"].as_str().unwrap().into(),
        port["name"].as_str().unwrap().into(),
    )
}

/// An agent's `step` moves the run past whole buckets: the page must get their rows, once, and
/// the buckets after them must continue from there.
#[test]
fn agent_step_hands_its_buckets_to_the_page() {
    let init: serde_json::Value = serde_json::from_str(&network_live::init(20).unwrap()).unwrap();
    let dt = init["bundle"]["dt_s"].as_f64().unwrap();
    // Two and a half buckets, then the half that is left.
    let resp = control(json!({"v":1,"id":"s","op":"step","dt_s": 2.5 * dt}));
    assert_eq!(resp["ok"], true, "{resp}");
    assert!((resp["now_s"].as_f64().unwrap() - 2.5 * dt).abs() < 1e-9);
    assert_eq!(effects()["rows"].as_array().unwrap().len(), 2);
    assert_eq!(effects()["rows"].as_array().unwrap().len(), 0);
    let resp = control(json!({"v":1,"id":"s","op":"step","until_s": 3.0 * dt}));
    assert!((resp["now_s"].as_f64().unwrap() - 3.0 * dt).abs() < 1e-9);
    let third = effects()["rows"][0].clone();
    // The same three buckets run straight through give the same third one.
    network_live::init(20).unwrap();
    let (rows, _) = network_live::step(3).unwrap();
    let rows: Vec<serde_json::Value> = serde_json::from_str(&rows).unwrap();
    for exact in ["queue_end_b", "queue_peak_b", "drops", "servo", "util"] {
        assert_eq!(third[exact], rows[2][exact], "{exact}");
    }
    // Invalid requests keep the session's own errors.
    for bad in [
        json!({"v":1,"id":"b","op":"step","dt_s":1.0,"until_s":2.0}),
        json!({"v":1,"id":"b","op":"step","dt_s":-1.0}),
        json!({"v":1,"id":"b","op":"step","until_s":0.0}),
    ] {
        let resp = control(bad);
        assert_eq!(resp["error"]["code"], "invalid_argument", "{resp}");
        assert_eq!(resp["id"], "b");
    }
}

/// A restart gives the page a new bundle, also when nothing had run yet.
#[test]
fn restart_gives_the_page_a_new_bundle() {
    network_live::init(20).unwrap();
    assert!(effects()["bundle"].is_null());
    assert_eq!(control(json!({"v":1,"id":"r","op":"reset"}))["ok"], true);
    assert!(effects()["bundle"]["ports"].is_array());
    assert!(effects()["bundle"].is_null(), "told once");
    network_live::step(5).unwrap();
    assert_eq!(control(json!({"v":1,"id":"r","op":"reset"}))["ok"], true);
    assert!(effects()["bundle"]["ports"].is_array());
    let (rows, _) = network_live::step(1).unwrap();
    assert_ne!(rows, "[]");
}

/// More frames in one bucket than the feeder queues: the run must get through the bucket, taking
/// the frames as the page delivers them, without dropping any.
#[test]
fn bucket_denser_than_the_queue_does_not_stall() {
    const FRAMES: u64 = 20_000;
    let init = network_live::init(2).unwrap();
    let (node, port) = first_port(&init);
    let v: serde_json::Value = serde_json::from_str(&init).unwrap();
    let dt_ns = (v["bundle"]["dt_s"].as_f64().unwrap() * 1e9) as u64;
    network_live::feed_configure(
        &json!({"ports":[{"if_name":"*","node":node,"port":port}]}).to_string(),
    )
    .unwrap();
    let ts: Vec<u64> = (0..=FRAMES).map(|i| i * dt_ns / FRAMES).collect();
    let stream = build_pcapng("x", &ts);
    let mut rows = 0;
    for chunk in stream.chunks(16 * 1024) {
        network_live::feed_push(chunk).unwrap();
        let (json, _) = network_live::step(1).unwrap();
        rows += serde_json::from_str::<Vec<serde_json::Value>>(&json)
            .unwrap()
            .len();
    }
    // An earlier packet could still come, so the bucket ends with the feed.
    assert_eq!(rows, 0);
    network_live::feed_mark_eof().unwrap();
    assert_eq!(self::rows(&network_live::step(1).unwrap().0).len(), 1);
    let stats = control(json!({"v":1,"id":"f","op":"feed.status"}));
    let stats = &stats["result"]["stats"];
    assert_eq!(stats["packets_dropped_backpressure"], 0);
    assert_eq!(stats["packets_injected"], FRAMES + 1);
}

fn rows(json: &str) -> Vec<serde_json::Value> {
    serde_json::from_str(json).unwrap()
}

/// A program that gives the time in small steps gets the rows of one that asks for whole buckets,
/// and with a feed it waits where the feed has got to.
#[test]
fn steps_of_time_give_the_rows_of_whole_buckets() {
    let start = || {
        assert_eq!(network_live::live_select_model(0), 0);
        let init = network_live::init(20).unwrap();
        serde_json::from_str::<serde_json::Value>(&init).unwrap()["bundle"].take()
    };
    let bundle = start();
    let bucket_ns = (bundle["dt_s"].as_f64().unwrap() * 1e9).round() as u64;
    let whole = rows(&network_live::step(3).unwrap().0);
    start();
    let mut fine = Vec::new();
    for i in 1..=30 {
        let deadline = bucket_ns * i / 10;
        let (json, now) = network_live::step_until_ns(deadline).unwrap();
        assert_eq!(now, deadline);
        let new = rows(&json);
        assert_eq!(new.len(), usize::from(i % 10 == 0), "{i}");
        fine.extend(new);
    }
    assert_eq!(fine, whole);
    // Back in time: nothing happens.
    let (json, now) = network_live::step_until_ns(1).unwrap();
    assert_eq!((json.as_str(), now), ("[]", 3 * bucket_ns));

    let bundle = start();
    let port = &bundle["ports"][0];
    let node = &bundle["nodes"][port["node"].as_u64().unwrap() as usize]["name"];
    let node = node.as_str().unwrap();
    let feed = json!({"ports": [{
        "if_name": node, "node": node, "port": port["name"], "mode": "replace",
        "ptp": "channel", "default_pcp": 0, "rewrite": null
    }], "feed_scale": 1.0});
    network_live::feed_configure(&feed.to_string()).unwrap();
    assert_eq!(network_live::step_until_ns(bucket_ns).unwrap().1, 0);
    network_live::feed_push(&build_pcapng(node, &[1_000_000, 5_000_000])).unwrap();
    let waits_at = network_live::step_until_ns(bucket_ns).unwrap().1;
    assert!(waits_at > 0 && waits_at < bucket_ns, "{waits_at}");
    network_live::feed_mark_eof().unwrap();
    assert_eq!(network_live::step_until_ns(bucket_ns).unwrap().1, bucket_ns);
}
