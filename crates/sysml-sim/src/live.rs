//! Live HTML page for a set of simulation runs.
//!
//! One self-contained HTML file (no network, no build step) with a tab per scenario:
//! a scrubber and play button that move through the real trace, a sparkline per signal
//! grouped by its prefix (the data flow), the mode/fault events on the timeline, and the
//! requirement verdicts. Everything shown is the recorded run; nothing is pre-drawn.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::json;
use sysml_ir::{ConnectionUsage, Model, PackageMember, PartUsage};

use crate::{RegisteredScenario, RunResult};

/// A block diagram of one simulation for the live page. Blocks show their signals' values at the
/// scrubbed time; each flow is drawn as an arrow whose width follows the signal it carries.
/// Block ids are the model's part names, so the diagram can be matched to the SysML model.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Diagram {
    pub width: f64,
    pub height: f64,
    pub blocks: Vec<DiagramBlock>,
    pub flows: Vec<DiagramFlow>,
}

fn collect_part(p: &PartUsage, names: &mut BTreeSet<String>, conns: &mut Vec<ConnectionUsage>) {
    if let Some(n) = &p.name {
        names.insert(n.clone());
    }
    conns.extend(p.connections.iter().cloned());
    for c in &p.nested_parts {
        collect_part(c, names, conns);
    }
}

fn collect_members(
    members: &[PackageMember],
    names: &mut BTreeSet<String>,
    conns: &mut Vec<ConnectionUsage>,
) {
    for m in members {
        match m {
            PackageMember::Package(p) => collect_members(&p.members, names, conns),
            PackageMember::PartDef(d) => {
                conns.extend(d.connections.iter().cloned());
                for p in &d.parts {
                    collect_part(p, names, conns);
                }
            }
            PackageMember::PartUsage(p) => collect_part(p, names, conns),
            _ => {}
        }
    }
}

/// One block; `(x, y)` is its centre on a 1000 x 400 canvas.
#[derive(Debug, Clone, Serialize)]
pub struct DiagramBlock {
    pub id: String,
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub signals: Vec<String>,
}

/// One arrow from block `from` to block `to`, carrying `signal`.
#[derive(Debug, Clone, Serialize)]
pub struct DiagramFlow {
    pub from: String,
    pub to: String,
    pub signal: String,
    pub label: String,
}

