//! Vendor-independent Rust contracts for network models.
//!
//! These contracts lower into the existing resolved simulation specification.
//! They do not replace SysML architecture definitions or encode vendor defaults.

/// A storage capacity measured in whole bytes.
///
/// The upper bound ensures exact conversion to the current f64-based runtime
/// specification. Zero is valid and means that the queue cannot admit a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteCapacity(u64);

impl ByteCapacity {
    pub const fn new(bytes: u64) -> Result<Self, &'static str> {
        if bytes > (1_u64 << 53) {
            return Err("byte capacity exceeds the exact runtime integer range");
        }
        Ok(Self(bytes))
    }

    pub const fn bytes(self) -> u64 {
        self.0
    }
}

/// Eight-class strict-priority egress policy; queue 7 is served first.
///
/// `None` capacity leaves a queue bounded by the bridge's shared buffer, if
/// present. Capacities and PCP mapping are explicit model choices.
///
/// Invalid fixed policies can be rejected during Rust compilation:
/// ```compile_fail
/// use sysml_net::model::EgressQueuePolicy;
/// const POLICY: EgressQueuePolicy = match EgressQueuePolicy::new(
///     [0, 1, 2, 3, 4, 5, 6, 8], [None; 8],
/// ) {
///     Ok(policy) => policy,
///     Err(_) => panic!("invalid queue policy"),
/// };
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EgressQueuePolicy {
    pcp_to_queue: [u8; 8],
    capacities: [Option<ByteCapacity>; 8],
}

impl EgressQueuePolicy {
    /// Const construction lets Rust-authored models validate fixed policies at
    /// compile time by matching the result in a const context.
    pub const fn new(
        pcp_to_queue: [u8; 8],
        capacities: [Option<ByteCapacity>; 8],
    ) -> Result<Self, &'static str> {
        let mut i = 0;
        while i < 8 {
            if pcp_to_queue[i] >= 8 {
                return Err("PCP mapping references a queue outside 0..8");
            }
            i += 1;
        }
        Ok(Self {
            pcp_to_queue,
            capacities,
        })
    }

    pub const fn pcp_to_queue(&self) -> &[u8; 8] {
        &self.pcp_to_queue
    }

    pub const fn capacities(&self) -> &[Option<ByteCapacity>; 8] {
        &self.capacities
    }
}
