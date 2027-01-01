//! Top-level recursive-descent parser for `.msysml` scripts and incremental patch scripts.

use sysml_ir::product_line::PlRole;

use crate::ast::{MicroScript, PkgItem, PkgMode, PkgStmt, RemovePatch, ScriptItem, SetAttrPatch};
use crate::diag::MicroDiagnostic;
use crate::lexer::{tokenize, Tok, Token};
use crate::parse_behavior::{
    parse_action_decl, parse_calc_decl, parse_logic_clause, parse_req_decl, parse_state_decl,
};
use crate::parse_part::{
    parse_dotted, parse_interface_decl, parse_item_decl, parse_part_decl, parse_port_decl,
    parse_variation_decl,
};
use crate::parse_util::{parse_attr_value, parse_opt_unit, tok_text, Cursor};

/// Parse a `.msysml` source string into a [`MicroScript`], returning structured diagnostics on error.
pub(crate) fn parse_script(input: &str) -> Result<MicroScript, Vec<MicroDiagnostic>> {
    let fix = "fix the lexer error in the `.msysml` source";
    let tokens = tokenize(input).map_err(|e| vec![parse_error(e, fix)])?;
    let bad_numbers: Vec<_> = tokens.iter().filter_map(bad_number).collect();
    if !bad_numbers.is_empty() {
        return Err(bad_numbers);
    }
    let mut c = Cursor::new(tokens);
    let mut script = MicroScript::default();
    while !c.at_eof() {
        let doc = c.take_docs();
        if c.at_eof() {
            break;
        }
        let res = parse_top_item(&mut c, &mut script, doc);
        if let Err(e) = res {
            return Err(vec![parse_error(e, "check `.msysml` syntax (pkg / upsert pkg / in pkg, part / module / core / feature / product / req / calc / state / set / remove)")]);
        }
    }
    script.source = c.into_source_map();
    Ok(script)
}

fn parse_error((line, problem): (usize, String), fix: &str) -> MicroDiagnostic {
    let mut d = MicroDiagnostic::error("parse_error", format!("line {line}"), problem, fix);
    d.line = Some(line);
    d
}

/// A number that a computer cannot hold: it would be computed with infinity, or with 0.
fn bad_number(token: &Token) -> Option<MicroDiagnostic> {
    let Tok::Num(text) = &token.kind else {
        return None;
    };
    let mantissa = text.split(['e', 'E']).next().unwrap_or(text);
    let is_zero = !mantissa.contains(|c: char| ('1'..='9').contains(&c));
    let what = match text.parse::<f64>() {
        Ok(v) if v.is_infinite() => "is too large",
        Ok(v) if v == 0.0 && !is_zero => "is too small and would be 0",
        Ok(_) => return None,
        Err(_) => "is not a number",
    };
    let mut d = MicroDiagnostic::error(
        "bad_number",
        format!("line {}", token.line),
        format!("`{text}` {what}"),
        "write a number between 1e-300 and 1e300, or choose a larger or smaller unit",
    );
    d.line = Some(token.line);
    d.col_start = Some(token.col_start);
    d.col_end = Some(token.col_end);
    Some(d)
}

fn parse_pkg_stmt(
    c: &mut Cursor,
    mode: PkgMode,
    is_library: bool,
    doc: Option<String>,
) -> Result<PkgStmt, (usize, String)> {
    let (line, start) = (c.line(), c.pos);
    let name = c.expect_ident()?;
    let layer = parse_pkg_layer(c)?;
    let (mut items, mut item_lines) = (Vec::new(), Vec::new());
    c.path.push(name.clone());
    c.expect_sym('{')?;
    while !c.at_sym('}') && !c.at_eof() {
        let idoc = c.take_docs();
        if c.at_sym('}') {
            break;
        }
        let (item_line, item_start) = (c.line(), c.pos);
        let item = parse_pkg_item(c, idoc)?;
        if let (Some(name), false) = (item.name(), matches!(item, PkgItem::SubPkg(_))) {
            c.defined(name, item_start);
        }
        items.push(item);
        item_lines.push(item_line);
    }
    c.expect_sym('}')?;
    c.path.pop();
    c.defined(&name, start);
    Ok(PkgStmt {
        name,
        mode,
        is_library,
        layer,
        doc,
        items,
        line,
        item_lines,
    })
}

fn parse_top_item(
    c: &mut Cursor,
    script: &mut MicroScript,
    doc: Option<String>,
) -> Result<(), (usize, String)> {
    if c.eat_kw("use") {
        let target = c.expect_ident()?;
        if target == "std" {
            script.use_std = true;
            c.eat_semi();
            return Ok(());
        }
        return c.err(format!("unknown `use {target}`; expected `use std`"));
    }
    let is_library = c.eat_kw("library");
    let mode = if c.eat_kw("upsert") {
        PkgMode::Upsert
    } else if c.eat_kw("in") {
        PkgMode::Patch
    } else {
        PkgMode::Declare
    };
    if is_library && mode == PkgMode::Patch {
        return c.err(
            "`library` has no effect before `in pkg`: write `library upsert pkg Name { ... }`",
        );
    }
    if !c.eat_kw("pkg") {
        return c.err(format!(
            "expected `pkg`, `library pkg`, `upsert pkg`, `in pkg`, or `use std`, found {:?}",
            c.peek().kind
        ));
    }
    let stmt = parse_pkg_stmt(c, mode, is_library, doc)?;
    script.items.push(ScriptItem::Pkg(stmt));
    Ok(())
}