impl Diagram {
    /// Derive the diagram from the model, with no per-model code. Each part instance that has
    /// signals is a block (signals are named `<instance>.<attribute>`). Each connection whose two
    /// ends belong to blocks is a flow; the end's owner is the path segment before its port.
    /// The flow carries the source block's first signal, and is labelled by the link type.
    /// Blocks are laid out in columns by flow depth.
    pub fn from_model(model: &Model, run: &RunResult) -> Diagram {
        let mut instances = BTreeSet::new();
        let mut conns: Vec<ConnectionUsage> = Vec::new();
        for m in &model.packages {
            collect_members(&m.members, &mut instances, &mut conns);
        }
        let owner = |path: &str| -> Option<String> {
            let segs: Vec<&str> = path.split('.').collect();
            (segs.len() >= 2).then(|| segs[segs.len() - 2].to_string())
        };
        let mut flows: Vec<(String, String, String)> = Vec::new();
        for c in &conns {
            let (Some(from), Some(to)) = (&c.from, &c.to) else {
                continue;
            };
            let (Some(a), Some(b)) = (owner(from), owner(to)) else {
                continue;
            };
            if a == b || !instances.contains(&a) || !instances.contains(&b) {
                continue;
            }
            let label = c
                .type_name
                .as_deref()
                .map(|t| {
                    t.trim_end_matches("Link")
                        .trim_end_matches("Channel")
                        .to_lowercase()
                })
                .or_else(|| c.name.clone())
                .unwrap_or_default();
            flows.push((a, b, label));
        }
        let signals_of = |inst: &str| -> Vec<String> {
            run.trace
                .signals
                .iter()
                .filter(|s| s.name.split_once('.').is_some_and(|(p, _)| p == inst))
                .map(|s| s.name.clone())
                .collect()
        };
        let mut nodes: BTreeSet<String> = BTreeSet::new();
        for (a, b, _) in &flows {
            nodes.insert(a.clone());
            nodes.insert(b.clone());
        }
        for inst in &instances {
            if !signals_of(inst).is_empty() {
                nodes.insert(inst.clone());
            }
        }
        // Column = breadth-first distance from the nodes nothing flows into. Breadth-first
        // search terminates on cycles, so every node gets its shortest distance.
        let mut indeg: BTreeMap<&str, usize> = nodes.iter().map(|n| (n.as_str(), 0)).collect();
        for (_, b, _) in &flows {
            *indeg.get_mut(b.as_str()).unwrap() += 1;
        }
        let mut depth: BTreeMap<&str, usize> = BTreeMap::new();
        let mut starts: Vec<&str> = indeg
            .iter()
            .filter(|(_, d)| **d == 0)
            .map(|(n, _)| *n)
            .collect();
        starts.extend(nodes.iter().map(|n| n.as_str())); // cycles with no source
        for start in starts {
            if depth.contains_key(start) {
                continue;
            }
            depth.insert(start, 0);
            let mut queue = std::collections::VecDeque::from([start]);
            while let Some(u) = queue.pop_front() {
                let du = depth[u];
                for (a, b, _) in &flows {
                    if a == u && !depth.contains_key(b.as_str()) {
                        depth.insert(b.as_str(), du + 1);
                        queue.push_back(b.as_str());
                    }
                }
            }
        }
        let max_depth = depth.values().copied().max().unwrap_or(0);
        let mut per_column: BTreeMap<usize, usize> = BTreeMap::new();
        for d in depth.values() {
            *per_column.entry(*d).or_default() += 1;
        }
        let max_rows = per_column.values().copied().max().unwrap_or(1);
        let mut seen: BTreeMap<usize, usize> = BTreeMap::new();
        let mut diagram = Diagram {
            width: 180.0 + 190.0 * max_depth as f64,
            height: 140.0 + 120.0 * max_rows as f64,
            ..Diagram::default()
        };
        for n in &nodes {
            let d = depth[n.as_str()];
            let row = *seen.entry(d).or_default();
            *seen.get_mut(&d).unwrap() += 1;
            diagram.blocks.push(DiagramBlock {
                id: n.clone(),
                label: n.clone(),
                x: 90.0 + 190.0 * d as f64,
                y: 70.0 + 120.0 * row as f64,
                signals: signals_of(n),
            });
        }
        for (a, b, label) in flows {
            let signal = signals_of(&a)
                .into_iter()
                .chain(signals_of(&b))
                .next()
                .unwrap_or_default();
            diagram.flows.push(DiagramFlow {
                from: a,
                to: b,
                signal,
                label,
            });
        }
        diagram
    }

    pub fn block(mut self, id: &str, label: &str, x: f64, y: f64, signals: &[&str]) -> Self {
        self.blocks.push(DiagramBlock {
            id: id.into(),
            label: label.into(),
            x,
            y,
            signals: signals.iter().map(|s| s.to_string()).collect(),
        });
        self
    }

    pub fn flow(mut self, from: &str, to: &str, signal: &str, label: &str) -> Self {
        self.flows.push(DiagramFlow {
            from: from.into(),
            to: to.into(),
            signal: signal.into(),
            label: label.into(),
        });
        self
    }

    /// Every signal the diagram names that the run does not record, or that no block or flow
    /// refers to a known block. An empty list means the diagram matches the run.
    pub fn problems(&self, run: &RunResult) -> Vec<String> {
        let mut out = Vec::new();
        let ids: Vec<&str> = self.blocks.iter().map(|b| b.id.as_str()).collect();
        let has = |name: &str| run.trace.signals.iter().any(|s| s.name == name);
        for b in &self.blocks {
            for sig in &b.signals {
                if !has(sig) {
                    out.push(format!("block {} shows unknown signal {sig}", b.id));
                }
            }
        }
        for f in &self.flows {
            if !has(&f.signal) {
                out.push(format!(
                    "flow {}->{} carries unknown signal {}",
                    f.from, f.to, f.signal
                ));
            }
            for end in [&f.from, &f.to] {
                if !ids.contains(&end.as_str()) {
                    out.push(format!(
                        "flow {}->{} names unknown block {end}",
                        f.from, f.to
                    ));
                }
            }
        }
        out
    }
}

/// One scenario's recorded run, ready for the page.
#[derive(Debug, Clone, Serialize)]
pub struct LiveScenario {
    pub key: String,
    pub name: String,
    pub description: String,
    pub expect_pass: bool,
    pub diagram: Diagram,
    pub run: RunResult,
}

