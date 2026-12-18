//! [`Network`] -> [`NetSpec`]: the same resolved specification [`crate::elaborate`] builds from
//! SysML, with the same warnings, so the simulator, `net-check` and the bounds see no difference.

use super::*;
use crate::spec::NetSpec;

impl Network {
    /// Lower the model into the simulator's resolved specification.
    pub fn to_spec(&self) -> Result<NetSpec, String> {
        todo!("step 1: lowering")
    }
}
