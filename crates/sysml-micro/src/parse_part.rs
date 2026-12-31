//! Parsers for `part`, `module`, `core`, `feature`, `product`, `port`, `item`, `interface`, `variation`.

use sysml_ir::product_line::PlRole;
use sysml_ir::{BudgetRole, Direction, FmeaEntry};

use crate::ast::{
    AsilDecompDecl, BindDecl, ConnectDecl, DirectedItemDecl, EndDecl, InterfaceDecl, ItemDecl,
    PartDecl, PartUsageDecl, PortDecl, PortUsageDecl, SatisfyDecl, VariationDecl,
};
use crate::lexer::Tok;
use crate::parse_util::{
    parse_attr_decl, parse_ident_list, parse_opt_attr, parse_opt_tbd_tag, parse_raw_expr,
    parse_specializes, Cursor,
};

pub(crate) fn parse_port_decl(
    c: &mut Cursor,
    is_symmetric: bool,
    is_abstract: bool,
    doc: Option<String>,
) -> Result<PortDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let specializes = parse_specializes(c)?;
    let tbd = parse_opt_tbd_tag(c)?;
    let mut items = Vec::new();
    let mut attrs = Vec::new();
    if c.eat_sym('{') {
        while !c.at_sym('}') && !c.at_eof() {
            let idoc = c.take_docs();
            if let Some(attr) = parse_opt_attr(c, &idoc)? {
                attrs.push(attr);
            } else if c.eat_kw("in") {
                items.push(parse_directed_item(c, Direction::In)?);
            } else if c.eat_kw("out") {
                items.push(parse_directed_item(c, Direction::Out)?);
            } else if c.eat_kw("inout") {
                items.push(parse_directed_item(c, Direction::InOut)?);
            } else {
                return c.err(format!(
                    "unexpected token in port `{name}`: {:?}",
                    c.peek().kind
                ));
            }
        }
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(PortDecl {
        name,
        is_symmetric,
        is_abstract,
        specializes,
        doc,
        items,
        attrs,
        tbd,
    })
}

fn parse_directed_item(
    c: &mut Cursor,
    direction: Direction,
) -> Result<DirectedItemDecl, (usize, String)> {
    let _ = c.eat_kw("item");
    let redefines = matches!(c.peek().kind, Tok::Redefines);
    if redefines {
        c.bump();
    }
    let name = c.expect_ident()?;
    c.expect_sym(':')?;
    let type_name = c.expect_ident()?;
    c.eat_semi();
    Ok(DirectedItemDecl {
        direction,
        name,
        type_name,
        redefines,
    })
}

pub(crate) fn parse_item_decl(
    c: &mut Cursor,
    is_abstract: bool,
    doc: Option<String>,
) -> Result<ItemDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let specializes = parse_specializes(c)?;
    let tbd = parse_opt_tbd_tag(c)?;
    let mut attrs = Vec::new();
    if c.eat_sym('{') {
        while !c.at_sym('}') && !c.at_eof() {
            let idoc = c.take_docs();
            if c.eat_kw("attr") {
                attrs.push(parse_attr_decl(c, None, idoc)?);
            } else {
                return c.err(format!(
                    "unexpected token in item `{name}`: {:?}",
                    c.peek().kind
                ));
            }
        }
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(ItemDecl {
        name,
        is_abstract,
        specializes,
        doc,
        attrs,
        tbd,
    })
}

pub(crate) fn parse_interface_decl(
    c: &mut Cursor,
    is_abstract: bool,
    doc: Option<String>,
) -> Result<InterfaceDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let specializes = parse_specializes(c)?;
    let tbd = parse_opt_tbd_tag(c)?;
    let mut ends = Vec::new();
    let mut attrs = Vec::new();
    if c.eat_sym('{') {
        while !c.at_sym('}') && !c.at_eof() {
            let idoc = c.take_docs();
            if c.eat_kw("end") {
                let ename = c.expect_ident()?;
                c.expect_sym(':')?;
                let conjugated = c.eat_sym('~');
                let type_name = c.expect_ident()?;
                c.eat_semi();
                ends.push(EndDecl {
                    name: ename,
                    type_name,
                    conjugated,
                });
            } else if c.eat_kw("attr") {
                attrs.push(parse_attr_decl(c, None, idoc)?);
            } else {
                return c.err(format!(
                    "unexpected token in interface `{name}`: {:?}",
                    c.peek().kind
                ));
            }
        }
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(InterfaceDecl {
        name,
        is_abstract,
        specializes,
        doc,
        ends,
        attrs,
        tbd,
    })
}

