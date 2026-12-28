#[sysml::package(name = "FanStructure")]
#[sysml::import("SI::*")]
pub mod fan_structure {
    use super::*;

    #[sysml::part]
    pub struct Blade {}

    /// What every model has, declared once.
    #[sysml::part(abstract)]
    pub struct FanPlatform {
        #[sysml::attr(unit = "kg", tbd_value = "varies by model")]
        pub dry_mass: Quantity<f64>,
        /// Source: Fan sheet › Rotor (line 4): "three to five blades"
        #[sysml::part(mult = "3..5")]
        pub blade: [Blade; 3],
    }

    #[sysml::part]
    #[sysml::specializes(FanPlatform)]
    pub struct F20 {
        /// Source: Fan sheet › F20 (line 9): "dry mass of 2.1 kg"
        #[sysml::attr(redefines, default = 2.1, unit = "kg")]
        pub dry_mass: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::specializes(FanPlatform)]
    pub struct F40 {
        /// Source: Fan sheet › F40 (line 14): "dry mass of 4.3 kg"
        #[sysml::attr(redefines, default = 4.3, unit = "kg")]
        pub dry_mass: Quantity<f64>,
        /// Source: Fan sheet › F40 (line 15): "five blades"
        #[sysml::part(redefines = "blade", mult = "5")]
        pub blade: [Blade; 5],
    }
}
