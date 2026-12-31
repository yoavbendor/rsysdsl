//! Parsers for extended `sysml-ir` constructs in `.msysml`:
//! `enum`, `attrdef`, `connection`, `flow`, `verify`, `analysis`, `viewdef`, `view`,
//! `metadata`, `timeslice`/`snapshot`, and `bind`.

use crate::ast::{
    AnalysisDecl, AttrDefDecl, ConnDefDecl, EnumDecl, FlowDefDecl, FlowUsageDecl, MetadataDefDecl,
    PortionDecl, ReqDecl, VerifyDecl, ViewDefDecl, ViewUsageDecl,
};
use crate::parse_part::parse_dotted;
use crate::parse_util::{
    parse_attr_decl, parse_calc_let_expr, parse_raw_expr, parse_specializes, Cursor,
};

pub(crate) fn parse_enum_decl(
    c: &mut Cursor,
    doc: Option<String>,
) -> Result<EnumDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let mut variants = Vec::new();
    c.expect_sym('{')?;
    while !c.at_sym('}') && !c.at_eof() {
        let _ = c.take_docs();
        if c.at_sym('}') {
            break;
        }
        variants.push(c.expect_ident()?);
        let _ = c.eat_sym(',') || c.eat_sym(';');
    }
    c.expect_sym('}')?;
    c.eat_semi();
    Ok(EnumDecl {
        name,
        doc,
        variants,
    })
}

pub(crate) fn parse_attr_def_decl(
    c: &mut Cursor,
    is_abstract: bool,
    doc: Option<String>,
) -> Result<AttrDefDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let specializes = parse_specializes(c)?;
    let mut attrs = Vec::new();
    if c.eat_sym('{') {
        while !c.at_sym('}') && !c.at_eof() {
            let adoc = c.take_docs();
            if c.eat_kw("attr") {
                attrs.push(parse_attr_decl(c, None, adoc)?);
            } else {
                return c.err(format!("unexpected token in attrdef `{name}`"));
            }
        }
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(AttrDefDecl {
        name,
        is_abstract,
        specializes,
        doc,
        attrs,
    })
}

pub(crate) fn parse_conn_def_decl(
    c: &mut Cursor,
    is_abstract: bool,
    doc: Option<String>,
) -> Result<ConnDefDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let specializes = parse_specializes(c)?;
    let mut ends = Vec::new();
    let mut attrs = Vec::new();
    if c.eat_sym('{') {
        while !c.at_sym('}') && !c.at_eof() {
            let idoc = c.take_docs();
            if c.eat_kw("end") {
                let ename = c.expect_ident()?;
                c.expect_sym(':')?;
                let ty = c.expect_ident()?;
                c.eat_semi();
                ends.push((ename, ty));
            } else if c.eat_kw("attr") {
                attrs.push(parse_attr_decl(c, None, idoc)?);
            } else {
                return c.err(format!("unexpected token in connection `{name}`"));
            }
        }
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(ConnDefDecl {
        name,
        is_abstract,
        specializes,
        doc,
        ends,
        attrs,
    })
}

pub(crate) fn parse_flow_def_decl(
    c: &mut Cursor,
    is_abstract: bool,
    doc: Option<String>,
) -> Result<FlowDefDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let specializes = parse_specializes(c)?;
    let mut attrs = Vec::new();
    if c.eat_sym('{') {
        while !c.at_sym('}') && !c.at_eof() {
            let idoc = c.take_docs();
            if c.eat_kw("attr") {
                attrs.push(parse_attr_decl(c, None, idoc)?);
            } else {
                return c.err(format!("unexpected token in flow def `{name}`"));
            }
        }
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(FlowDefDecl {
        name,
        is_abstract,
        specializes,
        doc,
        attrs,
    })
}

pub(crate) fn parse_flow_usage_decl(c: &mut Cursor) -> Result<FlowUsageDecl, (usize, String)> {
    let mut name = None;
    let mut type_name = None;
    let mut item_type = None;
    if !c.at_kw("of") && !c.at_kw("from") {
        name = Some(c.expect_ident()?);
        if c.eat_sym(':') {
            type_name = Some(c.expect_ident()?);
        }
    }
    if c.eat_kw("of") {
        item_type = Some(c.expect_ident()?);
    }
    let from = if c.eat_kw("from") {
        Some(parse_dotted(c)?)
    } else {
        None
    };
    let to = if c.eat_kw("to") {
        Some(parse_dotted(c)?)
    } else {
        None
    };
    c.eat_semi();
    Ok(FlowUsageDecl {
        name,
        type_name,
        item_type,
        from,
        to,
    })
}

