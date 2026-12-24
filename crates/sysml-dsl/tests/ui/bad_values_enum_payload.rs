use sysml_dsl::prelude::*;

// BUG: a value inside a variant would be lost.
#[sysml::data]
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Action {
    #[default]
    Count,
    SetPcp(u8),
}

fn main() {}