pub(crate) fn parse_variation_decl(
    c: &mut Cursor,
    doc: Option<String>,
) -> Result<VariationDecl, (usize, String)> {
    let name = c.expect_ident()?;
    c.expect_sym(':')?;
    let base = c.expect_ident()?;
    let mut variants = Vec::new();
    c.expect_sym('{')?;
    while !c.at_sym('}') && !c.at_eof() {
        let _ = c.take_docs();
        let vname = c.expect_ident()?;
        let vtype = if c.eat_sym(':') {
            c.expect_ident()?
        } else {
            vname.clone()
        };
        variants.push((vname, vtype));
        let _ = c.eat_sym(',');
        c.eat_semi();
    }
    c.expect_sym('}')?;
    Ok(VariationDecl {
        name,
        base,
        variants,
        doc,
    })
}

pub(crate) fn parse_part_decl(
    c: &mut Cursor,
    is_abstract: bool,
    is_individual: bool,
    pl_role: Option<PlRole>,
    doc: Option<String>,
) -> Result<PartDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let mut decl = PartDecl {
        name,
        is_abstract,
        is_individual,
        pl_role,
        core: None,
        variant_of: None,
        features: Vec::new(),
        requires: Vec::new(),
        excludes: Vec::new(),
        adapts: Vec::new(),
        specializes: Vec::new(),
        doc,
        attrs: Vec::new(),
        parts: Vec::new(),
        ports: Vec::new(),
        connects: Vec::new(),
        flows: Vec::new(),
        bindings: Vec::new(),
        portions: Vec::new(),
        allocates: Vec::new(),
        performs: Vec::new(),
        exhibits: Vec::new(),
        satisfies: Vec::new(),
        not_satisfied: Vec::new(),
        independent: Vec::new(),
        fmea: Vec::new(),
        asil_decomps: Vec::new(),
        tbd: None,
    };
    parse_part_options(c, &mut decl)?;
    decl.specializes = parse_specializes(c)?;
    parse_part_tags(c, &mut decl)?;
    if c.eat_sym('{') {
        parse_part_body(c, &mut decl)?;
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(decl)
}

fn parse_part_options(c: &mut Cursor, decl: &mut PartDecl) -> Result<(), (usize, String)> {
    if !c.eat_sym('(') {
        return Ok(());
    }
    while !c.at_sym(')') && !c.at_eof() {
        let key = c.expect_ident()?;
        c.expect_sym(':')?;
        match key.as_str() {
            "core" => decl.core = Some(c.expect_ident()?),
            "variant_of" => {
                decl.variant_of = Some(c.expect_ident()?);
                decl.pl_role = match decl.pl_role {
                    Some(PlRole::Module) => Some(PlRole::ModuleVariant),
                    Some(PlRole::Feature) => Some(PlRole::FeatureVariant),
                    other => other,
                };
            }
            "features" => decl.features = parse_ident_list(c)?,
            "requires" => decl.requires = parse_ident_list(c)?,
            "excludes" => decl.excludes = parse_ident_list(c)?,
            "adapt" => decl.adapts = parse_adapt_map(c)?,
            other => return c.err(format!("unknown option `{other}` on `{}`", decl.name)),
        }
        if !c.eat_sym(',') {
            break;
        }
    }
    c.expect_sym(')')
}

fn parse_adapt_map(c: &mut Cursor) -> Result<Vec<(String, String)>, (usize, String)> {
    c.expect_sym('{')?;
    let mut out = Vec::new();
    while !c.at_sym('}') && !c.at_eof() {
        let k = c.expect_ident()?;
        c.expect_sym('=')?;
        let v = c.expect_ident()?;
        out.push((k, v));
        if !c.eat_sym(',') {
            break;
        }
    }
    c.expect_sym('}')?;
    Ok(out)
}

fn parse_part_tags(c: &mut Cursor, decl: &mut PartDecl) -> Result<(), (usize, String)> {
    while c.eat_sym('@') {
        let tag = c.expect_ident()?;
        match tag.as_str() {
            "tbd" | "TBD" => decl.tbd = Some(crate::parse_util::parse_tbd_args(c)?),
            "independent" => {
                c.expect_sym('(')?;
                let a = c.expect_ident()?;
                c.expect_sym(',')?;
                let b = c.expect_ident()?;
                c.expect_sym(')')?;
                decl.independent.push((a, b));
            }
            "fmea" => decl.fmea.push(parse_fmea_tag(c)?),
            "asil_decompose" => decl.asil_decomps.push(parse_asil_decomp_tag(c)?),
            other => return c.err(format!("unknown part tag `@{other}`")),
        }
    }
    Ok(())
}

