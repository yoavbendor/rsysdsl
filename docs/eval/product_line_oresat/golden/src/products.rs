/// The three OreSat satellites.
#[sysml::package(name = "OresatBusProducts", require_source, layer = "products")]
#[sysml::import("OresatBusCore::*")]
#[sysml::import("OresatBusFeatures::*")]
#[sysml::import("OresatBusModules::*")]
pub mod products {
    use super::core::*;
    use super::features::*;
    use super::modules::*;
    use super::*;

    /// OreSat0: 1U "flight heritage" satellite, the core only.
    #[sysml::product(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat0 {
        /// Source: OreSat0 (line 1): "It was launched to a 525 km sun synchronous low earth orbit"
        #[sysml::attr(default = 525.0 * KM, unit = "m")]
        pub orbit_altitude: Quantity<f64>,
        /// Source: THANK YOU (line 126): "2x 7.2Vnom @ 2.6 Ah = 38 Wh of storage"
        #[sysml::attr(default = 38.0 * WH, unit = "J")]
        pub battery_capacity: Quantity<f64>,
    }

    /// OreSat0.5: 2U ADCS and CFC technology demonstration, plus the diode test card.
    #[sysml::product(
        core = OresatBusCore,
        features(ExtraSolar, ReactionWheels, CirrusFluxCamera, DiodeTest),
        adapt(structure = Structure2U)
    )]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat0_5 {
        /// Source: 2024-08-16: Launch (line 71): "It was deployed into a 510 km sun synchronous low earth orbit (SSO)"
        #[sysml::attr(default = 510.0 * KM, unit = "m")]
        pub orbit_altitude: Quantity<f64>,
    }

    /// OreSat1 (called "OreSat" on its page): 2U flagship, OreSat Live (DxWiFi, in the core) and CFC;
    /// battery, solar and ADCS cards on MCX-N.
    #[sysml::product(
        core = OresatBusCore,
        features(ExtraSolarMcxn, ReactionWheels, CirrusFluxCamera),
        adapt(structure = Structure2U, battery = BatteryCardMcxn, solar = SolarModuleMcxn, adcs = AdcsCardMcxn)
    )]
    #[derive(Debug, Clone, Copy)]
    pub struct OreSat1 {
        /// Source: Bringing Space to oregon (line 49): "will be deployed into low earth orbit (LEO) from the International Space Station (ISS)"
        #[sysml::attr(unit = "m", tbd_value = "the sources say only LEO from the ISS; no altitude is given")]
        pub orbit_altitude: Quantity<f64>,
    }
}
