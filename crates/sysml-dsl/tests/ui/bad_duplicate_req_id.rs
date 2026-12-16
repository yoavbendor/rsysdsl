use sysml_dsl::prelude::*;

#[sysml::package(name = "DupReqPkg")]
pub mod dup_req_pkg {
    use super::*;

    #[sysml::requirement(id = "REQ-DUP")]
    #[derive(Default)]
    pub struct FirstReq;

    #[sysml::requirement(id = "REQ-DUP")]
    #[derive(Default)]
    pub struct SecondReq;
}

fn main() {}
