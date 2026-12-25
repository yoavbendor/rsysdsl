//! The switch management controller of `models/managed_switch.rs`, start to end.

use network_live::models::managed_switch::managed_switch;
use sysml_net::check::check_all;
use sysml_net::sim::simulate;

#[test]
fn an_update_of_the_switch_reaches_every_clock_but_no_camera_frame() {
    let spec = managed_switch().to_spec().unwrap();
    assert_eq!(spec.warnings, Vec::<String>::new());
    let (findings, _) = check_all(&spec);
    assert!(!findings
        .iter()
        .any(|f| f.check == "management_overload" || f.is_error()));
    let (s, obs) = simulate(spec).unwrap();
    assert!(s.status.is_pass(), "{:?}", s.requirements);
    let m = &s.management[0];
    assert_eq!((m.reboots, m.path.as_str()), (1, "zone.sw.management"));
    assert!((m.down_s - 1.0).abs() < 1e-9);
    // Settings: one sector; firmware: 16.
    let flash = m.tasks.iter().find(|t| t.kind == "flashWrite").unwrap();
    assert_eq!(flash.done, 17);
    assert!(m.sync_residence_max_s > 0.04);
    assert!(s.warnings.iter().any(|w| w.contains("Sync residence time")));

    // Traffic starts after the warm-up of 1 s: 20 datagrams of the tester up to the rule at
    // 2 s, and none after it.
    let stream = |n: &str| s.streams.iter().find(|x| x.name == n).unwrap();
    let last = obs.get(obs.id("zone.testerData.framesDelivered").unwrap());
    assert!((20.0..=21.0).contains(&last), "{last}");
    for cam in ["cam1Data", "cam2Data"] {
        assert_eq!(stream(cam).frames_lost, 0);
    }

    // Every follower lost its Syncs during the boot, and found them again.
    let followers = s.clocks.iter().filter(|c| !c.is_grandmaster);
    for c in followers {
        assert_eq!(c.servo_state, "locked", "{} {:?}", c.node, c.domain);
    }
}
