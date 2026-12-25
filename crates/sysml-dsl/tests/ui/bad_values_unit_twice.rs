use sysml_dsl::measures::Seconds;
use sysml_dsl::prelude::*;

// BUG: the type says seconds, the attribute bytes.
#[sysml::part(values)]
#[derive(Debug, Clone, PartialEq)]
pub struct Camera {
    #[sysml::attr(unit = "B")]
    pub delay: Seconds,
}

fn main() {}