fn parse_fmea_tag(c: &mut Cursor) -> Result<FmeaEntry, (usize, String)> {
    c.expect_sym('(')?;
    let mut entry = FmeaEntry::default();
    while !c.at_sym(')') && !c.at_eof() {
        let key = c.expect_ident()?;
        c.expect_sym(':')?;
        match key.as_str() {
            "mode" => entry.failure_mode = c.expect_str()?,
            "effect" => entry.effect = c.expect_str()?,
            "s" => entry.severity = parse_u8(c)?,
            "o" => entry.occurrence = parse_u8(c)?,
            "d" => entry.detection = parse_u8(c)?,
            "asil" => entry.asil = Some(c.expect_str()?),
            other => return c.err(format!("unknown @fmea key `{other}`")),
        }
        if !c.eat_sym(',') {
            break;
        }
    }
    c.expect_sym(')')?;
    Ok(entry)
}

fn parse_u8(c: &mut Cursor) -> Result<u8, (usize, String)> {
    match c.peek().kind.clone() {
        Tok::Num(n) => {
            c.bump();
            n.parse::<u8>()
                .map_err(|_| (c.line(), "expected 0..255".into()))
        }
        _ => c.err("expected integer"),
    }
}

fn parse_asil_decomp_tag(c: &mut Cursor) -> Result<AsilDecompDecl, (usize, String)> {
    c.expect_sym('(')?;
    let (mut goal, mut lp, mut la, mut rp, mut ra) = Default::default();
    while !c.at_sym(')') && !c.at_eof() {
        let key = c.expect_ident()?;
        c.expect_sym(':')?;
        match key.as_str() {
            "goal" => goal = c.expect_ident()?,
            "left" => {
                lp = c.expect_ident()?;
                c.expect_sym('(')?;
                la = c.expect_ident()?;
                c.expect_sym(')')?;
            }
            "right" => {
                rp = c.expect_ident()?;
                c.expect_sym('(')?;
                ra = c.expect_ident()?;
                c.expect_sym(')')?;
            }
            other => return c.err(format!("unknown @asil_decompose key `{other}`")),
        }
        if !c.eat_sym(',') {
            break;
        }
    }
    c.expect_sym(')')?;
    Ok(AsilDecompDecl {
        goal,
        left_part: lp,
        left_asil: la,
        right_part: rp,
        right_asil: ra,
    })
}

fn parse_part_body(c: &mut Cursor, decl: &mut PartDecl) -> Result<(), (usize, String)> {
    while !c.at_sym('}') && !c.at_eof() {
        let doc = c.take_docs();
        if let Some(attr) = parse_opt_attr(c, &doc)? {
            decl.attrs.push(attr);
        } else if c.eat_kw("part") {
            decl.parts.push(parse_part_usage(c, doc)?);
        } else if c.eat_kw("port") {
            decl.ports.push(parse_port_usage(c, doc)?);
        } else if c.eat_kw("connect") {
            decl.connects.push(parse_connect(c)?);
        } else if c.eat_kw("flow") {
            decl.flows
                .push(crate::parse_ir_ext::parse_flow_usage_decl(c)?);
        } else if c.eat_kw("bind") {
            let lhs = parse_dotted(c)?;
            c.expect_sym('=')?;
            let rhs = parse_dotted(c)?;
            c.eat_semi();
            decl.bindings.push((lhs, rhs));
        } else if c.eat_kw("timeslice") {
            decl.portions
                .push(crate::parse_ir_ext::parse_portion_decl(c, false, doc)?);
        } else if c.eat_kw("snapshot") {
            decl.portions
                .push(crate::parse_ir_ext::parse_portion_decl(c, true, doc)?);
        } else if c.eat_kw("alloc") || c.eat_kw("allocate") {
            let from = parse_dotted(c)?;
            if !matches!(c.peek().kind, Tok::Arrow) {
                return c.err("expected `->` in alloc");
            }
            c.bump();
            let to = parse_dotted(c)?;
            c.eat_semi();
            decl.allocates.push((from, to));
        } else if c.eat_kw("perform") {
            decl.performs.push(c.expect_ident()?);
            c.eat_semi();
        } else if c.eat_kw("exhibit") {
            decl.exhibits.push(c.expect_ident()?);
            c.eat_semi();
        } else if c.eat_kw("satisfy") {
            decl.satisfies.push(parse_satisfy(c)?);
        } else if c.eat_kw("not") {
            if !c.eat_kw("satisfy") {
                return c.err("expected `satisfy` after `not`");
            }
            decl.not_satisfied.push(parse_satisfy(c)?);
        } else {
            return c.err(format!(
                "unexpected token in part `{}`: {:?}",
                decl.name,
                c.peek().kind
            ));
        }
    }
    Ok(())
}