fn parse_pkg_layer(c: &mut Cursor) -> Result<Option<String>, (usize, String)> {
    if !c.eat_sym('(') {
        return Ok(None);
    }
    let key = c.expect_ident()?;
    if key != "layer" {
        return c.err(format!("unknown package option `{key}`; expected `layer`"));
    }
    c.expect_sym(':')?;
    let val = match c.peek().kind.clone() {
        Tok::Ident(s) | Tok::Str(s) => {
            c.bump();
            s
        }
        _ => return c.err("expected layer name (modules, core, features, products)"),
    };
    c.expect_sym(')')?;
    Ok(Some(val))
}

/// The words that can stand before a definition, and the kinds that each says something about.
const WORDS_BEFORE: [(&str, &[&str]); 4] = [
    ("library", &["pkg"]),
    (
        "abstract",
        &[
            "part",
            "port",
            "item",
            "interface",
            "connection",
            "flowdef",
            "attrdef",
            "viewdef",
            "metadata",
            "module",
            "core",
            "feature",
            "product",
        ],
    ),
    ("symmetric", &["port"]),
    ("individual", &["part"]),
];

/// `abstract` of `abstract part`. One that has no meaning there is an error: it would be lost.
fn parse_words_before(c: &mut Cursor) -> Result<Vec<&'static str>, (usize, String)> {
    let start = c.pos;
    let mut found: Vec<(&str, &[&str])> = Vec::new();
    while let Some(word) = WORDS_BEFORE.into_iter().find(|(word, _)| c.eat_kw(word)) {
        found.push(word);
    }
    for (at, (word, kinds)) in found.iter().enumerate() {
        let is_second = found[..at].iter().any(|(before, _)| before == word);
        let problem = if is_second {
            format!("`{word}` stands here twice")
        } else if !kinds.iter().any(|kind| c.at_kw(kind)) {
            let kinds = kinds.join("`, `");
            let next = tok_text(&c.peek().kind);
            format!("`{word}` has no effect before `{next}`: it can stand before `{kinds}`")
        } else {
            continue;
        };
        c.pos = start + at;
        return c.err(problem);
    }
    Ok(found.into_iter().map(|(word, _)| word).collect())
}

fn parse_pkg_item(c: &mut Cursor, doc: Option<String>) -> Result<PkgItem, (usize, String)> {
    let words = parse_words_before(c)?;
    let has = |word: &str| words.contains(&word);
    let (is_library, is_abstract) = (has("library"), has("abstract"));
    let (is_symmetric, is_individual) = (has("symmetric"), has("individual"));
    if c.eat_kw("pkg") {
        return Ok(PkgItem::SubPkg(parse_pkg_stmt(
            c,
            PkgMode::Declare,
            is_library,
            doc,
        )?));
    }
    if c.eat_kw("import") {
        let target = c.expect_ident()?;
        if c.eat_sym(':') {
            c.expect_sym(':')?;
            let _ = c.eat_sym('*');
        }
        c.eat_semi();
        return Ok(PkgItem::Import(target));
    }
    if c.eat_kw("port") {
        return Ok(PkgItem::Port(parse_port_decl(
            c,
            is_symmetric,
            is_abstract,
            doc,
        )?));
    }
    if c.eat_kw("item") {
        return Ok(PkgItem::Item(parse_item_decl(c, is_abstract, doc)?));
    }
    if c.eat_kw("interface") {
        return Ok(PkgItem::Interface(parse_interface_decl(
            c,
            is_abstract,
            doc,
        )?));
    }
    if c.eat_kw("variation") {
        return Ok(PkgItem::Variation(parse_variation_decl(c, doc)?));
    }
    if c.eat_kw("part") {
        return Ok(PkgItem::Part(parse_part_decl(
            c,
            is_abstract,
            is_individual,
            None,
            doc,
        )?));
    }
    if let Some(item) = parse_pl_item(c, is_abstract, doc.clone())? {
        return Ok(item);
    }
    parse_pkg_item_ext(c, is_abstract, doc)
}

fn parse_pl_item(
    c: &mut Cursor,
    is_abstract: bool,
    doc: Option<String>,
) -> Result<Option<PkgItem>, (usize, String)> {
    let role = if c.eat_kw("module") {
        PlRole::Module
    } else if c.eat_kw("core") {
        PlRole::Core
    } else if c.eat_kw("feature") {
        PlRole::Feature
    } else if c.eat_kw("product") {
        PlRole::Product
    } else {
        return Ok(None);
    };
    Ok(Some(PkgItem::Part(parse_part_decl(
        c,
        is_abstract,
        false,
        Some(role),
        doc,
    )?)))
}

