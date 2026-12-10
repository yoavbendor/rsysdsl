/// The module library: every OreSat card, panel and structure is defined once here, with the
/// processor variants OreSat1 uses.
#[sysml::package(name = "OresatBusModules", require_source, layer = "modules")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod modules {
    use super::*;

    /// The microcontroller or Linux module a card runs on (`processor` column of cards.csv).
    #[sysml::enum_def]
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub enum Processor {
        #[default]
        Stm32,
        Mcxn,
        Octavo,
    }

    /// The CAN bus every card's microcontroller talks on.
    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct CanPort {}

    /// A card on the OreSat CAN bus.
    #[sysml::module(abstract)]
    #[derive(Debug, Clone, Copy)]
    pub struct BusCard {
        #[sysml::port]
        pub can: CanPort,
    }

    /// The OreSat structure: 4 anodized aluminum frames, scalable from 1U to 3U.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct Structure {
        /// Source: OreSat bus subsystems (line 89): "structure that can be scaled from 1U to 3U"
        #[sysml::attr(dimensionless, default = 1.0)]
        pub size_u: f64,
    }

    /// The 2U structure of OreSat0.5 and OreSat1.
    #[sysml::module(variant_of = Structure)]
    #[derive(Debug, Clone, Copy)]
    pub struct Structure2U {
        /// Source: OreSat0.5 (line 1): "OreSat0.5 is a 2U CubeSat"
        #[sysml::attr(redefines = "sizeU", dimensionless, default = 2.0)]
        pub size_u: f64,
    }

    /// C3 onboard computer: ARM Cortex M4, 16 GB eMMC, UHF radio, L band receiver; the CAN hub.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct C3Card {
        #[sysml::port(redefines)]
        pub can: Conjugated<CanPort>,
        /// Source: Rows of oresat0/cards.csv (line 3): row 2, c3: processor = octavo
        #[sysml::attr(default = Processor::Octavo)]
        pub processor: Processor,
        /// Source: OreSat bus subsystems (line 89): "ARM Cortex M4 on board computer, 16 GB eMMC memory"
        #[sysml::attr(dimensionless, default = 16.0)]
        pub emmc_gb: f64,
    }

    /// Battery card: two 2S1P packs of 18650 Li-ion cells.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
        /// Source: Rows of oresat0/cards.csv (line 3): row 3, battery_1: processor = stm32
        #[sysml::attr(default = Processor::Stm32)]
        pub processor: Processor,
        /// Source: OreSat bus subsystems (line 89): "a card gives us a capacity of 7.2 V (nominal)  at 5.2 Ah = 37 Wh"
        #[sysml::attr(default = 37.0 * WH, unit = "J")]
        pub capacity: Quantity<f64>,
        /// Source: OreSat bus subsystems (line 89): "a card gives us a capacity of 7.2 V (nominal)"
        #[sysml::attr(default = 7.2, unit = "V")]
        pub nominal_voltage: Quantity<f64>,
    }

    /// The battery card on an MCX-N microcontroller (OreSat1).
    #[sysml::module(variant_of = BatteryCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct BatteryCardMcxn {
        /// Source: Rows of oresat1/cards.csv (line 3): row 3, battery_1: processor = mcxn
        #[sysml::attr(redefines = "processor", default = Processor::Mcxn)]
        pub processor: Processor,
    }

    /// Solar module: one per 1U face, two 30% GaAs cells and a maximum power point tracker.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModule {
        #[sysml::port(redefines)]
        pub can: CanPort,
        /// Source: Rows of oresat0/cards.csv (line 3): row 4, solar_1: processor = stm32
        #[sysml::attr(default = Processor::Stm32)]
        pub processor: Processor,
        /// Source: OreSat bus subsystems (line 89): "We get about 2 watts/module in full sun."
        #[sysml::attr(default = 2.0, unit = "W")]
        pub power_full_sun: Quantity<f64>,
        /// Source: OreSat bus subsystems (line 89): "Each module has two 30% efficient GaAs solar cells"
        #[sysml::attr(dimensionless, default = 0.30)]
        pub cell_efficiency: f64,
    }

    /// The solar module on an MCX-N microcontroller (OreSat1).
    #[sysml::module(variant_of = SolarModule)]
    #[derive(Debug, Clone, Copy)]
    pub struct SolarModuleMcxn {
        /// Source: Rows of oresat1/cards.csv (line 3): row 4, solar_1: processor = mcxn
        #[sysml::attr(redefines = "processor", default = Processor::Mcxn)]
        pub processor: Processor,
    }

    /// Star tracker: an AR0134 camera running openstartracker.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct StarTrackerCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
        /// Source: Rows of oresat0/cards.csv (line 3): row 8, star_tracker_1: processor = octavo
        #[sysml::attr(default = Processor::Octavo)]
        pub processor: Processor,
    }

    /// SDR GPS receiver (MAX2771).
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct GpsCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
        /// Source: Rows of oresat0/cards.csv (line 3): row 9, gps: processor = octavo
        #[sysml::attr(default = Processor::Octavo)]
        pub processor: Processor,
    }

    /// ADCS card: 6 DOF IMU, reads the magnetometers.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct AdcsCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
        /// Source: Rows of oresat0/cards.csv (line 3): row 10, adcs: processor = stm32
        #[sysml::attr(default = Processor::Stm32)]
        pub processor: Processor,
    }

    /// The ADCS card on an MCX-N microcontroller (OreSat1).
    #[sysml::module(variant_of = AdcsCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct AdcsCardMcxn {
        /// Source: Rows of oresat1/cards.csv (line 3): row 12, adcs: processor = mcxn
        #[sysml::attr(redefines = "processor", default = Processor::Mcxn)]
        pub processor: Processor,
    }

    /// DxWiFi: 802.11b-from-space experiment (Octavo + AR9271 + S band PA).
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct DxWifiCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
        /// Source: Rows of oresat0/cards.csv (line 3): row 11, dxwifi: processor = octavo
        #[sysml::attr(default = Processor::Octavo)]
        pub processor: Processor,
    }

    /// Reaction wheel controller card, one per wheel motor.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct ReactionWheelCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
        /// Source: Rows of oresat0_5/cards.csv (line 3): row 13, rw_1: processor = stm32
        #[sysml::attr(default = Processor::Stm32)]
        pub processor: Processor,
    }

    /// CFC sensor: the SWIR camera; a child of the CFC processor, with no processor of its own.
    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcSensorCard {}

    /// CFC processor card, carrying its sensor.
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct CfcProcessorCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
        /// Source: Rows of oresat0_5/cards.csv (line 3): row 18, cfc_processor: processor = octavo, child = cfc_sensor
        #[sysml::attr(default = Processor::Octavo)]
        pub processor: Processor,
        #[sysml::part]
        pub sensor: CfcSensorCard,
    }

    /// Diode test card (OreSat0.5 only).
    #[sysml::module]
    #[sysml::specializes(BusCard)]
    #[derive(Debug, Clone, Copy)]
    pub struct DiodeTestCard {
        #[sysml::port(redefines)]
        pub can: CanPort,
        /// Source: Rows of oresat0_5/cards.csv (line 3): row 20, diode_test: processor = stm32
        #[sysml::attr(default = Processor::Stm32)]
        pub processor: Processor,
    }
}
