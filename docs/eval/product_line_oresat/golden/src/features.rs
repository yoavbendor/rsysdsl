/// Product features: what OreSat0.5 and OreSat1 add to the core.
#[sysml::package(name = "OresatBusFeatures", require_source, layer = "features")]
#[sysml::import("OresatBusModules::*")]
#[sysml::import("OresatBusCore::*")]
pub mod features {
    use super::core::*;
    use super::modules::*;
    use super::*;

    /// Two more solar modules: a 2U has 6 faces' worth (4 in the core + 2).
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    #[sysml::connect(from = extra_solar[0].can, to = core.c3.can)]
    pub struct ExtraSolar {
        #[sysml::part]
        pub extra_solar: [SolarModule; 2],
    }

    /// The extra solar modules on MCX-N (OreSat1).
    #[sysml::feature(variant_of = ExtraSolar, adapt(extra_solar = SolarModuleMcxn))]
    #[derive(Debug, Clone, Copy)]
    pub struct ExtraSolarMcxn {}

    /// Attitude control: 4 reaction wheels, each with its controller card.
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    #[sysml::connect(from = wheels[0].can, to = core.c3.can)]
    pub struct ReactionWheels {
        #[sysml::part]
        pub wheels: [ReactionWheelCard; 4],
    }

    /// Mission 2, the Cirrus Flux Camera: the CFC processor with its SWIR sensor.
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    #[sysml::connect(from = cfc.can, to = core.c3.can)]
    pub struct CirrusFluxCamera {
        #[sysml::part]
        pub cfc: CfcProcessorCard,
    }

    /// The diode test card (OreSat0.5).
    #[sysml::feature(core = OresatBusCore)]
    #[derive(Debug, Clone, Copy)]
    #[sysml::connect(from = diode_test.can, to = core.c3.can)]
    pub struct DiodeTest {
        #[sysml::part]
        pub diode_test: DiodeTestCard,
    }
}
