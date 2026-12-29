//! Resolve accurate `file:line` source locations for both Rust DSL crates and `.msysml` files
//! when diagnostics originate from lifted IR, audit, lint, freeze, or BFS model-checking stages.

use std::fs;
use std::path::{Path, PathBuf};

use super::CheckDiagnostic;

/// Populate missing `file` and `line` fields on Rust-crate diagnostics by locating the reported
/// element (requirement ID, enum variant, struct field, part/state/calc/package definition)
/// across `crate_dir/src/**/*.rs` in deterministic sorted order.
pub(super) fn attach_rust_locations(crate_dir: &Path, diags: &mut [CheckDiagnostic]) {
    if diags.iter().all(|d| d.file.is_some() && d.line.is_some()) {
        return;
    }
    let files = collect_rs_files(&crate_dir.join("src"));
    if files.is_empty() {
        return;
    }
    let loaded: Vec<(String, Vec<String>)> = files
        .into_iter()
        .filter_map(|p| {
            let text = fs::read_to_string(&p).ok()?;
            Some((
                p.display().to_string(),
                text.lines().map(str::to_string).collect(),
            ))
        })
        .collect();
    for d in diags {
        if d.file.is_some() && d.line.is_some() {
            continue;
        }
        let Some(elem) = extract_element(&d.message) else {
            continue;
        };
        let detail = extract_backticked_detail(&d.message);
        if let Some((file, line)) = locate_in_rust(&loaded, elem, detail.as_deref()) {
            d.file = Some(file);
            d.line = Some(line);
        }
    }
}

/// Find the 1-indexed line of `mode <state>` inside `state <machine>` (or the `state <machine>`
/// header line if the mode line cannot be matched).
pub(super) fn find_msysml_state_line(src: &str, machine: &str, state: &str) -> Option<u32> {
    let mut in_machine = false;
    let mut machine_line: Option<u32> = None;
    let header = format!("state {machine}");
    let mode_tok = format!("mode {state}");
    for (i, raw) in src.lines().enumerate() {
        let line = raw.split("//").next().unwrap_or("").trim();
        let ln = (i + 1) as u32;
        if !in_machine {
            if starts_with_word(line, &header) {
                in_machine = true;
                machine_line = Some(ln);
                if line.contains(&mode_tok) {
                    return Some(ln);
                }
            }
            continue;
        }
        if starts_with_word(line, &mode_tok) {
            return Some(ln);
        }
        if line == "}" {
            in_machine = false;
        }
    }
    machine_line
}

