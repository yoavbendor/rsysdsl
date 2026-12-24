use sysml_dsl::prelude::*;
use sysml_dsl::ir::Model;
#[sysml::package(name = "P")]
#[sysml::import("ScalarValues::*")]
pub mod p {
    use super::*;
    /// ends early */ part def Injected; /* rest
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct Tank {
        #[sysml::attr(default = 0.0, dimensionless)]
        pub level: f64,
        #[sysml::attr(default = 0, dimensionless)]
        pub n: u32,
    }
    #[sysml::calc]
    pub fn half(n: u32) -> u32 { n / 2 }
    #[sysml::calc]
    pub fn less(n: u32, k: u32) -> u32 { n - k }
    #[sysml::action]
    pub fn cut(tank: &mut Tank) { tank.n = tank.level as u32; tank.level = (tank.n / 2) as f64; }
}
fn main() {
    let text = sysml_emit::emit_model(&Model::new(vec![p::sysml_package()]));
    println!("{text}");
    println!("half(3) = {}", p::half(3));
    let mut t = p::Tank { level: 7.9, n: 0 }; p::cut(&mut t); println!("cut 7.9 -> n {} level {}", t.n, t.level);
    let r = sysml_emit::audit_model_with_stdlib("p", &Model::new(vec![p::sysml_package()]), None, None, true);
    println!("audit ok {} errors {:?}", r.ok, r.validation_warnings);
    let a = Quantity::new(1.0, "N"); let b = Quantity::new(1.0, "kN");
    println!("2 N > 1 kN: {}", Quantity::new(2.0,"N") > Quantity::new(1.0,"kN")); println!("cmp {:?} eq {}", a.partial_cmp(&b), a == b);
}
