//! Ports connect to ports that are a special kind of them, and not to other ones.

use sysml_ir::Severity;
use sysml_micro::MicroSession;

const PORTS: &str = "item Data {} port PoweredPort {} port UsbPort { out data : Data }
    port Usb3Port :> PoweredPort, UsbPort {} port UsbCPort :> UsbPort {} port Usb4Port :> Usb3Port {}
    symmetric port BusPort { inout data : Data } port FastBus :> BusPort {} port SlowBus :> BusPort {}";

/// The codes of the errors when `from` is connected to `to`, both as `Port` or `~Port`.
fn errors(from: &str, to: &str, more: &str, via: &str) -> Vec<String> {
    let src = format!(
        "pkg P {{ {PORTS} {more} part A {{ port p : {from} }} part B {{ port q : {to} }}
           part S {{ part a : A; part b : B; connect a.p -> b.q {via} }} }}"
    );
    let found = MicroSession::new().apply_patch(&src, false);
    let errors = found
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error);
    errors.map(|d| d.code.to_string()).collect()
}

#[test]
fn a_port_connects_to_a_special_kind_of_it() {
    for (from, to) in [
        ("UsbPort", "~UsbPort"),
        ("UsbPort", "~Usb3Port"),
        ("Usb3Port", "~UsbPort"),
        ("~Usb3Port", "UsbPort"),
        ("~UsbPort", "Usb3Port"),
        ("Usb4Port", "~UsbPort"),
        ("UsbPort", "~Usb4Port"),
        ("Usb4Port", "~PoweredPort"),
        ("BusPort", "FastBus"),
        ("FastBus", "BusPort"),
        ("~FastBus", "~BusPort"),
        ("FastBus", "~BusPort"),
    ] {
        assert_eq!(errors(from, to, "", ""), [""; 0], "{from} -> {to}");
    }
    for (from, to, code) in [
        ("Usb3Port", "~UsbCPort", "bad_port_mismatch"),
        ("UsbCPort", "~Usb4Port", "bad_port_mismatch"),
        ("PoweredPort", "~UsbPort", "bad_port_mismatch"),
        ("FastBus", "SlowBus", "bad_port_mismatch"),
        ("UsbPort", "Usb3Port", "bad_port_polarity"),
        ("~Usb3Port", "~UsbPort", "bad_port_polarity"),
    ] {
        assert_eq!(errors(from, to, "", ""), [code], "{from} -> {to}");
    }
}

/// Each port is of the kind of its end, and the two fit each other.
#[test]
fn an_interface_takes_special_kinds_of_its_ends() {
    let cable = |of: &str| format!("interface Cable {{ end host : {of}; end device : ~{of} }}");
    for (from, to, of) in [
        ("UsbPort", "~Usb3Port", "UsbPort"),
        ("~Usb4Port", "Usb3Port", "UsbPort"),
        ("Usb4Port", "~Usb3Port", "Usb3Port"),
    ] {
        let found = errors(from, to, &cable(of), "via Cable");
        assert_eq!(found, [""; 0], "{from} -> {to} via {of}");
    }
    for (from, to, of, code) in [
        ("UsbPort", "~Usb3Port", "Usb3Port", "interface_end_mismatch"),
        ("Usb3Port", "UsbPort", "UsbPort", "interface_end_mismatch"),
        ("Usb3Port", "~UsbCPort", "UsbPort", "bad_port_mismatch"),
    ] {
        let found = errors(from, to, &cable(of), "via Cable");
        assert!(
            found.iter().any(|c| c == code),
            "{from} -> {to} via {of}: {found:?}"
        );
    }
}
