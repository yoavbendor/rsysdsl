//! Reference network models shipped with `network_live`.

#[path = "../models/ecu_logger_mipi.rs"]
pub mod ecu_logger_mipi;
#[path = "../models/harmonic_burst_lab.rs"]
pub mod harmonic_burst_lab;
#[path = "../models/managed_switch.rs"]
pub mod managed_switch;
#[path = "../models/multi_ecu_adas_logger.rs"]
pub mod multi_ecu_adas_logger;
#[path = "../models/multicast_fanout.rs"]
pub mod multicast_fanout;
#[path = "../models/tcam_two_switch.rs"]
pub mod tcam_two_switch;

/// Every model with its name.
pub fn all() -> [(&'static str, sysml_net::net::Network); 6] {
    [
        ("ecu_logger_mipi", ecu_logger_mipi::checked_network()),
        ("harmonic_burst_lab", harmonic_burst_lab::checked_network()),
        ("managed_switch", managed_switch::checked_network()),
        (
            "multi_ecu_adas_logger",
            multi_ecu_adas_logger::checked_network(),
        ),
        ("multicast_fanout", multicast_fanout::checked_network()),
        ("tcam_two_switch", tcam_two_switch::checked_network()),
    ]
}
