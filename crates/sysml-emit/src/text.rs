//! SysML text under way, and the words that many elements share.

use std::fmt::Display;

use sysml_ir::names::{escape_qualified, escape_sysml_name};
use sysml_ir::{Comment, Multiplicity, RefinementDependency, SubjectDecl};

/// The text so far. It knows how many braces are open, so that every line stands where it belongs.
#[derive(Default)]
pub(crate) struct Text {
    text: String,
    depth: usize,
}

impl Text {
    pub(crate) fn finish(self) -> String {
        self.text
    }

    pub(crate) fn push(&mut self, text: impl AsRef<str>) {
        self.text.push_str(text.as_ref());
    }

    /// The first words of a line.
    pub(crate) fn start(&mut self, text: impl AsRef<str>) {
        self.push("    ".repeat(self.depth));
        self.push(text);
    }

    pub(crate) fn line(&mut self, text: impl AsRef<str>) {
        self.start(text);
        self.push("\n");
    }

    /// `{ ... }`
    pub(crate) fn braces(&mut self, body: impl FnOnce(&mut Self)) {
        self.push("{\n");
        self.depth += 1;
        body(self);
        self.depth -= 1;
        self.start("}");
    }

    /// ` { ... }`; nothing, and `false`, when `body` writes nothing.
    pub(crate) fn body(&mut self, body: impl FnOnce(&mut Self)) -> bool {
        let before = self.text.len();
        let mut is_empty = true;
        self.push(" ");
        self.braces(|t| {
            let start = t.text.len();
            body(t);
            is_empty = t.text.len() == start;
        });
        if is_empty {
            self.text.truncate(before);
        }
        !is_empty
    }

    /// `head { ... }`, or `head;` when `body` writes nothing.
    pub(crate) fn element(&mut self, head: impl AsRef<str>, body: impl FnOnce(&mut Self)) {
        self.start(head);
        let has_body = self.body(body);
        self.push(if has_body { "\n" } else { ";\n" });
    }

    /// `head { ... }`, also when `body` writes nothing.
    pub(crate) fn block(&mut self, head: impl AsRef<str>, body: impl FnOnce(&mut Self)) {
        self.start(head);
        self.push(" ");
        self.braces(body);
        self.push("\n");
    }

    pub(crate) fn doc(&mut self, doc: &Option<String>) {
        let Some(doc) = doc else { return };
        let doc = as_comment(doc);
        if !doc.contains('\n') {
            return self.line(format!("doc /* {doc} */"));
        }
        self.line("doc /*");
        for line in doc.lines() {
            self.line(format!("    {}", line.trim()));
        }
        self.line("*/");
    }

    pub(crate) fn comment(&mut self, c: &Comment) {
        let name = with_name(c.name.as_deref().unwrap_or_default());
        self.line(format!("comment{name} /* {} */", as_comment(&c.body)));
    }

    pub(crate) fn subject(&mut self, subject: &Option<SubjectDecl>) {
        if let Some(s) = subject {
            let (name, ty) = (escape_sysml_name(&s.name), escape_qualified(&s.type_name));
            self.line(format!("subject {name} : {ty};"));
        }
    }

    pub(crate) fn refinements(&mut self, refinements: &[RefinementDependency]) {
        for r in refinements {
            let client = escape_qualified(&r.client);
            let supplier = escape_qualified(&r.supplier);
            self.line(format!("#refinement dependency {client} to {supplier};"));
        }
    }
}

/// `text` for between `/*` and `*/`.
fn as_comment(text: &str) -> String {
    text.trim().replace("*/", "* /")
}

/// `word` where it applies.
pub(crate) fn when(applies: bool, word: &'static str) -> &'static str {
    match applies {
        true => word,
        false => "",
    }
}

/// ` name`, or nothing.
pub(crate) fn with_name(name: &str) -> String {
    match name {
        "" => String::new(),
        name => format!(" {}", escape_sysml_name(name)),
    }
}

/// ` <R-1>`
pub(crate) fn short_name(short: &Option<String>) -> String {
    let short = short.as_deref().map(escape_sysml_name);
    short.map_or(String::new(), |s| format!(" <{s}>"))
}

/// `[1..*]`
pub(crate) fn mult(mult: &Option<Multiplicity>) -> String {
    mult.as_ref().map(|m| m.render()).unwrap_or_default()
}

/// ` : Type`
pub(crate) fn of_type(ty: &Option<String>) -> String {
    with(" : ", &ty.as_deref().map(escape_qualified))
}

/// The value after its keyword or sign, if there is one: ` via port`.
pub(crate) fn with(before: &str, value: &Option<impl Display>) -> String {
    value
        .as_ref()
        .map_or(String::new(), |v| format!("{before}{v}"))
}

fn after(sign: &str, names: &[String], write: impl Fn(&str) -> String) -> String {
    match names {
        [] => String::new(),
        names => {
            let names: Vec<_> = names.iter().map(|n| write(n)).collect();
            format!(" {sign} {}", names.join(", "))
        }
    }
}

/// ` :>> a.b, c`
pub(crate) fn refs(sign: &str, names: &[String]) -> String {
    after(sign, names, format_ref)
}

/// ` : A, B`
pub(crate) fn types(sign: &str, names: &[String]) -> String {
    after(sign, names, escape_qualified)
}

/// ` : Type[1..*] :> a, b`, or without a type ` :> a, b[1..*]`.
pub(crate) fn typing(ty: &str, multiplicity: &Option<Multiplicity>, subsets: &[String]) -> String {
    let (mult, subsets) = (mult(multiplicity), refs(":>", subsets));
    match ty {
        "" => subsets + &mult,
        ty => format!(" : {}{mult}{subsets}", escape_qualified(ty)),
    }
}

/// `abstract part def Name :> General`
pub(crate) fn definition(
    is_abstract: bool,
    kind: &str,
    name: &str,
    specializes: &[String],
) -> String {
    let (is_abstract, name) = (when(is_abstract, "abstract "), escape_sysml_name(name));
    format!("{is_abstract}{kind} def {name}{}", types(":>", specializes))
}

/// Format a qualified name or dot-separated feature chain, escaping individual segments as needed.
pub(crate) fn format_ref(s: &str) -> String {
    let names: Vec<_> = s.split('.').map(escape_qualified).collect();
    names.join(".")
}

/// `text` as a SysML string, with its quotes.
pub(crate) fn string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}
