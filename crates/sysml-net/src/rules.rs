//! The rules on single numbers of a network. They are `const fn`, so the same rule runs while
//! rustc compiles a model ([`crate::network!`]) and when a model is read, lowered and simulated.

/// An 802.1Q VLAN ID a port can carry: 1..=4094.
pub const fn is_vlan_id(vid: u16) -> bool {
    vid != 0 && is_vlan_tag(vid)
}

/// A VLAN ID as a tag holds it: also 0, a priority tag without a VLAN.
pub const fn is_vlan_tag(vid: u16) -> bool {
    vid <= 4094
}

/// An egress queue or a priority (PCP): 0..=7.
pub const fn is_queue(queue: u8) -> bool {
    queue <= 7
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bounds_are_the_standard_ones() {
        assert!(!is_vlan_id(0) && is_vlan_id(1) && is_vlan_id(4094) && !is_vlan_id(4095));
        assert!(is_vlan_tag(0) && !is_vlan_tag(4095));
        assert!(is_queue(7) && !is_queue(8));
    }
}
