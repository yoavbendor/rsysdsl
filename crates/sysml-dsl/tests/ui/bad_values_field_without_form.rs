use sysml_dsl::prelude::*;

// BUG: in a `values` type every setting must have a SysML form, or a stated reason for none.
#[sysml::part(values)]
#[derive(Debug, Clone, PartialEq)]
pub struct Switch {
    #[sysml::attr(unit = "bit/s", default = 1e9)]
    pub speed_bps: f64,
    pub buffer_b: f64,
    #[sysml::skip]
    pub frames: u64,
}

fn main() {}
