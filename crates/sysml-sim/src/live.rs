//! Live HTML page for a set of simulation runs.
//!
//! One self-contained HTML file (no network, no build step) with a tab per scenario:
//! a scrubber and play button that move through the real trace, a sparkline per signal
//! grouped by its prefix (the data flow), the mode/fault events on the timeline, and the
//! requirement verdicts. Everything shown is the recorded run; nothing is pre-drawn.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::json;

use crate::{RegisteredScenario, RunResult};

/// One scenario's recorded run, ready for the page.
#[derive(Debug, Clone, Serialize)]
pub struct LiveScenario {
    pub key: String,
    pub name: String,
    pub description: String,
    pub expect_pass: bool,
    pub run: RunResult,
}

/// Run every registered scenario and keep its trace.
pub fn collect(scenarios: Vec<RegisteredScenario>) -> Vec<LiveScenario> {
    scenarios
        .into_iter()
        .map(|s| {
            let outcome = (s.run)();
            LiveScenario {
                key: s.key.to_string(),
                name: s.name.to_string(),
                description: s.description.to_string(),
                expect_pass: s.expect_pass,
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
    out_dir: &Path,
) -> io::Result<PathBuf> {
    let runs = collect(scenarios);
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

let sc = null, idx = 0, timer = null, speed = 1, drawn = [];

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
      <select id="speed">
        <option value="0.5">0.5×</option><option value="1" selected>1×</option>
        <option value="2">2×</option><option value="4">4×</option><option value="8">8×</option>
      </select>
      <input id="scrub" type="range" min="0" max="${Math.max(0, n - 1)}" value="0">
      <span id="t" style="font-variant-numeric:tabular-nums;min-width:110px">0.00 s</span>
    </div>
    <div class="tl">${ticks}</div>
    <h2>Data flow</h2>
    ${n ? groupHtml : '<div class="empty">This run recorded no signals.</div>'}
    <h2>Events</h2>
    <div class="events">${evList}</div>
    <h2>Results</h2>
    ${verdicts}`;

  $('#play').onclick = () => (timer ? stop() : play());
  $('#reset').onclick = () => { stop(); seek(0); };
  $('#speed').onchange = e => { speed = +e.target.value; };
  $('#scrub').oninput = e => { stop(); seek(+e.target.value); };
  document.querySelectorAll('.events button').forEach(b =>
    b.onclick = () => { stop(); seek(nearest(+b.dataset.t)); });
  document.querySelectorAll('.tl i').forEach(t => t.onclick = e => {
    stop(); const f = parseFloat(t.style.left) / 100; seek(Math.round(f * (n - 1))); });

  drawn = tr.signals.map((s, k) => setupCanvas(k, s.values));
  seek(0);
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
