//! Self-contained offline HTML viewer for `asysdsl-net` runs (zero CDN / external requests).
//! Renders an interactive hop-column topology SVG, servo/offset timeline, and full KPI/finding tables.

use crate::check::Finding;
use crate::observe::Observer;
use crate::sim::RunSummary;
use crate::spec::NetSpec;

pub fn render_net_html(
    spec: &NetSpec,
    summary: &RunSummary,
    obs: &Observer,
    findings: &[Finding],
) -> String {
    let payload = serde_json::json!({
        "spec": spec,
        "summary": summary,
        "findings": findings,
        "states": obs.states,
        "changes": obs.changes.iter().take(20_000).collect::<Vec<_>>(),
    });
    let json = serde_json::to_string(&payload)
        .unwrap_or_else(|_| "{}".into())
        .replace("</", "<\\/");
    let title = format!("{} — asysdsl-net view", spec.system);
    HTML_TEMPLATE
        .replace("__TITLE__", &title)
        .replace("__DATA__", &json)
}

const HTML_TEMPLATE: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>__TITLE__</title>
<style>
:root { --bg:#0f172a; --panel:#1e293b; --border:#334155; --fg:#e2e8f0; --muted:#94a3b8; --ok:#22c55e; --warn:#f59e0b; --err:#ef4444; --info:#38bdf8; }
* { box-sizing:border-box; }
body { margin:0; font-family:ui-sans-serif,system-ui,sans-serif; background:var(--bg); color:var(--fg); padding:20px; }
h1 { margin:0 0 6px; font-size:20px; }
.sub { color:var(--muted); font-size:13px; margin-bottom:16px; }
.grid { display:grid; grid-template-columns:1.3fr 1fr; gap:16px; margin-bottom:16px; }
.card { background:var(--panel); border:1px solid var(--border); border-radius:10px; padding:14px; }
.badge { display:inline-block; padding:2px 8px; border-radius:999px; font-size:12px; font-weight:600; }
.pass { background:#14532d; color:#86efac; }
.fail { background:#7f1d1d; color:#fca5a5; }
.warn { background:#78350f; color:#fcd34d; }
.info { background:#0c4a6e; color:#7dd3fc; }
table { width:100%; border-collapse:collapse; font-size:12px; }
th, td { text-align:left; padding:6px 8px; border-bottom:1px solid var(--border); }
th { color:var(--muted); font-weight:600; }
svg { width:100%; height:260px; display:block; }
.scrubber { width:100%; margin:8px 0 4px; }
@media (max-width:900px) { .grid { grid-template-columns:1fr; } }
</style>
</head>
<body>
<div id="app"></div>
<script>
const D = __DATA__;
const app = document.getElementById('app');
const S = D.summary;
const statusCls = S.status === 'Pass' || S.status === 'pass' ? 'pass' : 'fail';

function fmt(x, u) { return x == null ? '—' : (typeof x === 'number' ? x.toPrecision(4) + (u ? ' ' + u : '') : x); }

let html = `<h1>${S.system} <span class="badge ${statusCls}">${S.status}</span></h1>`;
html += `<div class="sub">duration ${S.duration_s}s · seed ${S.seed} · events ${S.events} · states ${S.states}</div>`;
html += `<div class="grid">`;
html += `<div class="card"><strong>Topology</strong><svg id="topo" viewBox="0 0 640 260"></svg><input id="scrub" class="scrubber" type="range" min="0" max="${Math.round(S.duration_s*1000)}" value="${Math.round(S.duration_s*1000)}"><div class="sub" id="tlabel">t = ${S.duration_s.toFixed(3)} s</div></div>`;
html += `<div class="card"><strong>Requirements</strong><table><tr><th>ID</th><th>Status</th><th>Measured</th><th>Limit</th></tr>`;
for (const r of S.requirements) {
  const cls = String(r.status).toLowerCase() === 'pass' ? 'pass' : 'fail';
  html += `<tr><td>${r.id}</td><td><span class="badge ${cls}">${r.status}</span></td><td>${r.measured}</td><td>${r.limit}</td></tr>`;
}
html += `</table><br><strong>Checks (${D.findings.length})</strong><table><tr><th>Check</th><th>Severity</th><th>Message</th></tr>`;
for (const f of D.findings) {
  const s = String(f.severity).toLowerCase();
  const cls = s === 'error' ? 'fail' : s === 'warning' ? 'warn' : 'info';
  html += `<tr><td>${f.check}</td><td><span class="badge ${cls}">${f.allowed ? 'allowed' : f.severity}</span></td><td>${f.message}</td></tr>`;
}
html += `</table></div></div>`;

html += `<div class="grid">`;
html += `<div class="card"><strong>Clocks</strong><table><tr><th>Node</th><th>Role</th><th>Servo</th><th>Drift (ppm)</th><th>Max |offset| (µs)</th></tr>`;
for (const c of S.clocks) {
  html += `<tr><td>${c.node}</td><td>${c.is_grandmaster ? 'GM' : (c.gptp_member ? 'slave' : 'transparent')}</td><td>${c.servo_state}</td><td>${c.drift_ppm.toFixed(2)}</td><td>${(c.max_abs_offset_after_settle_s*1e6).toFixed(3)}</td></tr>`;
}
html += `</table></div>`;
html += `<div class="card"><strong>Streams</strong><table><tr><th>Stream</th><th>Path</th><th>Rel / Del / Lost</th><th>Miss</th><th>Max Lat (µs)</th></tr>`;
for (const st of S.streams) {
  html += `<tr><td>${st.name}</td><td>${st.path.join(' → ')}</td><td>${st.frames_released} / ${st.frames_delivered} / ${st.frames_lost}</td><td>${st.deadline_misses}</td><td>${st.latency_max_s != null ? (st.latency_max_s*1e6).toFixed(1) : '—'}</td></tr>`;
}
html += `</table></div></div>`;
app.innerHTML = html;

// Draw topology SVG
const svg = document.getElementById('topo');
const nodes = D.spec.nodes;
const pos = {};
const cols = { sensor: 90, bridge: 320, ecu: 550, mcu: 550, actuator: 550, endStation: 550 };
const counts = {};
for (const n of nodes) {
  const x = cols[n.kind] || 320;
  const idx = counts[x] || 0;
  counts[x] = idx + 1;
  pos[n.name] = { x, y: 55 + idx * 65 };
}
let s = '';
for (const l of D.spec.links) {
  const a = pos[l.a_node], b = pos[l.b_node];
  if (!a || !b) continue;
  s += `<line x1="${a.x}" y1="${a.y}" x2="${b.x}" y2="${b.y}" stroke="#64748b" stroke-width="2.5"/>`;
}
for (const n of nodes) {
  const p = pos[n.name];
  const clk = S.clocks.find(c => c.node === n.name);
  const fill = clk && clk.servo_state === 'locked' ? '#166534' : clk && clk.servo_state === 'locking' ? '#854d0e' : '#334155';
  s += `<g><rect x="${p.x-54}" y="${p.y-20}" width="108" height="40" rx="8" fill="${fill}" stroke="#94a3b8" stroke-width="1.5"/>`;
  s += `<text x="${p.x}" y="${p.y-2}" text-anchor="middle" fill="#f8fafc" font-size="12" font-weight="600">${n.name}</text>`;
  s += `<text x="${p.x}" y="${p.y+13}" text-anchor="middle" fill="#cbd5e1" font-size="10">${n.kind}${clk ? ' · '+clk.servo_state : ''}</text></g>`;
}
svg.innerHTML = s;

const scrub = document.getElementById('scrub');
const tlabel = document.getElementById('tlabel');
const stateByPath = {};
for (const st of D.states || []) stateByPath[st.path] = st;
function valueAt(path, tNs) {
  const st = stateByPath[path];
  if (!st) return null;
  let last = null;
  for (const c of D.changes || []) {
    if (c.t_ns > tNs) break;
    if (c.id === st.id) last = c.v;
  }
  if (last === null) return null;
  return st.kind === 'enum' ? (st.literals[Math.round(last)] || String(last)) : last;
}
function paintAt(tMs) {
  const tNs = tMs * 1e6;
  tlabel.textContent = `t = ${(tMs/1000).toFixed(3)} s`;
  let out = '';
  for (const l of D.spec.links) {
    const a = pos[l.a_node], b = pos[l.b_node];
    if (!a || !b) continue;
    out += `<line x1="${a.x}" y1="${a.y}" x2="${b.x}" y2="${b.y}" stroke="#64748b" stroke-width="2.5"/>`;
  }
  for (const n of nodes) {
    const p = pos[n.name];
    const sv = valueAt(`${S.system}.${n.name}.clock.servo.servoState`, tNs);
    const off = valueAt(`${S.system}.${n.name}.clock.trueOffsetFromGm`, tNs);
    const label = sv || (S.clocks.find(c => c.node === n.name)?.servo_state) || '';
    const fill = label === 'locked' ? '#166534' : label === 'locking' ? '#854d0e' : label === 'holdover' ? '#7f1d1d' : '#334155';
    const offTxt = off != null ? ` · ${(off*1e6).toFixed(2)}µs` : '';
    out += `<g><rect x="${p.x-58}" y="${p.y-20}" width="116" height="40" rx="8" fill="${fill}" stroke="#94a3b8" stroke-width="1.5"/>`;
    out += `<text x="${p.x}" y="${p.y-2}" text-anchor="middle" fill="#f8fafc" font-size="12" font-weight="600">${n.name}</text>`;
    out += `<text x="${p.x}" y="${p.y+13}" text-anchor="middle" fill="#cbd5e1" font-size="10">${label}${offTxt}</text></g>`;
  }
  svg.innerHTML = out;
}
paintAt(Number(scrub.value));
scrub.addEventListener('input', () => paintAt(Number(scrub.value)));
</script>
</body>
</html>
"##;
