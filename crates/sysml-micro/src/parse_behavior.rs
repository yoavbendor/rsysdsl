//! Parsers for `req`, `calc`, `action`, `state`, and `logic_rule`/`logic_fact`.

use sysml_ir::SafetyGoalMeta;

use crate::ast::{
    ActionDecl, ActionLine, ActionParam, CalcDecl, LogicClauseDecl, ModeDecl, ReqDecl, StateDecl,
    TransDecl,
};
use crate::check_pl_safety::asil_rank;
use crate::lexer::Tok;
use crate::parse_util::{
    parse_attr_decl, parse_calc_let_expr, parse_raw_expr, parse_specializes, parse_tbd_args, Cursor,
};

pub(crate) fn parse_req_decl(
    c: &mut Cursor,
    doc: Option<String>,
) -> Result<ReqDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let id = match c.peek().kind.clone() {
        Tok::Str(s) => {
            c.bump();
            Some(s)
        }
        _ => None,
    };
    let subject = if c.eat_kw("on") {
        Some(c.expect_ident()?)
    } else {
        None
    };
    let specializes = parse_specializes(c)?;
    let mut refines = Vec::new();
    if c.eat_kw("refines") {
        refines.push(c.expect_ident()?);
        while c.eat_sym(',') {
            refines.push(c.expect_ident()?);
        }
    }
    let mut decl = ReqDecl {
        name,
        id,
        subject,
        specializes,
        doc,
        refines,
        ..Default::default()
    };
    parse_req_tags(c, &mut decl)?;
    if c.eat_sym('{') {
        parse_req_body(c, &mut decl)?;
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(decl)
}

fn parse_req_tags(c: &mut Cursor, decl: &mut ReqDecl) -> Result<(), (usize, String)> {
    while c.eat_sym('@') {
        let tag = c.expect_ident()?;
        let is_given = match tag.as_str() {
            "rationale" => decl.rationale.is_some(),
            "strength" => decl.strength.is_some(),
            "safety_goal" => decl.safety_goal.is_some(),
            _ => decl.tbd.is_some(),
        };
        if is_given {
            return c.err(format!("`@{tag}` is given twice, and only one would count"));
        }
        match tag.as_str() {
            "rationale" => {
                c.expect_sym('(')?;
                decl.rationale = Some(c.expect_str()?);
                c.expect_sym(')')?;
            }
            "strength" => {
                c.expect_sym('(')?;
                decl.strength = Some(parse_strength(c)?);
                c.expect_sym(')')?;
            }
            "safety_goal" => decl.safety_goal = Some(parse_safety_goal(c)?),
            "tbd" | "TBD" => decl.tbd = Some(parse_tbd_args(c)?),
            other => return c.err(format!("unknown requirement tag `@{other}`")),
        }
    }
    Ok(())
}

/// How binding a requirement is; without one it is `required`.
const STRENGTHS: [&str; 5] = ["required", "goal", "option", "assumption", "info"];

fn parse_strength(c: &mut Cursor) -> Result<String, (usize, String)> {
    let name = c.expect_ident()?;
    if !STRENGTHS.contains(&name.as_str()) {
        let known = STRENGTHS.join(", ");
        return c.err(format!("unknown strength `{name}`: use one of {known}"));
    }
    Ok(name)
}

fn parse_asil(c: &mut Cursor) -> Result<String, (usize, String)> {
    let level = c.expect_ident()?;
    match asil_rank(&level) {
        Some(_) => Ok(level),
        None => c.err(format!(
            "unknown ASIL `{level}`: use one of Qm, AsilA, AsilB, AsilC, AsilD"
        )),
    }
}

