//! The report `net-watch` shows on each save of a Rust model, and what changed between two
//! saves (DESIGN 2026-12-18, step 5).

use sysml_net::net::reference::{baseline8, Tsn8PortBridge};
use sysml_net::net::*;
use sysml_net::watch::{diff, parse_output, report, summary, REPORT_PREFIX};

const SHORT: f64 = 0.6;

fn trunk(net: &mut Network) -> &mut Link {
    net.links.iter_mut().find(|l| l.name == "trunk").unwrap()
}

#[test]
fn the_report_of_the_reference_model() {
    let r = report(&baseline8(), SHORT);
    assert_eq!(r.error, None);
    assert_eq!(r.system, "baseline8");
    let run = r.run.as_ref().unwrap();
    assert_eq!(run.duration_s, SHORT);
    assert!(run.warmup_s <= SHORT / 2.0);
    assert_eq!(run.streams.len(), 9);
    assert!(run.streams.iter().all(|s| s.delivered > 0));
    assert!(run
        .requirements
        .iter()
        .any(|v| v.id == "ControlStreamsOnTime"));
    assert!(r.drafts.is_empty(), "{:?}", r.drafts);
    assert!(r.model["nodes"].is_array() && r.model.get("warnings").is_none());
    assert_eq!(
        run.worst_clock_offset_s, None,
        "0.6 s is before the 2 s settle time"
    );
    let s = summary(&r);
    assert!(s[1].contains("clock offsets not measured"), "{s:?}");
    let long = report(&baseline8(), 2.5);
    let o = long.run.as_ref().unwrap().worst_clock_offset_s.unwrap();
    assert!(o > 0.0 && o < 1e-6, "{o}");
    assert!(summary(&long)[1].contains("worst clock offset "));
    assert!(s[0].starts_with("baseline8: "), "{s:?}");
    assert!(s[1].starts_with("run 0.6 s: "), "{s:?}");
}

#[test]
fn the_same_model_twice_changes_nothing() {
    let a = report(&baseline8(), SHORT);
    let b = report(&baseline8(), SHORT);
    assert_eq!(diff(&a, &b, 20), Vec::<String>::new());
}

#[test]
fn a_changed_value_and_its_consequences_are_listed() {
    let a = report(&baseline8(), SHORT);
    let mut net = baseline8();
    trunk(&mut net).bit_error_rate = 1e-5;
    let b = report(&net, SHORT);
    let d = diff(&a, &b, 20);
    assert!(
        d.iter()
            .any(|l| l.starts_with("~ links[trunk].bit_error_rate: 0")),
        "{d:#?}"
    );
    assert!(
        d.iter().any(|l| l.starts_with("~ stream sc1: delivered")),
        "{d:#?}"
    );
}

#[test]
fn a_draft_and_a_finding_appear_and_go() {
    let a = report(&baseline8(), SHORT);
    let mut net = baseline8();
    net.gptp.grandmaster = None; // an automatic draft
    let sw1 = net.part_mut::<Tsn8PortBridge>("sw1").unwrap();
    sw1.bridge.ports[0].mac = Some([2, 0, 0, 0, 0, 0x42]);
    let sw2 = net.part_mut::<Tsn8PortBridge>("sw2").unwrap();
    sw2.bridge.ports[0].mac = Some([2, 0, 0, 0, 0, 0x42]); // a MAC clash
    let b = report(&net, SHORT);
    let d = diff(&a, &b, 20);
    assert!(
        d.iter().any(|l| l.starts_with("+ draft: draft: ")),
        "{d:#?}"
    );
    assert!(
        d.iter().any(|l| l.starts_with("+ finding: error [")),
        "{d:#?}"
    );
    let back = diff(&b, &a, 20);
    assert!(back.iter().any(|l| l.starts_with("- draft: ")), "{back:#?}");
    assert!(
        back.iter().any(|l| l.starts_with("- finding: ")),
        "{back:#?}"
    );
}

#[test]
fn nodes_are_matched_by_name_and_long_lists_are_cut() {
    let a = report(&baseline8(), SHORT);
    let mut net = baseline8();
    for l in &mut net.links {
        l.propagation_delay_s *= 2.0;
    }
    let b = report(&net, SHORT);
    let d = diff(&a, &b, 5);
    let model: Vec<&String> = d
        .iter()
        .filter(|l| l.contains("propagation_delay_s"))
        .collect();
    assert_eq!(model.len(), 5, "{d:#?}");
    assert!(
        d.iter().any(|l| l == "~ ... 7 more model value(s)"),
        "{d:#?}"
    );
}

#[test]
fn a_model_that_does_not_lower_is_an_error_line() {
    let mut net = baseline8();
    net.add_node("sw1", Tsn8PortBridge::default()); // defined twice
    let r = report(&net, SHORT);
    assert!(r.error.is_some() && r.run.is_none());
    assert!(summary(&r)[0].starts_with("error: "));
    let d = diff(&report(&baseline8(), SHORT), &r, 20);
    assert!(d[0].starts_with("+ error: "), "{d:#?}");
}

#[test]
fn the_report_round_trips_through_a_program_output() {
    let r = report(&baseline8(), SHORT);
    let out = format!(
        "building...\n{REPORT_PREFIX}{}\ndone\n",
        serde_json::to_string(&r).unwrap()
    );
    assert_eq!(parse_output(&out).unwrap(), r);
    assert!(parse_output("nothing here").is_err());
}
