//! Top-level recursive-descent parser for `.msysml` scripts and incremental patch scripts.

use sysml_ir::product_line::PlRole;

use crate::ast::{MicroScript, PkgItem, PkgMode, PkgStmt, RemovePatch, ScriptItem, SetAttrPatch};
use crate::diag::MicroDiagnostic;
use crate::lexer::{tokenize, Tok};
use crate::parse_behavior::{
    parse_action_decl, parse_calc_decl, parse_logic_clause, parse_req_decl, parse_state_decl,
};
use crate::parse_part::{
    parse_dotted, parse_interface_decl, parse_item_decl, parse_part_decl, parse_port_decl,
    parse_variation_decl,
};
use crate::parse_util::{parse_attr_value, parse_opt_unit, Cursor};

/// Parse a `.msysml` source string into a [`MicroScript`], returning structured diagnostics on error.
pub(crate) fn parse_script(input: &str) -> Result<MicroScript, Vec<MicroDiagnostic>> {
    let tokens = tokenize(input).map_err(|(line, msg)| {
        vec![MicroDiagnostic::error(
            "parse_error",
            format!("line {line}"),
            msg,
            "fix the lexer error in the `.msysml` source",
        )]
    })?;
    let mut c = Cursor::new(tokens);
    let mut script = MicroScript::default();
    while !c.at_eof() {
        let doc = c.take_docs();
        if c.at_eof() {
            break;
        }
        let res = parse_top_item(&mut c, &mut script, doc);
        if let Err((line, msg)) = res {
            return Err(vec![MicroDiagnostic::error(
                "parse_error",
                format!("line {line}"),
                msg,
                "check `.msysml` syntax (pkg / upsert pkg / in pkg, part / module / core / feature / product / req / calc / state / set / remove)",
            )]);
        }
    }
    Ok(script)
}

fn parse_pkg_stmt(
    c: &mut Cursor,
    mode: PkgMode,
    is_library: bool,
    doc: Option<String>,
) -> Result<PkgStmt, (usize, String)> {
    let name = c.expect_ident()?;
    let layer = parse_pkg_layer(c)?;
    let mut items = Vec::new();
    c.expect_sym('{')?;
    while !c.at_sym('}') && !c.at_eof() {
        let idoc = c.take_docs();
        if c.at_sym('}') {
            break;
        }
        items.push(parse_pkg_item(c, idoc)?);
    }
    c.expect_sym('}')?;
    Ok(PkgStmt {
        name,
        mode,
        is_library,
        layer,
        doc,
        items,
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

fn parse_pkg_item(c: &mut Cursor, doc: Option<String>) -> Result<PkgItem, (usize, String)> {
    let is_library = c.eat_kw("library");
    let is_abstract = c.eat_kw("abstract");
    let is_symmetric = c.eat_kw("symmetric");
    let is_individual = c.eat_kw("individual");
    if c.eat_kw("pkg") {
        return Ok(PkgItem::SubPkg(parse_pkg_stmt(
            c,
            PkgMode::Declare,
            is_library,
            doc,
        )?));
    }
    if c.eat_kw("import") {
        let mut target = c.expect_ident()?;
        if c.eat_sym(':') {
            c.expect_sym(':')?;
            let _ = c.eat_sym('*');
        }
        if !target.ends_with("::*") {
            target = target.trim_end_matches("::").to_string();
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
    if c.eat_kw("usage") && c.eat_kw("part") {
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
    c.err(format!("unexpected item keyword {:?}", c.peek().kind))
}