pub(crate) fn parse_part_usage(
    c: &mut Cursor,
    doc: Option<String>,
) -> Result<PartUsageDecl, (usize, String)> {
    let redefines = matches!(c.peek().kind, Tok::Redefines);
    if redefines {
        c.bump();
    }
    let name = c.expect_ident()?;
    c.expect_sym(':')?;
    let type_name = c.expect_ident()?;
    let multiplicity = crate::parse_util::parse_opt_mult(c);
    c.eat_semi();
    Ok(PartUsageDecl {
        name,
        type_name,
        redefines,
        multiplicity,
        doc,
    })
}

fn parse_port_usage(c: &mut Cursor, doc: Option<String>) -> Result<PortUsageDecl, (usize, String)> {
    let redefines = matches!(c.peek().kind, Tok::Redefines);
    if redefines {
        c.bump();
    }
    let name = c.expect_ident()?;
    let (conjugated, type_name) = if c.eat_sym(':') {
        let conj = c.eat_sym('~');
        (conj, Some(c.expect_ident()?))
    } else {
        (false, None)
    };
    let multiplicity = crate::parse_util::parse_opt_mult(c);
    c.eat_semi();
    Ok(PortUsageDecl {
        name,
        type_name,
        conjugated,
        redefines,
        multiplicity,
        doc,
    })
}

pub(crate) fn parse_dotted(c: &mut Cursor) -> Result<String, (usize, String)> {
    let mut s = c.expect_ident()?;
    while c.eat_sym('.') {
        s.push('.');
        s.push_str(&c.expect_ident()?);
    }
    Ok(s)
}

fn parse_connect(c: &mut Cursor) -> Result<ConnectDecl, (usize, String)> {
    let first = parse_dotted(c)?;
    let (name, from) = if c.eat_sym(':') {
        (Some(first), parse_dotted(c)?)
    } else {
        (None, first)
    };
    if !matches!(c.peek().kind, Tok::Arrow) {
        return c.err("expected `->` in connect");
    }
    c.bump();
    let to = parse_dotted(c)?;
    let via = if c.eat_kw("via") {
        Some(c.expect_ident()?)
    } else {
        None
    };
    let tbd = parse_opt_tbd_tag(c)?;
    c.eat_semi();
    Ok(ConnectDecl {
        name,
        via,
        from,
        to,
        tbd,
    })
}

fn parse_satisfy(c: &mut Cursor) -> Result<SatisfyDecl, (usize, String)> {
    let req = c.expect_ident()?;
    let mut id = None;
    let mut by = None;
    let mut bindings = Vec::new();
    while !c.at_eof() {
        if c.eat_kw("id") {
            c.expect_sym(':')?;
            id = Some(c.expect_str()?);
        } else if c.eat_kw("by") {
            by = Some(parse_dotted(c)?);
        } else if c.eat_sym('(') {
            bindings = parse_bindings(c)?;
        } else {
            break;
        }
    }
    c.eat_semi();
    Ok(SatisfyDecl {
        req,
        id,
        by,
        bindings,
    })
}

fn parse_bindings(c: &mut Cursor) -> Result<Vec<BindDecl>, (usize, String)> {
    let mut out = Vec::new();
    while !c.at_sym(')') && !c.at_eof() {
        c.eat_kw("bind");
        let attr = c.expect_ident()?;
        c.expect_sym('=')?;
        if c.eat_kw("budget") {
            c.expect_sym('(')?;
            let role_s = c.expect_ident()?;
            let role = BudgetRole::parse(&role_s)
                .ok_or_else(|| (c.line(), format!("unknown budget role `{role_s}`")))?;
            c.expect_sym(')')?;
            out.push(BindDecl {
                attr,
                expr: None,
                total: Some(role),
            });
        } else {
            let expr = parse_raw_expr(c, &[',', ')'])?;
            out.push(BindDecl {
                attr,
                expr: Some(expr),
                total: None,
            });
        }
        if !c.eat_sym(',') {
            break;
        }
    }
    c.expect_sym(')')?;
    Ok(out)
}