pub(crate) fn parse_portion_decl(
    c: &mut Cursor,
    is_snapshot: bool,
    doc: Option<String>,
) -> Result<PortionDecl, (usize, String)> {
    let name = c.expect_ident()?;
    c.expect_sym(':')?;
    let type_name = c.expect_ident()?;
    c.eat_semi();
    Ok(PortionDecl {
        is_snapshot,
        name,
        type_name,
        doc,
    })
}

pub(crate) fn parse_verify_decl(
    c: &mut Cursor,
    doc: Option<String>,
) -> Result<VerifyDecl, (usize, String)> {
    let mut passes = ReqDecl {
        name: c.expect_ident()?,
        doc,
        ..Default::default()
    };
    if c.eat_kw("on") {
        passes.subject = Some(c.expect_ident()?);
    }
    let mut verifies = Vec::new();
    if c.eat_sym('{') {
        while !c.at_sym('}') && !c.at_eof() {
            let _ = c.take_docs();
            if c.eat_kw("verifies") {
                let req = c.expect_ident()?;
                let by = match c.eat_kw("by") {
                    true => Some(parse_dotted(c)?),
                    false => None,
                };
                c.eat_semi();
                verifies.push((req, by));
            } else if c.eat_kw("pass") {
                if !c.eat_kw("if") || !passes.requires.is_empty() {
                    return c.err("write one `pass if value <= limit;`, with `and` for more");
                }
                passes.requires.push(parse_calc_let_expr(c, &[';', '}'])?);
                c.eat_semi();
            } else {
                return c.err(format!("unexpected token in verify `{}`", passes.name));
            }
        }
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(VerifyDecl { passes, verifies })
}

pub(crate) fn parse_analysis_decl(
    c: &mut Cursor,
    doc: Option<String>,
) -> Result<AnalysisDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let subject = if c.eat_kw("on") {
        Some(c.expect_ident()?)
    } else {
        None
    };
    let specializes = parse_specializes(c)?;
    let mut asserts = Vec::new();
    if c.eat_sym('{') {
        while !c.at_sym('}') && !c.at_eof() {
            let _ = c.take_docs();
            if c.eat_kw("assert") {
                asserts.push(parse_raw_expr(c, &[';', '}'])?);
                c.eat_semi();
            } else {
                return c.err(format!("unexpected token in analysis `{name}`"));
            }
        }
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(AnalysisDecl {
        name,
        subject,
        specializes,
        doc,
        asserts,
    })
}

pub(crate) fn parse_view_def_decl(
    c: &mut Cursor,
    is_abstract: bool,
    doc: Option<String>,
) -> Result<ViewDefDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let specializes = parse_specializes(c)?;
    if c.eat_sym('{') {
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(ViewDefDecl {
        name,
        is_abstract,
        specializes,
        doc,
    })
}

pub(crate) fn parse_view_usage_decl(
    c: &mut Cursor,
    doc: Option<String>,
) -> Result<ViewUsageDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let type_name = if c.eat_sym(':') {
        Some(c.expect_ident()?)
    } else {
        None
    };
    c.eat_semi();
    Ok(ViewUsageDecl {
        name,
        type_name,
        doc,
    })
}

pub(crate) fn parse_metadata_def_decl(
    c: &mut Cursor,
    is_abstract: bool,
    doc: Option<String>,
) -> Result<MetadataDefDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let specializes = parse_specializes(c)?;
    let mut attrs = Vec::new();
    if c.eat_sym('{') {
        while !c.at_sym('}') && !c.at_eof() {
            let idoc = c.take_docs();
            if c.eat_kw("attr") {
                attrs.push(parse_attr_decl(c, None, idoc)?);
            } else {
                return c.err(format!("unexpected token in metadata `{name}`"));
            }
        }
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(MetadataDefDecl {
        name,
        is_abstract,
        specializes,
        doc,
        attrs,
    })
}