fn parse_safety_goal(c: &mut Cursor) -> Result<SafetyGoalMeta, (usize, String)> {
    c.expect_sym('(')?;
    let mut meta = SafetyGoalMeta::default();
    while !c.at_sym(')') && !c.at_eof() {
        let key = c.expect_ident()?;
        c.expect_sym(':')?;
        match key.as_str() {
            "asil" => meta.asil = parse_asil(c)?,
            "safe_state" => meta.safe_state = c.expect_str()?,
            "ftti_ms" => match c.peek().kind.clone() {
                Tok::Num(n) => {
                    c.bump();
                    meta.ftti_ms = Some(
                        n.parse::<u32>()
                            .map_err(|_| (c.line(), "invalid ftti_ms".into()))?,
                    );
                }
                _ => return c.err("expected integer for ftti_ms"),
            },
            other => return c.err(format!("unknown @safety_goal key `{other}`")),
        }
        if !c.eat_sym(',') {
            break;
        }
    }
    c.expect_sym(')')?;
    Ok(meta)
}

fn parse_req_body(c: &mut Cursor, decl: &mut ReqDecl) -> Result<(), (usize, String)> {
    while !c.at_sym('}') && !c.at_eof() {
        let doc = c.take_docs();
        if c.eat_kw("attr") {
            decl.attrs.push(parse_attr_decl(c, None, doc)?);
        } else if c.eat_kw("require") {
            decl.requires.push(parse_calc_let_expr(c, &[';', '}'])?);
            c.eat_semi();
        } else if c.eat_kw("assume") {
            decl.assumes.push(parse_calc_let_expr(c, &[';', '}'])?);
            c.eat_semi();
        } else if c.eat_kw("stakeholder") {
            decl.stakeholders.push(parse_named_type(c)?);
        } else if c.eat_kw("actor") {
            decl.actors.push(parse_named_type(c)?);
        } else if c.eat_kw("concern") {
            decl.concerns.push(c.expect_ident()?);
            c.eat_semi();
        } else if c.eat_kw("exposes") {
            decl.exposes.extend(parse_exposed(c)?);
        } else if c.eat_kw("logic") {
            decl.logic_lines.push(c.expect_str()?);
            c.eat_semi();
        } else {
            return c.err(format!(
                "unexpected token in req `{}`: {:?}",
                decl.name,
                c.peek().kind
            ));
        }
    }
    Ok(())
}

/// `Battery.mass, Drive.speed;`
fn parse_exposed(c: &mut Cursor) -> Result<Vec<Vec<String>>, (usize, String)> {
    let mut out = Vec::new();
    loop {
        let path = crate::parse_part::parse_dotted(c)?;
        out.push(path.split('.').map(str::to_string).collect());
        if !c.eat_sym(',') {
            c.eat_semi();
            return Ok(out);
        }
    }
}

/// `pilot : Pilot;`
fn parse_named_type(c: &mut Cursor) -> Result<(String, String), (usize, String)> {
    let name = c.expect_ident()?;
    c.expect_sym(':')?;
    let ty = c.expect_ident()?;
    c.eat_semi();
    Ok((name, ty))
}

pub(crate) fn parse_calc_decl(
    c: &mut Cursor,
    doc: Option<String>,
) -> Result<CalcDecl, (usize, String)> {
    let name = c.expect_ident()?;
    c.expect_sym('(')?;
    let mut params = Vec::new();
    while !c.at_sym(')') && !c.at_eof() {
        let pname = c.expect_ident()?;
        c.expect_sym(':')?;
        let unit = parse_unit_text(c)?;
        params.push((pname, unit));
        if !c.eat_sym(',') {
            break;
        }
    }
    c.expect_sym(')')?;
    let return_unit = if matches!(c.peek().kind, Tok::Arrow) {
        c.bump();
        parse_unit_text(c)?
    } else {
        "1".into()
    };
    let rate_of = if c.eat_sym('(') {
        let key = c.expect_ident()?;
        if key != "rate_of" {
            return c.err(format!("unknown calc option `{key}`, expected `rate_of`"));
        }
        c.expect_sym(':')?;
        let target = c.expect_ident()?;
        c.expect_sym(')')?;
        Some(target)
    } else {
        None
    };
    c.expect_sym('{')?;
    let mut locals = Vec::new();
    while c.eat_kw("let") {
        let lname = c.expect_ident()?;
        c.expect_sym('=')?;
        let lexpr = parse_calc_let_expr(c, &[';', '}'])?;
        c.eat_semi();
        locals.push((lname, lexpr));
    }
    let body = crate::parse_util::parse_calc_expr(c, &[';', '}'])?;
    c.eat_semi();
    c.expect_sym('}')?;
    Ok(CalcDecl {
        name,
        params,
        locals,
        return_unit,
        rate_of,
        doc,
        body,
    })
}

