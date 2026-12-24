//! `sysml/SysmlStdNet.sysml` is what the Rust vocabulary says.

use sysml_net::{library::std_net, STD_NET_SYSML};

#[test]
fn the_library_text_is_the_vocabulary() {
    let text = std_net().expect("generate the library");
    if std::env::var_os("REGENERATE").is_some() {
        std::fs::write("sysml/SysmlStdNet.sysml", &text).unwrap();
        return;
    }
    let differs = text
        .lines()
        .zip(STD_NET_SYSML.lines())
        .position(|(a, b)| a != b);
    assert!(
        text == STD_NET_SYSML,
        "sysml/SysmlStdNet.sysml is out of date from line {}; run\n  \
         REGENERATE=1 cargo test -p sysml-net --test library",
        differs.map_or(0, |l| l + 1)
    );
}
