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

use serde::{Deserialize, Serialize};

use super::Live;
use crate::spec::{Dist, DistKind};

/// `SwitchManagement`: the CPU, its internal port, its flash and what it is told to do when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SwitchManagement {
    /// The internal port of the switch core it is on. Not one of the bridge's `ports`.
    pub port: String,
    pub link_speed_bps: f64,
    /// Switch core and PHY latency between a front port and the CPU, each way.
    pub link_latency_s: f64,
    /// Bytes added to a frame on the internal port to name its front port.
    pub port_tag_b: u32,
    /// Tasks that may wait for the CPU. One more is dropped, with its gPTP message.
    pub queue_limit: u32,
    /// Take waiting gPTP work before the rest. A task that runs is never interrupted.
    pub ptp_first: bool,
    /// CPU time to take in one gPTP message.
    pub ptp_receive: Dist,
    /// CPU time to build and send one gPTP message.
    pub ptp_transmit: Dist,
    /// Time to read one hardware timestamp from the switch core (its register bus).
    pub timestamp_read: Dist,
    /// CPU time of one clock servo update (one per Follow_Up from the grandmaster's side).
    pub servo_update: Dist,
    /// Time to write one entry of a switch table (TCAM, VLAN, address).
    pub table_write: Dist,
    /// Other periodic work of the same CPU; `None`: none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_period_s: Option<f64>,
    pub background_work: Dist,
    pub flash_sector_b: f64,
    /// Time to erase and program one flash sector.
    pub flash_sector_write: Dist,
    /// The CPU stands still while a sector is written (code runs from the same flash).
    pub flash_blocks_cpu: bool,
    /// Size of the saved settings.
    pub settings_b: f64,
    /// From reset until the CPU runs again (boot loader, start-up, reading the settings).
    pub boot_time_s: f64,
    /// A reboot also resets the switch core: no frame is forwarded and the tables are empty until
    /// the CPU has written them again. Otherwise the core goes on with what it has.
    pub boot_resets_switch: bool,
    /// The run starts with the CPU booting; otherwise it is already running at t = 0.
    pub cold_start: bool,
    /// The bridge's TCAM rules (by name) that the saved settings do not have: off until an event
    /// enables them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inactive_rules: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<ManagementEvent>,
    #[serde(skip)]
    pub live: Live<ManagementLive>,
}

const fn fixed(mean: f64) -> Dist {
    Dist {
        kind: DistKind::Fixed,
        mean,
        spread: 0.0,
        bound: 0.0,
    }
}

impl Default for SwitchManagement {
    fn default() -> Self {
        Self {
            port: "port0".into(),
            link_speed_bps: 100e6,
            link_latency_s: 5e-6,
            port_tag_b: 4,
            queue_limit: 32,
            ptp_first: false,
            ptp_receive: fixed(20e-6),
            ptp_transmit: fixed(20e-6),
            timestamp_read: fixed(50e-6),
            servo_update: fixed(20e-6),
            table_write: fixed(100e-6),
            background_period_s: None,
            background_work: Dist::default(),
            flash_sector_b: 4096.0,
            flash_sector_write: fixed(45e-3),
            flash_blocks_cpu: true,
            settings_b: 4096.0,
            boot_time_s: 0.2,
            boot_resets_switch: false,
            cold_start: false,
            inactive_rules: Vec::new(),
            events: Vec::new(),
            live: Live::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManagementEventKind {
    /// Write the switch tables, then save the settings to flash if `save`.
    #[default]
    SettingsUpdate,
    /// Write a new image to flash, then reboot.
    FirmwareUpdate,
    Reboot,
}

impl ManagementEventKind {
    /// The kind with this `SysmlStdNet` literal.
    pub fn parse(literal: &str) -> Option<Self> {
        [Self::SettingsUpdate, Self::FirmwareUpdate, Self::Reboot]
            .into_iter()
            .find(|k| k.as_str() == literal)
    }

    /// The `SysmlStdNet` literal.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SettingsUpdate => "settingsUpdate",
            Self::FirmwareUpdate => "firmwareUpdate",
            Self::Reboot => "reboot",
        }
    }
}

/// `ManagementEvent`: something the controller is told to do during the run. Events are done one
/// after the other, in time order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManagementEvent {
    pub name: String,
    pub kind: ManagementEventKind,
    pub at_s: f64,
    /// `SettingsUpdate`: the bridge's TCAM rules (by name) to turn off, then those to turn on.
    /// Each takes effect when the CPU has written it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub disable_rules: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub enable_rules: Vec<String>,
    /// `SettingsUpdate`: further table entries to write (VLANs, addresses). They cost time only.
    pub table_writes: u32,
    /// `SettingsUpdate`: also write the settings to flash. Without it a reboot brings the old
    /// rules back.
    pub save: bool,
    /// `FirmwareUpdate`: size of the image.
    pub image_b: f64,
}

impl Default for ManagementEvent {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: ManagementEventKind::SettingsUpdate,
            at_s: 0.0,
            disable_rules: Vec::new(),
            enable_rules: Vec::new(),
            table_writes: 0,
            save: true,
            image_b: 262_144.0,
        }
    }
}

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
        positive("linkSpeed", self.link_speed_bps)?;
        positive("flashSector", self.flash_sector_b)?;
        if let Some(p) = self.background_period_s {
            // The run would never get past one instant.
            positive("backgroundPeriod", p)?;
            if p < 1e-6 {
                return Err("backgroundPeriod must be at least 1 us".into());
            }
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
            ("linkLatency", self.link_latency_s),
            ("settingsSize", self.settings_b),
            ("bootTime", self.boot_time_s),
        ]
        .into_iter()
        .chain(
            self.events
                .iter()
                .flat_map(|e| [("atTime", e.at_s), ("imageSize", e.image_b)]),
        ) {
            if !(v.is_finite() && v >= 0.0) {
                return Err(format!("{name} must not be negative"));
            }
        }
        Ok(())
    }
}
