//! `rsysdsl view --product-line` / `view --product P`: the product line as one offline HTML page.
//!
//! The whiteboard drawing as a page: modules at the bottom, the core and the product features in the
//! middle, products on top. Lines go from each product to the core and the features it selects, and
//! from each core, feature or product to the modules it brings (dashed where a module variant
//! replaces the module). Picking a product highlights its path and dims the rest. Built from
//! [`ProductMatrix`] alone, so it shows exactly what `product-matrix` reports.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use sysml_analyze::product_line::ProductMatrix;
use sysml_ir::escape_html;

const BOX_H: f64 = 34.0;
const GAP: f64 = 18.0;
const MARGIN: f64 = 24.0;
const Y_PRODUCTS: f64 = 40.0;
const Y_MIDDLE: f64 = 190.0;
const Y_MODULES: f64 = 380.0;

/// A box on the page: its label, a kind (CSS class), the products whose path it is on, and notes
/// shown under it (requires / excludes / variant of).
#[derive(Debug, Clone)]
struct Node {
    label: String,
    kind: &'static str,
    products: Vec<String>,
    notes: Vec<String>,
    x: f64,
    y: f64,
    w: f64,
}

#[derive(Debug, Clone)]
struct Edge {
    from: String,
    to: String,
    products: Vec<String>,
    dashed: bool,
}

/// Box width for a label (monospace-ish estimate, so layout needs no font metrics).
fn width_of(label: &str, notes: &[String]) -> f64 {
    let longest = notes.iter().map(|n| n.chars().count()).max().unwrap_or(0);
    let chars = label.chars().count().max(longest * 10 / 12);
    (chars as f64 * 7.6 + 24.0).max(90.0)
}

/// `layer -> Variant` (a matrix cell) -> `Some("Variant")`.
fn variant_in(cell: &str) -> Option<&str> {
    cell.split_once("->").map(|(_, v)| v.trim())
}

fn add_products(list: &mut Vec<String>, p: &str) {
    if !list.iter().any(|x| x == p) {
        list.push(p.to_string());
    }
}

/// Products, core and features (each variant right after its base), in matrix order.
fn upper_nodes(m: &ProductMatrix) -> (Vec<Node>, Vec<Node>) {
    let products = m
        .products
        .iter()
        .map(|p| Node {
            label: p.clone(),
            kind: "product",
            products: vec![p.clone()],
            notes: vec![],
            x: 0.0,
            y: Y_PRODUCTS,
            w: 0.0,
        })
        .collect();
    let mut middle = Vec::new();
    if let Some(core) = &m.core {
        middle.push(Node {
            label: core.clone(),
            kind: "core",
            products: m.products.clone(),
            notes: vec!["product core".into()],
            x: 0.0,
            y: Y_MIDDLE,
            w: 0.0,
        });
    }
    let mut ordered: Vec<_> = m
        .features
        .iter()
        .filter(|f| f.variant_of.is_none())
        .collect();
    for base in ordered.clone() {
        let at = ordered
            .iter()
            .position(|f| f.feature == base.feature)
            .unwrap_or(0)
            + 1;
        let vars: Vec<_> = m
            .features
            .iter()
            .filter(|f| f.variant_of.as_deref() == Some(base.feature.as_str()))
            .collect();
        ordered.splice(at..at, vars);
    }
    let orphans: Vec<_> = m
        .features
        .iter()
        .filter(|f| !ordered.iter().any(|o| o.feature == f.feature))
        .collect();
    ordered.extend(orphans);
    for f in ordered {
        let mut notes = Vec::new();
        if let Some(v) = &f.variant_of {
            notes.push(format!("variant of {v}"));
        }
        notes.extend(f.requires.iter().map(|r| format!("requires {r}")));
        notes.extend(f.excludes.iter().map(|r| format!("excludes {r}")));
        let mut products = f.products.clone();
        // A product that picks a variant of this feature also carries this feature's modules.
        for v in m
            .features
            .iter()
            .filter(|v| v.variant_of.as_deref() == Some(f.feature.as_str()))
        {
            for p in &v.products {
                add_products(&mut products, p);
            }
        }
        let kind = if f.variant_of.is_some() {
            "feature variant"
        } else {
            "feature"
        };
        middle.push(Node {
            label: f.feature.clone(),
            kind,
            products,
            notes,
            x: 0.0,
            y: Y_MIDDLE,
            w: 0.0,
        });
    }
    (products, middle)
}