/// Run every registered scenario and keep its trace.
pub fn collect(scenarios: Vec<RegisteredScenario>, model: &Model) -> Vec<LiveScenario> {
    scenarios
        .into_iter()
        .map(|s| {
            let outcome = (s.run)();
            let diagram = Diagram::from_model(model, &outcome.run);
            LiveScenario {
                key: s.key.to_string(),
                name: s.name.to_string(),
                description: s.description.to_string(),
                expect_pass: s.expect_pass,
                diagram,
                run: decimate(outcome.run, MAX_SAMPLES),
            }
        })
        .collect()
}

/// Samples kept per run on the page; the rest of a fine-step trace would only slow the browser.
const MAX_SAMPLES: usize = 2000;

/// Keep every `k`-th sample (and the last one) so a run has at most about `max` samples.
/// Events and verdicts are not sampled, so they are kept whole.
fn decimate(mut run: RunResult, max: usize) -> RunResult {
    let n = run.trace.time_s.len();
    if n <= max {
        return run;
    }
    let stride = n.div_ceil(max);
    let mut keep: Vec<usize> = (0..n).step_by(stride).collect();
    if keep.last() != Some(&(n - 1)) {
        keep.push(n - 1);
    }
    run.trace.time_s = keep.iter().map(|&i| run.trace.time_s[i]).collect();
    for sig in &mut run.trace.signals {
        sig.values = keep.iter().map(|&i| sig.values[i]).collect();
    }
    run
}

/// Build the page for `title` (a model or crate name) from already-run scenarios.
pub fn live_html(title: &str, scenarios: &[LiveScenario]) -> String {
    let payload = json!({ "title": title, "scenarios": scenarios });
    // A `</script>` inside the data would end the script block early.
    let data = serde_json::to_string(&payload)
        .expect("scenarios serialize")
        .replace("</", "<\\/");
    TEMPLATE
        .replace("__TITLE__", &html_escape(title))
        .replace("__DATA__", &data)
}

