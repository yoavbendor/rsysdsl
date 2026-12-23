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
