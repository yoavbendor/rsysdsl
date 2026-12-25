//! The module's calls, run natively over the compiled-in model: the skeleton, every bucket in
//! order through the C entry points, and verdicts equal to a plain run of the same model.

use network_live::{live_finish, live_init, live_step, model, output_len, output_ptr};

fn output() -> serde_json::Value {
    let bytes = unsafe { std::slice::from_raw_parts(output_ptr(), output_len()) };
    serde_json::from_slice(bytes).expect("the output is JSON")
}

#[test]
fn the_page_gets_a_skeleton_every_bucket_and_the_verdicts() {
    const BUCKETS: u32 = 50;
    // Calls out of order are errors, not crashes.
    assert_eq!(live_step(1), 1);

    assert_eq!(live_init(BUCKETS), 0);
    let init = output();
    let bundle = &init["bundle"];
    assert_eq!(bundle["live"], true);
    assert_eq!(bundle["buckets"], BUCKETS);
    let ports = bundle["ports"].as_array().unwrap().len();
    let clocks = bundle["clocks"].as_array().unwrap().len();
    assert!(ports > 0 && clocks > 0);

    let mut rows = Vec::new();
    loop {
        let status = live_step(3);
        assert!(status == 0 || status == 2, "status {status}");
        let got = output();
        for r in got.as_array().unwrap() {
            assert_eq!(r["util"].as_array().unwrap().len(), ports);
            assert_eq!(r["servo"].as_array().unwrap().len(), clocks);
            rows.push(r.clone());
        }
        if status == 2 {
            break;
        }
    }
    assert_eq!(rows.len(), BUCKETS as usize);
    // Some link carries traffic, and some clock locks.
    assert!(rows.iter().any(|r| r["util"]
        .as_array()
        .unwrap()
        .iter()
        .any(|u| u.as_f64().unwrap() > 0.0)));
    let locked = 2; // index of "locked" in the servo states
    assert!(rows.last().unwrap()["servo"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s == locked));

    assert_eq!(live_finish(), 0);
    let summary = output();
    let (plain, _) = sysml_net::sim::simulate(model::live_model().to_spec().unwrap()).unwrap();
    let verdicts = summary["requirements"].as_array().unwrap();
    assert_eq!(verdicts.len(), plain.requirements.len());
    for (v, p) in verdicts.iter().zip(&plain.requirements) {
        assert_eq!(v["id"], p.id.as_str());
        assert_eq!(v["status"], p.status.as_str());
        assert_eq!(v["measured"], p.measured.as_str());
    }
}