/// Run the scenarios and write `<out_dir>/<slug>.html`. Returns the file path.
pub fn write_page(
    title: &str,
    scenarios: Vec<RegisteredScenario>,
    model: &Model,
    out_dir: &Path,
) -> io::Result<PathBuf> {
    let runs = collect(scenarios, model);
    fs::create_dir_all(out_dir)?;
    let slug: String = title
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let path = out_dir.join(format!("{slug}.html"));
    fs::write(&path, live_html(title, &runs))?;
    Ok(path)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const TEMPLATE: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>__TITLE__ · live simulation</title>
<style>
  :root { --bg:#0d1117; --fg:#e6edf3; --mut:#8b949e; --card:#161b22; --line:#30363d; --acc:#58a6ff; --ok:#3fb950; --bad:#f85149; --warn:#d29922; }
  @media (prefers-color-scheme: light) { :root { --bg:#ffffff; --fg:#1f2328; --mut:#656d76; --card:#f6f8fa; --line:#d0d7de; --acc:#0969da; --ok:#1a7f37; --bad:#cf222e; --warn:#9a6700; } }
  * { box-sizing: border-box; }
  body { margin:0; font:14px/1.45 system-ui, -apple-system, Segoe UI, sans-serif; background:var(--bg); color:var(--fg); }
  header { padding:14px 20px; border-bottom:1px solid var(--line); display:flex; flex-wrap:wrap; gap:10px 16px; align-items:baseline; }
  header h1 { font-size:18px; margin:0; }
  header .sub { color:var(--mut); }
  nav { display:flex; flex-wrap:wrap; gap:6px; padding:10px 20px; border-bottom:1px solid var(--line); }
  nav button, .ctl button, .ctl select { font:inherit; color:var(--fg); background:var(--card); border:1px solid var(--line); border-radius:6px; padding:5px 10px; cursor:pointer; }
  nav button.on { border-color:var(--acc); color:var(--acc); }
  main { padding:16px 20px 40px; }
  .meta { display:flex; flex-wrap:wrap; gap:8px 18px; color:var(--mut); margin-bottom:6px; }
  .badge { font-weight:600; padding:1px 8px; border-radius:999px; border:1px solid currentColor; }
  .pass { color:var(--ok); } .fail { color:var(--bad); } .warn { color:var(--warn); }
  .ctl { position:sticky; top:0; z-index:2; background:var(--bg); padding:10px 0; display:flex; flex-wrap:wrap; gap:10px; align-items:center; border-bottom:1px solid var(--line); margin-bottom:14px; }
  .ctl input[type=range] { flex:1; min-width:220px; }
  .tl { position:relative; height:14px; margin:-4px 0 10px; }
  .tl i { position:absolute; top:0; width:2px; height:14px; background:var(--warn); transform:translateX(-1px); cursor:pointer; }
  .tl i.fault { background:var(--bad); }
  .tl i.mode { background:var(--acc); }
  h2 { font-size:15px; margin:18px 0 8px; color:var(--mut); font-weight:600; text-transform:uppercase; letter-spacing:.04em; }
  .group { margin-bottom:14px; }
  .group h3 { font-size:14px; margin:0 0 6px; }
  .grid { display:grid; grid-template-columns:repeat(auto-fill,minmax(280px,1fr)); gap:10px; }
  .card { background:var(--card); border:1px solid var(--line); border-radius:8px; padding:8px 10px; }
  .card .nm { color:var(--mut); font-size:12px; word-break:break-all; }
  .card .val { font-size:18px; font-variant-numeric:tabular-nums; }
  .card canvas { width:100%; height:56px; display:block; margin-top:4px; }
  .events { display:flex; flex-direction:column; gap:4px; max-height:200px; overflow:auto; }
  .events button { text-align:left; font:inherit; color:var(--fg); background:none; border:1px solid transparent; border-radius:4px; padding:2px 6px; cursor:pointer; font-variant-numeric:tabular-nums; }
  .events button:hover { border-color:var(--line); }
  .events .fault { color:var(--bad); } .events .mode { color:var(--acc); }
  table { width:100%; border-collapse:collapse; background:var(--card); border:1px solid var(--line); border-radius:8px; overflow:hidden; }
  th, td { text-align:left; padding:6px 10px; border-bottom:1px solid var(--line); vertical-align:top; }
  th { color:var(--mut); font-weight:600; font-size:12px; }
  td.num { font-variant-numeric:tabular-nums; white-space:nowrap; }
  .desc { color:var(--mut); max-width:900px; }
  .empty { color:var(--mut); font-style:italic; }
  #diagram { background:var(--card); border:1px solid var(--line); border-radius:8px; padding:6px; height:460px; overflow:auto; }
  #diagram svg { display:block; margin:0 auto; }
</style>
</head>
<body>
<header>
  <h1>__TITLE__</h1>
  <span class="sub">live simulation · every value below comes from the recorded run</span>
</header>
<nav id="tabs"></nav>
<main id="panel"></main>
<script>
const PAGE = __DATA__;
const $ = s => document.querySelector(s);
const esc = s => String(s).replace(/[&<>"]/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c]));
const fmt = x => {
  if (x === null || x === undefined || !isFinite(x)) return '–';
  const a = Math.abs(x);
  if (a !== 0 && (a < 1e-3 || a >= 1e6)) return x.toExponential(3);
  return String(+x.toPrecision(5));
};
const groupOf = name => { const i = name.indexOf('.'); return i > 0 ? name.slice(0, i) : 'signals'; };

let sc = null, idx = 0, timer = null, speed = 1, drawn = [], zoom = 1;

function renderTabs(active) {
  $('#tabs').innerHTML = PAGE.scenarios.map((s, i) =>
    `<button data-i="${i}" class="${i === active ? 'on' : ''}">${esc(s.name)}</button>`).join('');
  $('#tabs').onclick = e => { const b = e.target.closest('button'); if (b) show(+b.dataset.i); };
}

function show(i) {
  stop();
  sc = PAGE.scenarios[i];
  renderTabs(i);
  const r = sc.run, tr = r.trace, n = tr.time_s.length;
  idx = 0;
  const verdict = r.pass
    ? '<span class="badge pass">PASS</span>' : '<span class="badge fail">FAIL</span>';
  const expect = (r.pass === sc.expect_pass)
    ? '<span class="pass">as expected</span>'
    : '<span class="warn">unexpected: expected ' + (sc.expect_pass ? 'pass' : 'fail') + '</span>';

  // Group signals by prefix: each group is one part of the data flow.
  const groups = {};
  tr.signals.forEach((s, k) => { (groups[groupOf(s.name)] = groups[groupOf(s.name)] || []).push(k); });
  const groupHtml = Object.keys(groups).map(g => `
      <div class="group"><h3>${esc(g)}</h3><div class="grid">
      ${groups[g].map(k => `<div class="card">
          <div class="nm">${esc(tr.signals[k].name)}</div>
          <div class="val" id="v${k}">–</div>
          <canvas id="c${k}"></canvas></div>`).join('')}
      </div></div>`).join('');

  const evs = tr.events || [];
  const ticks = evs.map(e => {
    const p = r.end_time_s > 0 ? (100 * e.t_s / r.end_time_s) : 0;
    return `<i class="${e.kind === 'Fault' ? 'fault' : 'mode'}" style="left:${p.toFixed(2)}%" title="${esc(e.name)}"></i>`;
  }).join('');
  const evList = evs.length ? evs.map((e, k) => `
      <button data-t="${e.t_s}" class="${e.kind === 'Fault' ? 'fault' : 'mode'}">
        ${fmt(e.t_s)} s · ${esc(e.kind)} · ${esc(e.name)}</button>`).join('')
    : '<div class="empty">No mode or fault events in this run.</div>';

  const verdicts = r.verdicts.length ? `<table>
      <tr><th>Requirement</th><th>Result</th><th>Min margin</th><th>First violation</th><th>Message</th></tr>
      ${r.verdicts.map(v => `<tr>
          <td><b>${esc(v.requirement_id)}</b><br><span class="desc">${esc(v.requirement_name || '')}</span></td>
          <td class="${v.pass ? 'pass' : 'fail'}">${v.pass ? 'pass' : 'fail'}</td>
          <td class="num">${fmt(v.min_margin)}</td>
          <td class="num">${v.first_violation_s == null ? '–' : fmt(v.first_violation_s) + ' s'}</td>
          <td>${esc(v.message || '')}</td></tr>`).join('')}
    </table>` : '<div class="empty">No requirement verdicts in this run.</div>';

  $('#panel').innerHTML = `
    <div class="meta">
      ${verdict} ${expect}
      <span>${esc(sc.key)}</span>
      <span>duration ${fmt(r.end_time_s)} s</span>
      <span>step ${fmt(r.dt_s)} s · ${r.steps} steps</span>
      ${r.stopped_early ? '<span class="warn">stopped early</span>' : ''}
    </div>
    <p class="desc">${esc(sc.description)}</p>
    <div class="ctl">
      <button id="play">Play</button>
      <button id="reset">Reset</button>
      <label>Diagram zoom <select id="zoom">
        <option value="0.5">50%</option><option value="0.75">75%</option><option value="1" selected>fit</option>
        <option value="1.5">150%</option><option value="2">200%</option>
      </select></label>
      <select id="speed">
        <option value="0.5">0.5×</option><option value="1" selected>1×</option>
        <option value="2">2×</option><option value="4">4×</option><option value="8">8×</option>
      </select>
      <input id="scrub" type="range" min="0" max="${Math.max(0, n - 1)}" value="0">
      <span id="t" style="font-variant-numeric:tabular-nums;min-width:110px">0.00 s</span>
    </div>
    <div class="tl">${ticks}</div>
    ${sc.diagram.blocks.length ? '<h2>Block diagram</h2><div id="diagram"></div>' : ''}
    <h2>Data flow</h2>
    ${n ? groupHtml : '<div class="empty">This run recorded no signals.</div>'}
    <h2>Events</h2>
    <div class="events">${evList}</div>
    <h2>Results</h2>
    ${verdicts}`;

  $('#play').onclick = () => (timer ? stop() : play());
  $('#reset').onclick = () => { stop(); seek(0); };
  $('#speed').onchange = e => { speed = +e.target.value; };
  $('#zoom').onchange = e => { zoom = +e.target.value; seek(idx); };
  $('#scrub').oninput = e => { stop(); seek(+e.target.value); };
  document.querySelectorAll('.events button').forEach(b =>
    b.onclick = () => { stop(); seek(nearest(+b.dataset.t)); });
  document.querySelectorAll('.tl i').forEach(t => t.onclick = e => {
    stop(); const f = parseFloat(t.style.left) / 100; seek(Math.round(f * (n - 1))); });

  drawn = tr.signals.map((s, k) => setupCanvas(k, s.values));
  seek(0);
}

// Block diagram: blocks show signal values now; arrows are wider and dashed while their signal is
// active. The dash phase is driven by one animation loop, so the arrows keep moving when paused.
let dashPhase = 0;
function animateFlows() {
  // Motion only while the sim is playing: not before it starts, and not after it ends or on pause.
  if (timer) {
    dashPhase = (dashPhase + 0.5) % 32;
    document.querySelectorAll('#diagram .flow').forEach(e => e.setAttribute('stroke-dashoffset', -dashPhase));
  }
  requestAnimationFrame(animateFlows);
}
requestAnimationFrame(animateFlows);

function diagramSVG(idx) {
  const D = sc && sc.diagram;
  if (!D || !D.blocks.length) return '';
  const tr = sc.run.trace;
  const now = {}, norm = {};
  tr.signals.forEach(s => {
    let m = 0;
    s.values.forEach(v => { if (isFinite(v)) m = Math.max(m, Math.abs(v)); });
    const v = s.values[idx];
    now[s.name] = v;
    norm[s.name] = (m > 0 && isFinite(v)) ? Math.min(1, Math.abs(v) / m) : 0;
  });
  const B = {};
  const HW = 85;
  const W = D.width || 1000, H = D.height || 400;
  D.blocks.forEach(b => {
    const h = 30 + 17 * Math.max(1, b.signals.length);
    const act = Math.max(0, ...b.signals.map(s => norm[s] || 0));
    B[b.id] = { ...b, h, act };
  });
  // Point on a block's border, from its centre towards (ux, uy), a unit vector.
  const border = (b, ux, uy) => {
    const tx = Math.abs(ux) > 1e-9 ? HW / Math.abs(ux) : Infinity;
    const ty = Math.abs(uy) > 1e-9 ? (b.h / 2) / Math.abs(uy) : Infinity;
    return Math.min(tx, ty) + 4;
  };
  const area = document.getElementById('diagram');
  const fit = Math.min(((area && area.clientWidth) || 900) / W, 420 / H) * zoom;
  let out = `<svg viewBox="0 0 ${W} ${H}" role="img" aria-label="block diagram" style="width:${(W * fit).toFixed(0)}px;height:${(H * fit).toFixed(0)}px">
    <defs><marker id="arr" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto">
      <path d="M0,0 L10,5 L0,10 z" style="fill:var(--mut)"/></marker></defs>`;
  D.flows.forEach(f => {
    const a = B[f.from], b = B[f.to];
    if (!a || !b) return;
    const dx = b.x - a.x, dy = b.y - a.y, L = Math.hypot(dx, dy) || 1;
    const ux = dx / L, uy = dy / L;
    const sa = border(a, ux, uy), sb = border(b, -ux, -uy);
    const x1 = a.x + ux * sa, y1 = a.y + uy * sa, x2 = b.x - ux * sb, y2 = b.y - uy * sb;
    const mag = norm[f.signal] || 0;
    const val = now[f.signal];
    out += `<line x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}" style="stroke:var(--line)" stroke-width="2" marker-end="url(#arr)"/>`;
    if (mag > 0.01) {
      out += `<line class="flow" x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}" style="stroke:var(--acc)"
        stroke-width="${(1.5 + 7 * mag).toFixed(2)}" stroke-opacity="${(0.35 + 0.65 * mag).toFixed(2)}"
        stroke-dasharray="6 10"/>`;
    }
    const mx = (x1 + x2) / 2, my = (y1 + y2) / 2 - 8;
    const tip = `${f.from} → ${f.to}: ${f.label} (${f.signal || 'no signal'} = ${fmt(val)})`;
    if (mag > 0.01) {
      out += `<text x="${mx}" y="${my}" text-anchor="middle" font-size="12" style="fill:var(--fg);stroke:var(--card);stroke-width:4px;paint-order:stroke">
        ${esc(f.label)}: ${esc(fmt(val))}<title>${esc(tip)}</title></text>`;
    } else {
      out += `<line x1="${mx}" y1="${my}" x2="${mx}" y2="${my}"><title>${esc(tip)}</title></line>`;
    }
  });
  Object.values(B).forEach(b => {
    const x = b.x - HW, y = b.y - b.h / 2;
    out += `<rect x="${x}" y="${y}" width="${2 * HW}" height="${b.h}" rx="10"
      style="fill:var(--card);stroke:var(--acc);stroke-opacity:${(0.2 + 0.8 * b.act).toFixed(2)}"
      stroke-width="${(1 + 2 * b.act).toFixed(2)}"/>`;
    out += `<text x="${x + 10}" y="${y + 19}" font-size="14" font-weight="600" style="fill:var(--fg)">${esc(b.label)}</text>`;
    b.signals.forEach((s, i) => {
      const yy = y + 38 + 17 * i;
      const short = s.indexOf('.') > 0 ? s.slice(s.indexOf('.') + 1) : s;
      out += `<text x="${x + 10}" y="${yy}" font-size="12" style="fill:var(--mut)">${esc(short)}</text>
        <text x="${x + 2 * HW - 10}" y="${yy}" font-size="12" text-anchor="end" style="fill:var(--fg)">${esc(fmt(now[s]))}</text>`;
    });
  });
  return out + '</svg>';
}

function nearest(t) {
  const ts = sc.run.trace.time_s;
  let lo = 0, hi = ts.length - 1;
  while (lo < hi) { const m = (lo + hi) >> 1; if (ts[m] < t) lo = m + 1; else hi = m; }
  return lo;
}

function setupCanvas(k, values) {
  const c = document.getElementById('c' + k);
  const dpr = window.devicePixelRatio || 1;
  const w = c.clientWidth, h = c.clientHeight;
  c.width = Math.max(1, w * dpr); c.height = Math.max(1, h * dpr);
  let lo = Infinity, hi = -Infinity;
  values.forEach(v => { if (isFinite(v)) { if (v < lo) lo = v; if (v > hi) hi = v; } });
  if (!isFinite(lo)) { lo = 0; hi = 1; }
  if (hi === lo) { hi = lo + 1; }
  return { c, values, lo, hi, dpr, w, h };
}

function drawSpark(d, at) {
  const ctx = d.c.getContext('2d');
  ctx.setTransform(d.dpr, 0, 0, d.dpr, 0, 0);
  ctx.clearRect(0, 0, d.w, d.h);
  const v = d.values, n = v.length;
  const x = i => (n > 1 ? i / (n - 1) : 0) * (d.w - 2) + 1;
  const y = val => d.h - 4 - ((val - d.lo) / (d.hi - d.lo)) * (d.h - 8);
  ctx.strokeStyle = getComputedStyle(document.body).getPropertyValue('--acc');
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  let pen = false;
  for (let i = 0; i < n; i++) {
    if (!isFinite(v[i])) { pen = false; continue; }
    pen ? ctx.lineTo(x(i), y(v[i])) : ctx.moveTo(x(i), y(v[i]));
    pen = true;
  }
  ctx.stroke();
  ctx.strokeStyle = getComputedStyle(document.body).getPropertyValue('--mut');
  ctx.lineWidth = 1;
  ctx.beginPath(); ctx.moveTo(x(at), 0); ctx.lineTo(x(at), d.h); ctx.stroke();
  if (isFinite(v[at])) {
    ctx.fillStyle = getComputedStyle(document.body).getPropertyValue('--fg');
    ctx.beginPath(); ctx.arc(x(at), y(v[at]), 2.5, 0, 6.283); ctx.fill();
  }
}

function seek(i) {
  const n = sc.run.trace.time_s.length;
  if (!n) return;
  idx = Math.max(0, Math.min(n - 1, i));
  $('#scrub').value = idx;
  $('#t').textContent = fmt(sc.run.trace.time_s[idx]) + ' s';
  if ($('#diagram')) $('#diagram').innerHTML = diagramSVG(idx);
  sc.run.trace.signals.forEach((s, k) => {
    const el = document.getElementById('v' + k);
    if (el) el.textContent = fmt(s.values[idx]);
    if (drawn[k]) drawSpark(drawn[k], idx);
  });
}

function play() {
  const n = sc.run.trace.time_s.length;
  $('#play').textContent = 'Pause';
  timer = setInterval(() => {
    const step = Math.max(1, Math.round((n / 400) * speed));
    if (idx >= n - 1) { stop(); return; }
    seek(idx + step);
  }, 40);
}

function stop() {
  if (timer) clearInterval(timer);
  timer = null;
  const p = document.getElementById('play');
  if (p) p.textContent = 'Play';
}

window.addEventListener('resize', () => { if (sc) show(PAGE.scenarios.indexOf(sc)); });
if (PAGE.scenarios.length) show(0);
else $('#panel').innerHTML = '<div class="empty">No scenarios registered.</div>';
</script>
</body>
</html>
"##;
