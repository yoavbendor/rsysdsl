//! A `String` or `&'static str` attribute's `default`/`value` is text, emitted as a SysML string
//! literal. Found by a product-line eval: `default = "Flight 7"` came out unquoted, the Rust side
//! compiled and the audit failed with `expected ; or {, found 7`.

use sysml_dsl::prelude::*;

#[sysml::package(name = "Labels")]
#[sysml::import("ScalarValues::*")]
pub mod labels {
    use super::*;

    /// A label with text attributes.
    #[sysml::part]
    #[derive(Debug, Clone, Default)]
    pub struct Label {
        /// Owned text with a space in it.
        #[sysml::attr(dimensionless, default = "Flight 7")]
        pub title: String,
        /// Borrowed text with a quote in it.
        #[sysml::attr(dimensionless, value = "Say \"hi\"")]
        pub greeting: &'static str,
        /// Already a SysML literal: kept as written.
        #[sysml::attr(dimensionless, default = "\"as is\"")]
        pub note: String,
    }
}

#[test]
fn string_defaults_are_quoted_and_audit_clean() {
    let model = Model::new(vec![labels::sysml_package()]);
    let sysml = sysml_emit::emit_model(&model);
    assert!(
        sysml.contains(r#"attribute title : String default "Flight 7""#),
        "{sysml}"
    );
    assert!(
        sysml.contains(r#"attribute greeting : String = "Say \"hi\"""#),
        "{sysml}"
    );
    assert!(
        sysml.contains(r#"attribute note : String default "as is""#),
        "{sysml}"
    );
    let audit = sysml_analyze::audit_model_with_stdlib("labels", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_warnings == 0,
        "{audit:#?}\n{sysml}"
    );
}
