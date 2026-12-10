/// The product core: the cards every OreSat has (all ten rows of OreSat0's cards.csv), wired once.
#[sysml::package(name = "OresatBusCore", require_source, layer = "core")]
#[sysml::import("OresatBusModules::*")]
pub mod core {
    use super::modules::*;
    use super::*;

    /// The OreSat bus: structure, C3, battery, 4 solar modules, star tracker, GPS, ADCS and DxWiFi.
    #[sysml::product_core]
    #[derive(Debug, Clone, Copy)]
    #[sysml::connect(from = battery.can, to = c3.can)]
    #[sysml::connect(from = solar[0].can, to = c3.can)]
    #[sysml::connect(from = star_tracker.can, to = c3.can)]
    #[sysml::connect(from = gps.can, to = c3.can)]
    #[sysml::connect(from = adcs.can, to = c3.can)]
    #[sysml::connect(from = dxwifi.can, to = c3.can)]
    pub struct OresatBusCore {
        #[sysml::part]
        pub structure: Structure,
        #[sysml::part]
        pub c3: C3Card,
        #[sysml::part]
        pub battery: BatteryCard,
        #[sysml::part]
        pub solar: [SolarModule; 4],
        #[sysml::part]
        pub star_tracker: StarTrackerCard,
        #[sysml::part]
        pub gps: GpsCard,
        #[sysml::part]
        pub adcs: AdcsCard,
        #[sysml::part]
        pub dxwifi: DxWifiCard,
    }
}