fn collect_rs_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(collect_rs_files(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Extract the element token from `"[RULE] Pkg::Part::field: message"`.
fn extract_element(message: &str) -> Option<&str> {
    let after_code = message.split_once("] ").map_or(message, |(_, r)| r);
    let elem = after_code
        .split_once(": ")
        .map_or(after_code, |(e, _)| e)
        .trim();
    (!elem.is_empty()).then_some(elem)
}

fn extract_backticked_detail(message: &str) -> Option<String> {
    let after_elem = message
        .split_once("] ")
        .map_or(message, |(_, r)| r)
        .split_once(": ")
        .map(|(_, d)| d)?;
    let token = after_elem.split('`').nth(1)?.trim();
    (!token.is_empty()).then(|| token.to_string())
}

fn locate_in_rust(
    files: &[(String, Vec<String>)],
    elem: &str,
    detail: Option<&str>,
) -> Option<(String, u32)> {
    let segs: Vec<&str> = elem
        .split("::")
        .flat_map(|s| s.split('.'))
        .filter(|s| !s.is_empty())
        .collect();
    let last = *segs.last()?;
    // 1. Requirement ID (`id = "REQ-001"`).
    if let Some(hit) = find_req_id(files, last) {
        return Some(hit);
    }
    // 2. Member inside owning struct/enum (using backticked detail like unreachable state name,
    //    or the last segment of `Pkg::Owner::field`).
    if let Some(tok) = detail {
        if let Some(hit) = find_member_in_owner(files, last, tok) {
            return Some(hit);
        }
    }
    if segs.len() >= 2 {
        let owner = segs[segs.len() - 2];
        if let Some(hit) = find_member_in_owner(files, owner, last) {
            return Some(hit);
        }
    }
    // 3. Definition line matching the last segment (then fallback to earlier segments).
    for seg in segs.iter().rev() {
        if let Some(hit) = find_def(files, seg) {
            return Some(hit);
        }
    }
    None
}

fn find_req_id(files: &[(String, Vec<String>)], id: &str) -> Option<(String, u32)> {
    let pat = format!("id = \"{id}\"");
    for (file, lines) in files {
        for (i, line) in lines.iter().enumerate() {
            if line.contains(&pat) {
                return Some((file.clone(), (i + 1) as u32));
            }
        }
    }
    None
}

fn find_member_in_owner(
    files: &[(String, Vec<String>)],
    owner: &str,
    member: &str,
) -> Option<(String, u32)> {
    let owner_variants = [owner.to_string(), camel_to_snake(owner)];
    let member_variants = [
        member.to_string(),
        camel_to_snake(member),
        snake_to_pascal(member),
    ];
    for (file, lines) in files {
        let mut in_owner = false;
        let mut depth = 0i32;
        for (i, raw) in lines.iter().enumerate() {
            let line = raw.trim();
            if line.starts_with("//") {
                continue;
            }
            if !in_owner {
                let starts_owner = owner_variants.iter().any(|ov| {
                    starts_with_word(line, &format!("pub struct {ov}"))
                        || starts_with_word(line, &format!("struct {ov}"))
                        || starts_with_word(line, &format!("pub enum {ov}"))
                        || starts_with_word(line, &format!("enum {ov}"))
                });
                if starts_owner {
                    in_owner = true;
                    depth = brace_delta(line);
                }
                continue;
            }
            let matched = member_variants.iter().any(|mv| {
                starts_with_word(line, &format!("pub {mv}:"))
                    || starts_with_word(line, &format!("{mv}:"))
                    || starts_with_word(line, mv)
            });
            if matched {
                return Some((file.clone(), (i + 1) as u32));
            }
            depth += brace_delta(line);
            if depth <= 0 {
                in_owner = false;
            }
        }
    }
    None
}

fn find_def(files: &[(String, Vec<String>)], name: &str) -> Option<(String, u32)> {
    let snake = camel_to_snake(name);
    let attr_pat = format!("name = \"{name}\"");
    let prefixes = [
        format!("pub struct {name}"),
        format!("struct {name}"),
        format!("pub enum {name}"),
        format!("enum {name}"),
        format!("pub fn {name}"),
        format!("pub fn {snake}"),
        format!("fn {snake}"),
        format!("pub mod {snake}"),
        format!("mod {snake}"),
    ];
    for (file, lines) in files {
        for (i, raw) in lines.iter().enumerate() {
            let line = raw.trim();
            if line.starts_with("//") {
                continue;
            }
            if line.contains(&attr_pat) || prefixes.iter().any(|p| starts_with_word(line, p)) {
                return Some((file.clone(), (i + 1) as u32));
            }
        }
    }
    None
}

fn starts_with_word(line: &str, prefix: &str) -> bool {
    let Some(rest) = line.strip_prefix(prefix) else {
        return false;
    };
    rest.is_empty()
        || !rest
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn brace_delta(line: &str) -> i32 {
    let open = line.chars().filter(|&c| c == '{').count() as i32;
    let close = line.chars().filter(|&c| c == '}').count() as i32;
    open - close
}

fn camel_to_snake(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for (i, c) in s.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn snake_to_pascal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut cap = true;
    for c in s.chars() {
        if c == '_' {
            cap = true;
        } else if cap {
            out.push(c.to_ascii_uppercase());
            cap = false;
        } else {
            out.push(c);
        }
    }
    out
}