/// Modules (each variant right after its base) and the lines from their layer to them.
fn module_nodes_and_edges(m: &ProductMatrix) -> (Vec<Node>, Vec<Edge>) {
    let mut modules: Vec<Node> = Vec::new();
    let mut edges: BTreeMap<(String, String, bool), Vec<String>> = BTreeMap::new();
    let find_or_add =
        |modules: &mut Vec<Node>, name: &str, after: Option<&str>, kind: &'static str| -> usize {
            if let Some(i) = modules.iter().position(|n| n.label == name) {
                return i;
            }
            let at = after
                .and_then(|a| modules.iter().position(|n| n.label == a))
                .map(|i| i + 1)
                .unwrap_or(modules.len());
            let notes = after
                .map(|a| vec![format!("variant of {a}")])
                .unwrap_or_default();
            modules.insert(
                at,
                Node {
                    label: name.to_string(),
                    kind,
                    products: vec![],
                    notes,
                    x: 0.0,
                    y: Y_MODULES,
                    w: 0.0,
                },
            );
            at
        };
    for row in &m.rows {
        let source = match row.layer.as_str() {
            "core" => m.core.clone().unwrap_or_else(|| "core".into()),
            "product-specific" => String::new(),
            other => other.to_string(),
        };
        find_or_add(&mut modules, &row.module, None, "module");
        for (p, cell) in m.products.iter().zip(&row.cells) {
            if cell == "-" {
                continue;
            }
            let (target, dashed) = match variant_in(cell) {
                Some(v) => (v.to_string(), true),
                None => (row.module.clone(), false),
            };
            if dashed {
                find_or_add(&mut modules, &target, Some(&row.module), "module variant");
            }
            if let Some(i) = modules.iter().position(|n| n.label == target) {
                add_products(&mut modules[i].products, p);
            }
            // A product-specific part hangs from the product itself; a variant swapped in by a
            // feature variant hangs from that variant (the cell names it).
            let from = if source.is_empty() {
                p.clone()
            } else {
                let named = cell.split("->").next().unwrap_or("").trim();
                if named.is_empty() || named == "core" || named == "specific" {
                    source.clone()
                } else {
                    named.to_string()
                }
            };
            add_products(edges.entry((from, target, dashed)).or_default(), p);
        }
    }
    let edges = edges
        .into_iter()
        .map(|((from, to, dashed), products)| Edge {
            from,
            to,
            products,
            dashed,
        })
        .collect();
    (modules, edges)
}

/// Lines from each product to the core and to every feature it selects.
fn product_edges(m: &ProductMatrix) -> Vec<Edge> {
    let mut out = Vec::new();
    for pr in &m.product_rows {
        if let Some(core) = &m.core {
            out.push(Edge {
                from: pr.product.clone(),
                to: core.clone(),
                products: vec![pr.product.clone()],
                dashed: false,
            });
        }
        for f in &pr.features {
            out.push(Edge {
                from: pr.product.clone(),
                to: f.clone(),
                products: vec![pr.product.clone()],
                dashed: false,
            });
        }
    }
    out
}

/// Place a band's boxes left to right; returns the band's width.
fn place(band: &mut [Node]) -> f64 {
    let mut x = MARGIN;
    for n in band.iter_mut() {
        n.w = width_of(&n.label, &n.notes);
        n.x = x;
        x += n.w + GAP;
    }
    x - GAP + MARGIN
}

/// Center narrower bands under the widest one.
fn center(band: &mut [Node], band_w: f64, page_w: f64) {
    let shift = (page_w - band_w) / 2.0;
    for n in band.iter_mut() {
        n.x += shift;
    }
}

fn tag(products: &[String]) -> String {
    format!(
        "|{}|",
        products
            .iter()
            .map(|p| escape_html(p))
            .collect::<Vec<_>>()
            .join("|")
    )
}

fn draw_node(out: &mut String, n: &Node) {
    let cls = n.kind.replace(' ', "-");
    let _ = write!(
        out,
        "<g class=\"node {cls}\" data-p=\"{}\" data-name=\"{}\"><rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{BOX_H}\" rx=\"6\"/>\
         <text x=\"{:.1}\" y=\"{:.1}\" class=\"label\">{}</text>",
        tag(&n.products),
        escape_html(&n.label),
        n.x,
        n.y,
        n.w,
        n.x + n.w / 2.0,
        n.y + BOX_H / 2.0 + 4.0,
        escape_html(&n.label)
    );
    for (i, note) in n.notes.iter().enumerate() {
        let _ = write!(
            out,
            "<text x=\"{:.1}\" y=\"{:.1}\" class=\"note\">{}</text>",
            n.x + n.w / 2.0,
            n.y + BOX_H + 13.0 + 12.0 * i as f64,
            escape_html(note)
        );
    }
    out.push_str("</g>");
}

fn draw_edge(out: &mut String, e: &Edge, at: &BTreeMap<String, (f64, f64, f64)>) {
    let (Some(&(fx, fy, fw)), Some(&(tx, ty, tw))) = (at.get(&e.from), at.get(&e.to)) else {
        return;
    };
    let (x1, y1, x2, y2) = (fx + fw / 2.0, fy + BOX_H, tx + tw / 2.0, ty);
    let my = (y1 + y2) / 2.0;
    let dash = if e.dashed { " dashed" } else { "" };
    let _ = write!(
        out,
        "<path class=\"edge{dash}\" data-p=\"{}\" d=\"M{x1:.1},{y1:.1} C{x1:.1},{my:.1} {x2:.1},{my:.1} {x2:.1},{y2:.1}\"/>",
        tag(&e.products)
    );
}

