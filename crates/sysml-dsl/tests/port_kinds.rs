//! A port connects to a port that is a special kind of it, however far down. This file compiles.

use sysml_dsl::prelude::*;
use sysml_dsl::Conjugated;

#[sysml::item]
#[derive(Default)]
pub struct Data;

#[sysml::port]
#[derive(Default)]
pub struct UsbPort {
    #[sysml::out]
    pub data: Data,
}

#[sysml::port]
#[derive(Default)]
pub struct PoweredPort;

#[sysml::port]
#[sysml::specializes(PoweredPort, UsbPort)]
#[derive(Default)]
pub struct Usb3Port;

#[sysml::port]
#[sysml::specializes(Usb3Port)]
#[derive(Default)]
pub struct Usb4Port;

/// The same on both sides.
#[sysml::port]
#[derive(Default)]
pub struct BusPort {
    #[sysml::inout]
    pub data: Data,
}

#[sysml::port]
#[sysml::specializes(BusPort)]
#[derive(Default)]
pub struct FastBusPort;

#[sysml::interface]
pub struct UsbCable {
    #[sysml::end]
    pub host: UsbPort,
    #[sysml::end]
    pub device: Conjugated<UsbPort>,
}

#[sysml::interface]
pub struct ToNewer {
    #[sysml::end]
    pub host: UsbPort,
    #[sysml::end]
    pub device: Conjugated<Usb3Port>,
}

#[sysml::part]
#[derive(Default)]
pub struct Host {
    #[sysml::port]
    pub usb: UsbPort,
    #[sysml::port]
    pub usb3: Usb3Port,
    #[sysml::port]
    pub bus: BusPort,
}

#[sysml::part]
#[derive(Default)]
pub struct Device {
    #[sysml::port]
    pub usb: Conjugated<UsbPort>,
    #[sysml::port]
    pub usb3: Conjugated<Usb3Port>,
    #[sysml::port]
    pub usb4: Conjugated<Usb4Port>,
    #[sysml::port]
    pub powered: Conjugated<PoweredPort>,
    #[sysml::port]
    pub bus: FastBusPort,
    #[sysml::port]
    pub far_bus: Conjugated<FastBusPort>,
}

#[sysml::part]
#[sysml::connect(from = host.usb, to = device.usb)]
#[sysml::connect(from = host.usb, to = device.usb3)]
#[sysml::connect(from = host.usb, to = device.usb4)]
#[sysml::connect(from = host.usb3, to = device.usb)]
#[sysml::connect(from = host.usb3, to = device.usb4)]
#[sysml::connect(from = host.usb3, to = device.powered)]
#[sysml::connect(from = device.usb4, to = host.usb)]
#[sysml::connect(from = device.usb, to = host.usb3)]
#[sysml::connect(from = host.bus, to = device.bus)]
#[sysml::connect(from = device.bus, to = host.bus)]
#[sysml::connect(from = host.bus, to = device.far_bus)]
#[sysml::connect(interface = UsbCable, from = host.usb, to = device.usb4)]
#[sysml::connect(interface = UsbCable, from = host.usb3, to = device.usb)]
#[sysml::connect(interface = UsbCable, from = host.usb3, to = device.usb3)]
#[sysml::connect(interface = ToNewer, from = host.usb, to = device.usb4)]
#[derive(Default)]
pub struct Desk {
    #[sysml::part]
    pub host: Host,
    #[sysml::part]
    pub device: Device,
}

#[test]
fn ports_of_a_special_kind_connect() {
    assert_eq!(Desk::part_def().connections.len(), 15);
}
