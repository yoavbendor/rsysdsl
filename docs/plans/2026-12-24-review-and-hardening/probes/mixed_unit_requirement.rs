use sysml_dsl::prelude::*; use sysml_dsl::ir::Model;
#[sysml::package(name = "Q")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("ISQ::*")]
pub mod q { use super::*;
  #[sysml::requirement(id = "R1")] #[sysml::require_constraint(mass_a <= mass_b)]
  pub struct R { #[sysml::attr(unit = "g", default = 500.0)] pub mass_a: Quantity<f64>, #[sysml::attr(unit = "kg", default = 1.0)] pub mass_b: Quantity<f64> }
  #[sysml::requirement(id = "R2")] #[sysml::require_constraint(t_a + t_b <= t_max)]
  pub struct R2 { #[sysml::attr(unit = "min", default = 1.0)] pub t_a: Quantity<f64>, #[sysml::attr(unit = "s", default = 10.0)] pub t_b: Quantity<f64>, #[sysml::attr(unit = "s", default = 30.0)] pub t_max: Quantity<f64> }
  #[sysml::part] #[sysml::satisfy(req = R)] #[sysml::satisfy(req = R2)]
  #[derive(Debug, Clone, Copy)]
  pub struct Tank { #[sysml::attr(unit = "g", default = 500.0)] pub load: Quantity<f64>, #[sysml::attr(unit = "kg", default = 1.0)] pub limit: Quantity<f64> }
  #[sysml::item] #[derive(Debug, Clone, Copy)] pub struct Tick {}
  #[sysml::state(subject = Tank)] #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum M { #[sysml::initial] #[sysml::transition(on = Tick, guard = subject.load > subject.limit, to = Over)] Ok, Over }
}
fn main(){ let m=Model::new(vec![q::sysml_package()]);
 println!("rust R {:?} R2 {:?}", q::R::default().evaluate(), q::R2::default().evaluate());
 let t=q::Tank::default(); println!("guard 500 g > 1 kg -> {:?}", q::M::Ok.step_with(&q::Tick{},&t));
 let r=serde_json::to_value(sysml_emit::audit_model_with_stdlib("p",&m,None,None,true)).unwrap(); println!("audit ok {} evals {}", r["ok"], r["requirement_evaluations"]);
 let l=serde_json::to_value(sysml_emit::lint_model("p",&m)).unwrap(); println!("lint {}", l["findings"].as_array().map(|a|a.iter().map(|f|f["rule"].to_string()).collect::<Vec<_>>().join(",")).unwrap_or(l.to_string().chars().take(200).collect()));
}
