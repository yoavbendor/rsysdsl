//! `sysml-net`: the networked-sensor domain of rsysdsl (PLAN 2026-12-07, phases P1 and P3).
//!
//! - [`STD_NET_SYSML`]: the shipped `SysmlStdNet` SysML v2 library (every simulator knob, with
//!   visible defaults).
//! - [`elaborate`]: lifted IR -> [`spec::NetSpec`] (inheritance, redefinitions, `--set`).
//! - [`builder`]: `net-config`, which writes NetSensorsRef-shaped SysML for any target-space point.
//! - [`sim`]: the discrete-event network simulator. Every internal state is registered under
//!   its SysML path in [`observe::Observer`].

pub mod builder;
pub mod capture;
pub mod check;
pub mod columnar;
pub mod control;
pub mod elaborate;
pub mod feed;
pub mod library;
pub mod model_checks;
pub mod net;
pub mod observe;
pub mod packet;
pub mod pcapng;
pub mod rules;
pub mod sim;
pub mod spec;
pub mod view;
pub mod watch;
pub mod wire;

/// The `SysmlStdNet` library (SysML v2 text).
pub const STD_NET_SYSML: &str = include_str!("../sysml/SysmlStdNet.sysml");
/// The Baseline8 reference configuration (SysML v2 text).
pub const NET_SENSORS_REF_SYSML: &str = include_str!("../sysml/NetSensorsRef.sysml");

/// The library and the reference configuration as lift units.
pub fn reference_units() -> Vec<(String, String)> {
    vec![
        ("SysmlStdNet.sysml".to_string(), STD_NET_SYSML.to_string()),
        (
            "NetSensorsRef.sysml".to_string(),
            NET_SENSORS_REF_SYSML.to_string(),
        ),
    ]
}