const STYLE: &str = "body{font-family:system-ui,sans-serif;margin:0;background:#fafafa;color:#222}\
header{padding:12px 20px;border-bottom:1px solid #ddd;background:#fff}h1{font-size:18px;margin:0 0 8px}\
.picker button{margin:2px 4px 2px 0;padding:4px 10px;border:1px solid #bbb;border-radius:14px;background:#fff;cursor:pointer}\
.picker button.on{background:#1f6feb;color:#fff;border-color:#1f6feb}\
.legend{font-size:12px;color:#555;margin-top:6px}.wrap{overflow-x:auto;padding:8px}\
.band{font-size:12px;fill:#888;font-weight:600}\
.node rect{stroke:#555;stroke-width:1.2}.product rect{fill:#dbeafe}.core rect{fill:#e5e7eb}\
.feature rect{fill:#dcfce7}.feature-variant rect{fill:#fef9c3}.module rect{fill:#fff}.module-variant rect{fill:#fef9c3}\
.label{font-size:12.5px;text-anchor:middle}.note{font-size:10.5px;text-anchor:middle;fill:#555}\
.edge{fill:none;stroke:#888;stroke-width:1.3}.edge.dashed{stroke-dasharray:5 4;stroke:#b45309}\
.dim{opacity:.15}.hit rect{stroke:#1f6feb;stroke-width:2.4}path.hit{stroke:#1f6feb;stroke-width:2.4}";

const SCRIPT: &str = "function pick(p){document.querySelectorAll('.picker button').forEach(b=>b.classList.toggle('on',b.dataset.p===p));\
document.querySelectorAll('[data-p]').forEach(el=>{if(el.tagName==='BUTTON')return;const on=!p||el.dataset.p.includes('|'+p+'|');\
el.classList.toggle('dim',!on);el.classList.toggle('hit',!!p&&on);});}";

/// The product line page. `selected` preselects one product's path (`view --product P`).
pub fn product_line_html(m: &ProductMatrix, title: &str, selected: Option<&str>) -> String {
    let (mut products, mut middle) = upper_nodes(m);
    let (mut modules, mut edges) = module_nodes_and_edges(m);
    edges.extend(product_edges(m));
    let widths = [
        place(&mut products),
        place(&mut middle),
        place(&mut modules),
    ];
    let page_w = widths.iter().cloned().fold(400.0, f64::max);
    center(&mut products, widths[0], page_w);
    center(&mut middle, widths[1], page_w);
    center(&mut modules, widths[2], page_w);
    let notes_below = modules.iter().map(|n| n.notes.len()).max().unwrap_or(0) as f64;
    let page_h = Y_MODULES + BOX_H + 24.0 + 12.0 * notes_below;
    let mut at = BTreeMap::new();
    for n in products.iter().chain(&middle).chain(&modules) {
        at.entry(n.label.clone()).or_insert((n.x, n.y, n.w));
    }
    let mut svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{page_w:.0}\" height=\"{page_h:.0}\" viewBox=\"0 0 {page_w:.0} {page_h:.0}\">");
    for (y, name) in [
        (Y_PRODUCTS - 10.0, "PRODUCTS"),
        (Y_MIDDLE - 10.0, "CORE AND PRODUCT FEATURES"),
        (Y_MODULES - 10.0, "MODULES"),
    ] {
        let _ = write!(
            svg,
            "<text x=\"{MARGIN}\" y=\"{y}\" class=\"band\">{name}</text>"
        );
    }
    for e in &edges {
        draw_edge(&mut svg, e, &at);
    }
    for n in products.iter().chain(&middle).chain(&modules) {
        draw_node(&mut svg, n);
    }
    svg.push_str("</svg>");
    let mut buttons = String::from("<button data-p=\"\" onclick=\"pick('')\">all</button>");
    for p in &m.products {
        let _ = write!(
            buttons,
            "<button data-p=\"{0}\" onclick=\"pick('{0}')\">{0}</button>",
            escape_html(p)
        );
    }
    let start = selected.map(escape_html).unwrap_or_default();
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{t}</title><style>{STYLE}</style></head><body>\
         <header><h1>{t}</h1><div class=\"picker\">{buttons}</div>\
         <div class=\"legend\">Lines: product → core and selected product features; core / feature → the modules it brings; \
         dashed: a module variant replaces the module.</div></header>\
         <div class=\"wrap\">{svg}</div><script>{SCRIPT}pick('{start}');</script></body></html>",
        t = escape_html(title)
    )
}