/// `m/s`, `J/(kg*K)`. After a whole unit a `(` begins something else, such as `(rate_of: temp)`.
fn parse_unit_text(c: &mut Cursor) -> Result<String, (usize, String)> {
    let mut out = String::new();
    let mut depth = 0usize;
    loop {
        let is_whole = !out.is_empty() && !out.ends_with(['*', '/', '^', '(']);
        if (depth == 0 && c.at_sym(')')) || (is_whole && c.at_sym('(')) {
            break;
        }
        match c.peek().kind.clone() {
            Tok::Ident(s) | Tok::Num(s) => {
                c.bump();
                out.push_str(&s);
            }
            Tok::Sym(ch @ ('*' | '/' | '^' | '(' | ')')) => {
                if ch == '(' {
                    depth += 1;
                } else if ch == ')' {
                    depth -= 1;
                }
                c.bump();
                out.push(ch);
            }
            // `°`, and the first letter of `µm`.
            Tok::Sym(ch) if !ch.is_ascii() => {
                c.bump();
                out.push(ch);
            }
            _ => break,
        }
    }
    if out.is_empty() {
        return c.err("expected unit symbol");
    }
    Ok(out)
}

pub(crate) fn parse_action_decl(
    c: &mut Cursor,
    doc: Option<String>,
) -> Result<ActionDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let mut subject_param = None;
    if c.eat_sym('(') {
        if !c.at_sym(')') {
            let pname = c.expect_ident()?;
            c.expect_sym(':')?;
            let is_borrowed = c.eat_sym('&');
            let is_mut = c.eat_kw("mut");
            subject_param = Some(ActionParam {
                name: pname,
                read_only: is_borrowed && !is_mut,
                type_name: c.expect_ident()?,
            });
        }
        c.expect_sym(')')?;
    }
    let mut lines = Vec::new();
    if c.eat_sym('{') {
        while !c.at_sym('}') && !c.at_eof() {
            let line = parse_action_line(c)?;
            c.eat_semi();
            if let ActionLine::Step { name, .. } = &line {
                let same =
                    |l: &ActionLine| matches!(l, ActionLine::Step { name: n, .. } if n == name);
                if lines.iter().any(same) {
                    return c.err(format!("two steps `{name}`; give each its own name"));
                }
            }
            lines.push(line);
        }
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(ActionDecl {
        name,
        subject_param,
        doc,
        lines,
    })
}

fn parse_action_line(c: &mut Cursor) -> Result<ActionLine, (usize, String)> {
    let doc = c.take_docs();
    if c.eat_kw_before_name("step") {
        let name = c.expect_ident()?;
        return Ok(ActionLine::Step { name, doc });
    }
    let target = crate::parse_part::parse_dotted(c)?;
    c.expect_sym('=')?;
    let value = parse_calc_let_expr(c, &[';', '}'])?;
    Ok(ActionLine::Assign { target, value })
}

fn parse_initial(c: &mut Cursor, decl: &mut StateDecl) -> Result<(), (usize, String)> {
    if decl.initial.is_some() {
        return c.err("a state has one `initial` mode, and this is the second");
    }
    decl.initial = Some(c.expect_ident()?);
    c.eat_semi();
    Ok(())
}

