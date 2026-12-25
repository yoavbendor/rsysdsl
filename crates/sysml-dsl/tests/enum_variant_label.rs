//! An enum variant the sources name in a way Rust cannot (`802.11b`): `#[sysml::name("802.11b")]` gives the SysML
//! name, and an attribute set to that variant refers to it by that name.

use sysml_dsl::prelude::*;

#[sysml::package(name = "Radios")]
#[sysml::import("ScalarValues::*")]
pub mod radios {
    use super::*;

    /// The WiFi standards.
    #[sysml::enum_def]
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub enum WifiStandard {
        #[default]
        #[sysml::name("802.11b")]
        Ieee80211b,
        #[sysml::name("802.11n")]
        Ieee80211n,
    }

    /// A WiFi radio.
    #[sysml::part]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct WifiRadio {
        /// Source: Radio.md (line 3): "an 802.11b-from-space system"
        #[sysml::attr(default = WifiStandard::Ieee80211b)]
        pub standard: WifiStandard,
    }
}

#[test]
fn a_variant_named_by_its_label_is_referenced_by_it() {
    let model = Model::new(vec![radios::sysml_package()]);
    let text = sysml_emit::emit_model(&model);
    println!("{text}");
    assert!(text.contains("'802.11b'"), "{text}");
    let audit = sysml_analyze::audit_model_with_stdlib("radios", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_warnings == 0,
        "{audit:#?}\n{text}"
    );
}
