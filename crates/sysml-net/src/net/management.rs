//! A switch's management controller: a small CPU on an internal port of the switch core.
//!
//! Many switches have a port that leaves the core inside the box (often `port0`) and ends at a
//! microcontroller. That one CPU writes the classifier (TCAM) and VLAN tables, keeps the
//! settings in its flash, updates itself, and runs the gPTP of **every** port and **every**
//! domain of the switch. The ports still take the hardware timestamps, but each message then
//! waits for the same CPU, so ports and clocks that share nothing else can disturb each other.
//!
//! It is optional ([`crate::net::Bridge::management`]). A bridge without one handles gPTP at no
//! cost, as if every port had its own logic.
//!
//! The default times are plausible for a mid-range microcontroller that reaches the switch over
//! a serial register bus. They are not from a data sheet: measure yours and set them.

use super::{MulticastControl, SwitchManagement};
use crate::net::us;

/// The controller's run state at the last time the run published it. Counts are since t = 0.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ManagementLive {
    /// `running`, `updating` (writing a new image) or `booting`; empty before the run starts.
    pub state: &'static str,
    /// Time the CPU has worked.
    pub busy_s: f64,
    /// Tasks waiting for the CPU.
    pub queue: u32,
    /// Tasks and messages lost: full queue, or the CPU was booting.
    pub dropped: u64,
}

impl MulticastControl {
    fn check(&self) -> Result<(), String> {
        for (name, v) in [
            ("memory", self.memory_b.0),
            ("membershipSize", self.membership_b.0),
        ] {
            if !(v.is_finite() && v >= 1.0) {
                return Err(format!("{name} must be at least 1 B"));
            }
        }
        let (interval, response) = (self.query_interval_s.0, self.max_response_s.0);
        if !(interval.is_finite() && interval >= 1e-3) {
            return Err("queryInterval must be at least 1 ms".into());
        }
        if !(response >= 0.0 && response < interval) {
            return Err("maxResponseTime must be shorter than queryInterval".into());
        }
        Ok(())
    }
}

impl SwitchManagement {
    /// What makes these settings unusable for `bridge_ports` and `rules`, if anything.
    pub(crate) fn check(&self, bridge_ports: &[&str], rules: &[&str]) -> Result<(), String> {
        if self.port.is_empty() || bridge_ports.contains(&self.port.as_str()) {
            return Err(format!(
                "internal port `{}` must have a name of its own, not that of a front port",
                self.port
            ));
        }
        let positive = |name: &str, v: f64| match v.is_finite() && v > 0.0 {
            true => Ok(()),
            false => Err(format!("{name} must be positive")),
        };
        positive("linkSpeed", self.link_speed_bps.0)?;
        positive("flashSector", self.flash_sector_b.0)?;
        if let Some(p) = self.background_period_s {
            // The run would never get past one instant.
            positive("backgroundPeriod", p.0)?;
            if p < us(1.0) {
                return Err("backgroundPeriod must be at least 1 us".into());
            }
        }
        if let Some(multicast) = &self.multicast {
            multicast.check().map_err(|e| format!("multicast.{e}"))?;
        }
        if self.queue_limit == 0 {
            return Err("queueLimit must be at least 1".into());
        }
        let known = |r: &String| rules.contains(&r.as_str());
        let named = self.events.iter().flat_map(|e| {
            let rules = e.disable_rules.iter().chain(&e.enable_rules);
            rules.map(move |r| (format!("event `{}`", e.name), r))
        });
        let off = self.inactive_rules.iter();
        for (who, r) in off.map(|r| ("inactiveRules".into(), r)).chain(named) {
            if !known(r) {
                return Err(format!("{who}: the bridge has no TCAM rule `{r}`"));
            }
        }
        for (name, v) in [
            ("linkLatency", self.link_latency_s.0),
            ("settingsSize", self.settings_b.0),
            ("bootTime", self.boot_time_s.0),
        ]
        .into_iter()
        .chain(
            self.events
                .iter()
                .flat_map(|e| [("atTime", e.at_s.0), ("imageSize", e.image_b.0)]),
        ) {
            if !(v.is_finite() && v >= 0.0) {
                return Err(format!("{name} must not be negative"));
            }
        }
        Ok(())
    }
}