pub(crate) fn parse_state_decl(
    c: &mut Cursor,
    doc: Option<String>,
) -> Result<StateDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let subject = if c.eat_kw("on") {
        Some(c.expect_ident()?)
    } else {
        None
    };
    let tbd = crate::parse_util::parse_opt_tbd_tag(c)?;
    let mut decl = StateDecl {
        name,
        subject,
        initial: None,
        doc,
        modes: Vec::new(),
        transitions: Vec::new(),
        tbd,
    };
    if c.eat_sym('{') {
        while !c.at_sym('}') && !c.at_eof() {
            let _ = c.take_docs();
            if c.eat_kw("initial") {
                parse_initial(c, &mut decl)?;
            } else if c.eat_kw("mode") {
                decl.modes.push(parse_mode(c)?);
            } else if c.eat_kw("on") {
                let trig = Some(c.expect_ident()?);
                decl.transitions
                    .push(parse_trans(c, trig, None, None, None)?);
            } else if c.eat_kw("when") {
                let wexpr = parse_calc_let_expr(c, &[';'])?;
                decl.transitions
                    .push(parse_trans(c, None, None, None, Some(wexpr))?);
            } else if c.eat_kw("after") {
                let expr = parse_raw_expr(c, &[';'])?;
                let unit = match c.peek().kind.clone() {
                    Tok::Bracket(u) => {
                        c.bump();
                        Some(u)
                    }
                    _ => None,
                };
                decl.transitions
                    .push(parse_trans(c, None, Some(expr), unit, None)?);
            } else {
                return c.err(format!(
                    "unexpected token in state `{}`: {:?}",
                    decl.name,
                    c.peek().kind
                ));
            }
        }
        c.expect_sym('}')?;
    }
    c.eat_semi();
    Ok(decl)
}

fn parse_mode(c: &mut Cursor) -> Result<ModeDecl, (usize, String)> {
    let name = c.expect_ident()?;
    let (mut entry, mut do_action, mut exit) = (None, None, None);
    while !c.at_eof() {
        if c.eat_kw("entry") {
            c.expect_sym(':')?;
            entry = Some(c.expect_ident()?);
        } else if c.eat_kw("do") {
            c.expect_sym(':')?;
            do_action = Some(c.expect_ident()?);
        } else if c.eat_kw("exit") {
            c.expect_sym(':')?;
            exit = Some(c.expect_ident()?);
        } else {
            break;
        }
    }
    c.eat_semi();
    Ok(ModeDecl {
        name,
        entry,
        do_action,
        exit,
    })
}

fn parse_trans(
    c: &mut Cursor,
    trigger: Option<String>,
    after_expr: Option<String>,
    after_unit: Option<String>,
    when_expr: Option<String>,
) -> Result<TransDecl, (usize, String)> {
    if !c.eat_kw("from") {
        return c.err("expected `from` in transition");
    }
    let from = c.expect_ident()?;
    if !matches!(c.peek().kind, Tok::Arrow) {
        return c.err("expected `->` in transition");
    }
    c.bump();
    let to = c.expect_ident()?;
    let guard = parse_guard(c)?;
    let effect = if c.eat_kw("effect") {
        c.expect_sym(':')?;
        Some(c.expect_ident()?)
    } else {
        None
    };
    c.eat_semi();
    Ok(TransDecl {
        trigger,
        after_expr,
        after_unit,
        when_expr,
        from,
        to,
        guard,
        effect,
    })
}

/// `when <condition>` after a transition. Before a `from` it begins the next transition instead.
fn parse_guard(c: &mut Cursor) -> Result<Option<String>, (usize, String)> {
    let start = c.pos;
    if !c.eat_kw("when") {
        return Ok(None);
    }
    let condition = parse_calc_let_expr(c, &[';', '}'])?;
    if c.at_kw("from") {
        c.pos = start;
        return Ok(None);
    }
    Ok(Some(condition))
}

pub(crate) fn parse_logic_clause(
    c: &mut Cursor,
    is_rule: bool,
) -> Result<LogicClauseDecl, (usize, String)> {
    let id = c.expect_ident()?;
    let text = c.expect_str()?;
    c.eat_semi();
    Ok(LogicClauseDecl { is_rule, id, text })
}
