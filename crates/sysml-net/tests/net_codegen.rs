//! `rsysdsl net-import` (`net::codegen::rust_source`): the generated model of Baseline8 is
//! checked in, it compiles as part of this test, it lowers to the reference spec, and the
//! generator still writes exactly that file.

use std::fmt::Debug;

use sysml_net::builder::{build, BuilderParams, IpMode, Phases, Topology};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
use sysml_net::net::codegen::rust_source;
use sysml_net::net::reference::baseline8;
use sysml_net::net::*;
use sysml_net::spec::NetSpec;

/// The checked-in output for Baseline8: `pub fn baseline8() -> Network`. A path module, not
/// `include!`: the file's `//!` header is an inner doc comment, which only a module file takes.
#[path = "generated/baseline8_import.rs"]
mod generated;

/// The file the golden was generated from, as the CLI is given it.
const SOURCE: &str = "crates/sysml-net/sysml/NetSensorsRef.sysml";

const GOLDEN: &str = include_str!("generated/baseline8_import.rs");

const REGENERATE: &str = "cargo run -q -p sysml-cli -- net-import crates/sysml-net/sysml/NetSensorsRef.sysml -o crates/sysml-net/tests/generated/baseline8_import.rs";

/// The reference spec, without the `lift:` notes (which lowering does not produce).
fn reference_spec() -> NetSpec {
    let mut spec = elaborate_units(&sysml_net::reference_units(), &ElaborateOptions::default())
        .expect("elaborate the SysML reference");
    spec.warnings.retain(|w| !w.starts_with("lift:"));
    spec
}

/// Element by element, so a mismatch names the element.
fn same_elements<T: PartialEq + Debug>(what: &str, a: &[T], b: &[T]) {
    assert_eq!(a.len(), b.len(), "{what}: count");
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        assert_eq!(x, y, "{what}[{i}]");
    }
}

/// Part by part, then as a whole.
fn assert_same_spec(what: &str, want: &NetSpec, got: &NetSpec) {
    same_elements(&format!("{what} nodes"), &want.nodes, &got.nodes);
    same_elements(&format!("{what} links"), &want.links, &got.links);
    same_elements(&format!("{what} streams"), &want.streams, &got.streams);
    assert_eq!(want.gptp, got.gptp, "{what}: gptp");
    assert_eq!(want.sim, got.sim, "{what}: sim");
    assert_eq!(want.requirements, got.requirements, "{what}: requirements");
    assert_eq!(want.warnings, got.warnings, "{what}: warnings");
    assert_eq!(want, got, "{what}: whole spec");
}

#[test]
fn the_generated_reference_lowers_to_the_reference() {
    let want = reference_spec();
    let got = generated::checked_network()
        .to_spec()
        .expect("lower the generated model");
    assert_same_spec("generated reference", &want, &got);
}

#[test]
fn the_generator_output_is_the_checked_in_file() {
    let net = Network::from_spec(&reference_spec()).expect("import the reference");
    let text = rust_source(&net, "baseline8", SOURCE).expect("generate the reference");
    if text != GOLDEN {
        let line = text
            .lines()
            .zip(GOLDEN.lines())
            .position(|(a, b)| a != b)
            .map_or(0, |i| i + 1);
        panic!(
            "the generator's output differs from tests/generated/baseline8_import.rs (first difference at line {line}); \
             regenerate the file with:\n  {REGENERATE}"
        );
    }
}

#[test]
fn generated_code_is_editable() {
    let want = reference_spec();
    let mut net = generated::checked_network();
    net.links
        .iter_mut()
        .find(|l| l.name == "trunk")
        .expect("the trunk cable")
        .bit_error_rate = 1e-6;

    let mut changed = net.to_spec().expect("lower the edited model");
    let trunk = changed
        .links
        .iter()
        .position(|l| l.name == "trunk")
        .expect("the trunk cable in the spec");
    assert_eq!(changed.links[trunk].bit_error_rate, 1e-6);

    // Exactly that value differs from the reference: put it back and the spec is equal.
    changed.links[trunk].bit_error_rate = want.links[trunk].bit_error_rate;
    assert_eq!(changed, want, "only the edited value may differ");
}

/// The builder matrix of `tests/net_import.rs`: every topology, sensor and switch count.
fn builder_points() -> Vec<BuilderParams> {
    let mut points = Vec::new();
    for sensors in [8, 16, 24, 32] {
        for switches in [1, 2, 4, 6] {
            for ecus in [1, 2, 4] {
                let topology = match switches % 3 {
                    0 => Topology::Star,
                    1 => Topology::Line,
                    _ => Topology::Tree,
                };
                points.push(BuilderParams {
                    sensors,
                    switches,
                    ecus,
                    topology,
                    ..Default::default()
                });
            }
        }
    }
    points.extend([
        BuilderParams {
            sensors: 32,
            switches: 6,
            ecus: 4,
            topology: Topology::Ring,
            ip: IpMode::V6,
            phases: Phases::Random,
            pattern: TxPattern::Paced,
            bridge_kind: BridgeKind::Transparent,
            ..Default::default()
        },
        BuilderParams {
            sensors: 16,
            mix: [0, 0, 1, 1],
            switches: 4,
            ecus: 1,
            topology: Topology::Star,
            ip: IpMode::V4,
            phases: Phases::Staggered,
            ..Default::default()
        },
    ]);
    points
}

#[test]
fn every_builder_point_generates() {
    for p in builder_points() {
        let text = build(&p).expect("build the point");
        let units = vec![
            ("SysmlStdNet.sysml".into(), sysml_net::STD_NET_SYSML.into()),
            ("gen.sysml".into(), text),
        ];
        let spec = elaborate_units(&units, &ElaborateOptions::default())
            .unwrap_or_else(|e| panic!("{p:?}: elaborate: {e:?}"));
        let net = Network::from_spec(&spec).unwrap_or_else(|e| panic!("{p:?}: from_spec: {e}"));

        let code = rust_source(&net, "point", "builder point")
            .unwrap_or_else(|e| panic!("{p:?}: generate: {e}"));
        for n in &spec.nodes {
            let add = format!("net.add_node({:?}, part);", n.name);
            assert!(code.contains(&add), "{p:?}: no `{add}`");
        }
        for s in &spec.streams {
            let stream = format!("net.stream({:?},", s.name);
            assert!(code.contains(&stream), "{p:?}: no `{stream}`");
        }
        let again = rust_source(&net, "point", "builder point").expect("generate again");
        assert_eq!(code, again, "{p:?}: generation is not deterministic");
    }
}

#[test]
fn a_hand_written_part_is_refused() {
    let err = rust_source(&baseline8(), "baseline8", SOURCE)
        .expect_err("a hand-written model is not generated");
    assert!(
        err.contains("only imported models are generated"),
        "unexpected refusal: {err}"
    );
}
