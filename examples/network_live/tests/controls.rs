//! What the page's controls call: edits, load, captures and the model export. Each test runs on its
//! own thread, and so on a module state of its own.

use network_live::*;

const ALL: u32 = u32::MAX;

fn output() -> String {
    let bytes = unsafe { std::slice::from_raw_parts(output_ptr(), output_len()) };
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// The bundle a page gets for the default model, with any edits added so far.
fn init(buckets: u32) -> serde_json::Value {
    assert_eq!(live_init(buckets), 0, "{}", output());
    serde_json::from_str::<serde_json::Value>(&output()).unwrap()["bundle"].take()
}

fn first_cable(bundle: &serde_json::Value) -> (u32, u32) {
    let link = &bundle["links"][0];
    (
        link["port_ab"].as_u64().unwrap() as u32,
        link["port_ba"].as_u64().unwrap() as u32,
    )
}

#[test]
fn an_edit_changes_both_ends_of_the_cable_and_the_exported_model() {
    let (a, b) = first_cable(&init(10));
    live_add_scenario_edit(a, ALL, 123e6, 777.0);
    let bundle = init(10);
    for port in [a, b] {
        assert_eq!(bundle["ports"][port as usize]["speed_bps"], 123e6);
    }
    let delay = bundle["links"][0]["propagation_delay_s"].as_f64().unwrap();
    assert!((delay - 777e-9).abs() < 1e-15);
    assert_eq!(live_export_model(), 0, "{}", output());
    let model = output();
    assert!(model.contains("pub fn scenario_model() -> Network"));
    assert!(model.contains("123000000.0"), "{model}");
    assert_eq!(live_export_sysml(), 0, "{}", output());
    let model = output();
    assert!(
        model.contains(":>> linkSpeed = 123000000.0 [bit/s];"),
        "{model}"
    );
}

#[test]
fn edits_that_make_no_sense_are_errors() {
    let (a, b) = first_cable(&init(10));
    for (port, peer, rate, delay, why) in [
        (9999, ALL, 0.0, -1.0, "unknown edited port"),
        (a, b, 0.0, -1.0, "already has a cable"),
        (a, ALL, 5.0, -1.0, "invalid scenario link rate"),
        (a, ALL, f64::NAN, -1.0, "invalid scenario link rate"),
    ] {
        std::thread::spawn(move || {
            live_add_scenario_edit(port, peer, rate, delay);
            assert_eq!(live_init(10), 1);
            assert!(output().contains(why), "{why}: {}", output());
        })
        .join()
        .unwrap();
    }
}

#[test]
fn a_capture_holds_the_frames_of_its_window() {
    let (a, b) = first_cable(&init(10));
    let capture = |start, end| {
        assert_eq!(live_capture(a, b, start, end), 0, "{}", output());
        capture_len()
    };
    let (short, long) = (capture(0.100, 0.101), capture(0.100, 0.120));
    assert!(short > 0 && long > short, "{short} and {long} bytes");
    let pcap = unsafe { std::slice::from_raw_parts(capture_ptr(), capture_len()) };
    assert_eq!(pcap[..4], [0x0a, 0x0d, 0x0d, 0x0a], "a pcapng section");
    capture_release();
    assert_eq!(capture_len(), 0);
    for (first, start, end) in [
        (ALL, 0.0, 0.01),
        (9999, 0.0, 0.01),
        (a, 0.2, 0.1),
        (a, 0.0, 1.0),
    ] {
        assert_eq!(live_capture(first, ALL, start, end), 1);
        assert_eq!(capture_len(), 0);
    }
}

#[test]
fn a_rolling_run_goes_on_past_the_window_and_stops_on_request() {
    assert_eq!(live_init_rolling(20), 0, "{}", output());
    let bundle: serde_json::Value = serde_json::from_str(&output()).unwrap();
    assert_eq!(bundle["bundle"]["rolling"], true);
    for _ in 0..3 {
        assert_eq!(live_step(20), 0, "a rolling run has no end of its own");
    }
    assert_eq!(live_finish(), 0, "{}", output());
    let summary: serde_json::Value = serde_json::from_str(&output()).unwrap();
    assert!(
        (summary["duration_s"].as_f64().unwrap() - 3.0).abs() < 1e-6,
        "{summary}"
    );
}
