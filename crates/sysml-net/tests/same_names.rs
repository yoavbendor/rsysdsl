//! A definition that the network does not use changes nothing, even with the name of one it uses.

use sysml_net::elaborate::elaborate_units;

const NETWORK: &str =
    include_str!("../../../docs/plans/2026-12-25-architecture/probes/unused_sensor.sysml");

#[test]
fn an_unused_sensor_with_the_name_of_a_used_one_changes_nothing() {
    let spare = NETWORK.find("package Spare").expect("the unused package");
    let library = (
        "net.sysml".to_string(),
        sysml_net::STD_NET_SYSML.to_string(),
    );
    let spec = |text: &str| {
        let units = [("m.sysml".to_string(), text.to_string()), library.clone()];
        let spec = elaborate_units(&units, &Default::default()).expect("a network");
        // With two of one name, the report has the full one.
        format!("{spec:#?}").replace("NetSensorsGen::", "")
    };
    let (used, unused) = NETWORK.split_at(spare);
    assert_eq!(spec(NETWORK), spec(used));
    assert_eq!(spec(&format!("{unused}\n{used}")), spec(used));
}