fn parse_pkg_item_ext(
    c: &mut Cursor,
    is_abstract: bool,
    doc: Option<String>,
) -> Result<PkgItem, (usize, String)> {
    use crate::parse_ir_ext::*;
    if c.eat_kw("enum") {
        return Ok(PkgItem::Enum(parse_enum_decl(c, doc)?));
    }
    if c.eat_kw("attrdef") {
        return Ok(PkgItem::AttrDef(parse_attr_def_decl(c, is_abstract, doc)?));
    }
    if c.eat_kw("connection") {
        return Ok(PkgItem::ConnectionDef(parse_conn_def_decl(
            c,
            is_abstract,
            doc,
        )?));
    }
    if c.eat_kw("flowdef") {
        return Ok(PkgItem::FlowDef(parse_flow_def_decl(c, is_abstract, doc)?));
    }
    if c.eat_kw("flow") {
        return Ok(PkgItem::FlowUsage(parse_flow_usage_decl(c)?));
    }
    if c.eat_kw("usage") {
        if !c.eat_kw("part") {
            return c.err("expected `part` after `usage`");
        }
        return Ok(PkgItem::PkgPartUsage(crate::parse_part::parse_part_usage(
            c, doc,
        )?));
    }
    if c.eat_kw("verify") {
        return Ok(PkgItem::Verify(parse_verify_decl(c, doc)?));
    }
    if c.eat_kw("analysis") {
        return Ok(PkgItem::Analysis(parse_analysis_decl(c, doc)?));
    }
    if c.eat_kw("viewdef") {
        return Ok(PkgItem::ViewDef(parse_view_def_decl(c, is_abstract, doc)?));
    }
    if c.eat_kw("view") {
        return Ok(PkgItem::ViewUsage(parse_view_usage_decl(c, doc)?));
    }
    if c.eat_kw("metadata") {
        return Ok(PkgItem::MetadataDef(parse_metadata_def_decl(
            c,
            is_abstract,
            doc,
        )?));
    }
    parse_pkg_item_tail(c, doc)
}

fn parse_pkg_item_tail(c: &mut Cursor, doc: Option<String>) -> Result<PkgItem, (usize, String)> {
    if c.eat_kw("req") {
        return Ok(PkgItem::Req(parse_req_decl(c, doc)?));
    }
    if c.eat_kw("concern") {
        return Ok(PkgItem::Concern(parse_req_decl(c, doc)?));
    }
    if c.eat_kw("calc") {
        return Ok(PkgItem::Calc(parse_calc_decl(c, doc)?));
    }
    if c.eat_kw("action") {
        return Ok(PkgItem::Action(parse_action_decl(c, doc)?));
    }
    if c.eat_kw("state") {
        return Ok(PkgItem::State(parse_state_decl(c, doc)?));
    }
    if c.eat_kw("alloc") || c.eat_kw("allocate") {
        let from = parse_dotted(c)?;
        if !matches!(c.peek().kind, Tok::Arrow) {
            return c.err("expected `->` in allocate");
        }
        c.bump();
        let to = parse_dotted(c)?;
        c.eat_semi();
        return Ok(PkgItem::Alloc(from, to));
    }
    if c.eat_kw("logic_rule") {
        return Ok(PkgItem::LogicClause(parse_logic_clause(c, true)?));
    }
    if c.eat_kw("logic_fact") {
        return Ok(PkgItem::LogicClause(parse_logic_clause(c, false)?));
    }
    parse_patch_op(c)
}

fn parse_patch_op(c: &mut Cursor) -> Result<PkgItem, (usize, String)> {
    if c.eat_kw("set") {
        let path = parse_dotted(c)?;
        let Some((def, attr)) = path.split_once('.') else {
            return c.err("expected `set Def.attr = value [unit]`");
        };
        c.expect_sym('=')?;
        let value = parse_attr_value(c)?;
        let unit = parse_opt_unit(c)?;
        c.eat_semi();
        return Ok(PkgItem::SetAttr(SetAttrPatch {
            target_def: def.into(),
            attr_name: attr.into(),
            value,
            unit,
        }));
    }
    if c.eat_kw("remove") {
        let path = parse_dotted(c)?;
        c.eat_semi();
        let (target_def, member) = match path.split_once('.') {
            Some((d, m)) => (d.into(), Some(m.into())),
            None => (path, None),
        };
        return Ok(PkgItem::Remove(RemovePatch { target_def, member }));
    }
    if let Some(word) = ["satisfy", "exhibit", "connect", "attr"]
        .into_iter()
        .find(|w| c.eat_kw(w))
    {
        return c.err(format!(
            "`{word}` stands inside a part: `part Unit {{ {word} ... }}`"
        ));
    }
    c.err(format!("unexpected item keyword {:?}", c.peek().kind))
}
