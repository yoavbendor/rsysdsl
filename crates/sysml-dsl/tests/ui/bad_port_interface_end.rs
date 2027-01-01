use sysml_dsl::prelude::*;
use sysml_dsl::Conjugated;

#[sysml::port]
#[derive(Default)]
pub struct UsbPort;

#[sysml::port]
#[sysml::specializes(UsbPort)]
#[derive(Default)]
pub struct Usb3Port;

#[sysml::port]
#[sysml::specializes(UsbPort)]
#[derive(Default)]
pub struct UsbCPort;

#[sysml::interface]
pub struct Cable {
    #[sysml::end]
    pub a: UsbCPort,
    #[sysml::end]
    pub b: Conjugated<UsbCPort>,
}

#[sysml::part]
#[derive(Default)]
pub struct Host {
    #[sysml::port]
    pub p: UsbPort,
}

#[sysml::part]
#[derive(Default)]
pub struct Device {
    #[sysml::port]
    pub p: Conjugated<UsbCPort>,
}

// BUG: the cable takes a UsbCPort, and the host has any UsbPort.
#[sysml::part]
#[sysml::connect(interface = Cable, from = host.p, to = device.p)]
#[derive(Default)]
pub struct Desk {
    #[sysml::part]
    pub host: Host,
    #[sysml::part]
    pub device: Device,
}

fn main() {}
