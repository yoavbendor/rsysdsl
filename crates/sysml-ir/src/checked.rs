//! Does a model come from a crate with the line `sysml_checks!`? What is run or drawn without it
//! says so: a warning in the run, a watermark on the page.
//!
//! The line writes `checked_model()`, which sets [`Model::checked`]. As SysML text the model ends
//! with [`MARK`], so the answer is not lost in a file. It says that the checks are there, not that
//! they passed: `cargo test` and `rsysdsl check` say that.

use crate::Model;

/// The last line of the SysML text of a model with checks.
pub const MARK: &str = "// A crate checks this model with the line sysml_checks!";

/// The warning of a run without checks.
pub const WARNING: &str = "UNCHECKED MODEL: no `sysml_checks!` line behind it. \
     fix: add the line to the Rust model and run its `checked_model()` or `checked_network()`; \
     a `.sysml` file is written by `rsysdsl check`";

/// What a page shows over an unchecked model. It lets clicks through and is printed too.
pub const WATERMARK: &str = r#"<div id="unchecked-model" role="note" style="position:fixed;inset:0;z-index:2147483647;pointer-events:none;print-color-adjust:exact;-webkit-print-color-adjust:exact;background:url(&quot;data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='460' height='300'%3E%3Ctext x='230' y='150' text-anchor='middle' transform='rotate(-28 230 150)' font-family='sans-serif' font-size='34' font-weight='700' fill='%23d1242f' fill-opacity='.16'%3EUNCHECKED MODEL%3C/text%3E%3C/svg%3E&quot;)"><div style="position:absolute;bottom:0;left:0;right:0;padding:4px 12px;text-align:center;font:600 13px system-ui,sans-serif;color:#fff;background:#b3261e">Unchecked model: there is no sysml_checks! line behind it</div></div>"#;

impl Model {
    /// The model of a crate that has the line `sysml_checks!`, which calls this.
    #[doc(hidden)]
    pub fn with_checks(mut self) -> Self {
        self.checked = true;
        self
    }

    /// The page of this model, with the [`WATERMARK`] if it is unchecked.
    pub fn watermarked(&self, mut page: String) -> String {
        if !self.checked {
            let end = page.rfind("</body>").unwrap_or(page.len());
            page.insert_str(end, WATERMARK);
        }
        page
    }
}

/// Does this SysML text end with the [`MARK`]?
pub fn is_marked(text: &str) -> bool {
    text.trim_end().ends_with(MARK)
}

/// `text`, with the [`MARK`] if the model is `checked`.
pub fn marked(mut text: String, checked: bool) -> String {
    if checked {
        text.push('\n');
        text.push_str(MARK);
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unchecked_model_has_the_watermark() {
        let page = || "<body>\"</body>\" is text here<p></p></body></html>".to_string();
        let model = Model::new(vec![]);
        let shown = model.watermarked(page());
        assert!(shown.ends_with(&format!("<p></p>{WATERMARK}</body></html>")));
        assert_eq!(model.with_checks().watermarked(page()), page());
    }

    #[test]
    fn the_mark_is_read_back() {
        assert!(is_marked(&marked("package A {}\n".into(), true)));
        assert!(!is_marked(&marked("package A {}\n".into(), false)));
        assert!(!is_marked(&format!("{MARK}\npackage A {{}}\n")));
    }
}
