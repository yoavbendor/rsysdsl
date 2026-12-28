//! Self-contained, CSP-safe HTML renderer for self-painting CSS/DOM parts bound to WASM memory.

use crate::css::{generate_default_css, parse_paint_css};
use crate::scene::{scene_from_micro, scene_from_net, PaintScene};
use asysdsl_net::NetSpec;
use sysml_micro::MicroSession;

/// Compile a `MicroSession` (`.msysml`) into a standalone self-painting HTML page.
pub fn paint_model_html(
    session: &MicroSession,
    title: &str,
    custom_css: Option<&str>,
) -> Result<String, String> {
    let scene = scene_from_micro(session, title)?;
    render_paint_html(&scene, custom_css)
}

/// Compile a `NetSpec` (`.net`) into a standalone self-painting HTML page.
pub fn paint_net_html(
    spec: &NetSpec,
    title: &str,
    custom_css: Option<&str>,
) -> Result<String, String> {
    let scene = scene_from_net(spec, title)?;
    render_paint_html(&scene, custom_css)
}

/// Render any `PaintScene` with auto-generated + optional custom CSS graphical style sheets.
pub fn render_paint_html(scene: &PaintScene, custom_css: Option<&str>) -> Result<String, String> {
    let mut css_text = generate_default_css(scene);
    if let Some(extra) = custom_css {
        // Validate upfront so unsafe stylesheets never enter the generated page.
        let _ = parse_paint_css(extra)?;
        css_text.push_str("\n/* User CSS overrides */\n");
        css_text.push_str(extra);
        css_text.push('\n');
    }
    let rules = parse_paint_css(&css_text)?;
    let payload = serde_json::json!({
        "scene": scene,
        "rules": rules,
        "cssText": css_text,
    });
    let json = serde_json::to_string(&payload)
        .map_err(|e| format!("failed to serialize paint scene: {e}"))?
        .replace("</", "<\\/");
    let safe_title = scene
        .title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    Ok(HTML_TEMPLATE
        .replace("__TITLE__", &safe_title)
        .replace("__PAYLOAD__", &json))
}

const HTML_TEMPLATE: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>__TITLE__</title>
<style>
:root {
  --bg: #0b1120;
  --panel: #111827;
  --card: #172033;
  --border: #2a3752;
  --fg: #e5e7eb;
  --muted: #94a3b8;
  --ok: #22c55e;
  --warn: #f59e0b;
  --err: #ef4444;
  --accent: #38bdf8;
}
* { box-sizing: border-box; }
body {
  margin: 0;
  font-family: ui-sans-serif, system-ui, -apple-system, sans-serif;
  background: radial-gradient(circle at 12% 0%, #16223d 0%, var(--bg) 52%);
  color: var(--fg);
  min-height: 100vh;
}
header {
  display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px;
  padding: 14px 20px; border-bottom: 1px solid var(--border); background: rgba(17,24,39,0.92);
  position: sticky; top: 0; z-index: 20; backdrop-filter: blur(8px);
}
.title-group h1 { margin: 0; font-size: 18px; letter-spacing: -0.01em; }
.meta { font-size: 12px; color: var(--muted); margin-top: 2px; }
.controls { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
button {
  background: #1e293b; color: var(--fg); border: 1px solid var(--border); border-radius: 7px;
  padding: 6px 11px; font-size: 12px; font-weight: 600; cursor: pointer; transition: 0.15s;
}
button:hover { border-color: var(--accent); background: #26354e; }
button.primary { background: #0284c7; border-color: #38bdf8; color: #fff; }
button.primary:hover { background: #0369a1; }
button.active { background: #166534; border-color: #22c55e; }
.pill {
  display: inline-flex; align-items: center; gap: 5px; padding: 3px 9px;
  border-radius: 999px; font-size: 11px; font-weight: 700; letter-spacing: 0.02em;
}
.pill.pass { background: rgba(34,197,94,0.16); color: #86efac; border: 1px solid rgba(34,197,94,0.45); }
.pill.fail { background: rgba(239,68,68,0.18); color: #fca5a5; border: 1px solid rgba(239,68,68,0.5); }
.pill.info { background: rgba(56,189,248,0.15); color: #7dd3fc; border: 1px solid rgba(56,189,248,0.35); }
.reqs-bar {
  display: flex; flex-wrap: wrap; gap: 8px; padding: 10px 20px;
  border-bottom: 1px solid var(--border); background: rgba(15,23,42,0.72);
}
.workspace { position: relative; padding: 20px; }
#wires { position: absolute; inset: 0; width: 100%; height: 100%; pointer-events: none; z-index: 1; }
.canvas {
  position: relative; z-index: 2;
  display: grid; grid-template-columns: repeat(auto-fill, minmax(265px, 1fr)); gap: 18px;
}
@keyframes pulse-border {
  0%, 100% { box-shadow: 0 0 0 0 rgba(239,68,68,0.45), 0 8px 24px rgba(0,0,0,0.35); }
  50% { box-shadow: 0 0 0 6px rgba(239,68,68,0), 0 8px 24px rgba(0,0,0,0.35); }
}
.part-card {
  --accent: #38bdf8;
  --glow: transparent;
  background: linear-gradient(180deg, rgba(255,255,255,0.025), rgba(0,0,0,0.08)), var(--card);
  border: 1.5px solid var(--border);
  border-top: 3px solid var(--accent);
  border-radius: 12px;
  padding: 13px;
  box-shadow: 0 0 18px var(--glow), 0 8px 24px rgba(0,0,0,0.28);
  transition: border-color 0.2s, box-shadow 0.2s, transform 0.15s;
}
.part-card:hover { transform: translateY(-1px); }
.part-card.pulse { animation: pulse-border 1.15s ease-in-out infinite; }
.part-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 10px; }
.part-id { display: flex; align-items: center; gap: 8px; font-weight: 700; font-size: 14px; }
.part-sub { font-size: 10px; color: var(--muted); text-transform: uppercase; letter-spacing: 0.06em; }
.icon-box {
  width: 28px; height: 28px; border-radius: 7px; display: grid; place-items: center;
  background: rgba(255,255,255,0.05); border: 1px solid var(--accent); color: var(--accent);
}
.state-badge {
  font-size: 10px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.05em;
  padding: 2px 8px; border-radius: 999px; border: 1px solid var(--accent); color: var(--accent);
  background: rgba(255,255,255,0.04);
}
.display-zone {
  background: rgba(11,17,32,0.55); border: 1px solid rgba(148,163,184,0.16);
  border-radius: 8px; padding: 9px; margin-bottom: 10px; display: flex; align-items: center; gap: 10px;
}
.bar-wrap { flex: 1; }
.bar-label { display: flex; justify-content: space-between; font-size: 11px; color: var(--muted); margin-bottom: 4px; }
.bar-track { height: 8px; background: #0f172a; border-radius: 999px; overflow: hidden; border: 1px solid #233048; }
.bar-fill { height: 100%; width: 0%; background: var(--accent); border-radius: 999px; transition: width 0.12s linear, background 0.2s; }
.led { width: 14px; height: 14px; border-radius: 50%; background: var(--accent); box-shadow: 0 0 10px var(--accent); flex-shrink: 0; }
.dial-svg { width: 58px; height: 40px; flex-shrink: 0; }
.section-lbl { font-size: 10px; font-weight: 700; color: var(--muted); text-transform: uppercase; letter-spacing: 0.07em; margin: 8px 0 4px; }
.attr-row {
  display: flex; align-items: center; justify-content: space-between; gap: 8px;
  font-size: 12px; padding: 3px 0; border-bottom: 1px dashed rgba(148,163,184,0.12);
}
.attr-row:last-child { border-bottom: none; }
.attr-name { color: #cbd5e1; font-family: ui-monospace, SFMono-Regular, monospace; font-size: 11px; }
.attr-val { display: flex; align-items: center; gap: 4px; font-family: ui-monospace, SFMono-Regular, monospace; font-size: 11px; }
.attr-val input {
  width: 78px; background: #0f172a; color: var(--fg); border: 1px solid var(--border);
  border-radius: 5px; padding: 2px 5px; font-size: 11px; font-family: inherit; text-align: right;
}
.attr-unit { color: var(--muted); min-width: 24px; }
.btn-row { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 5px; }
.btn-row button { padding: 4px 8px; font-size: 11px; }
.calc-out { font-size: 11px; color: #7dd3fc; font-family: ui-monospace, monospace; margin-top: 4px; min-height: 15px; }
.css-drawer {
  margin: 0 20px 24px; border: 1px solid var(--border); border-radius: 12px;
  background: var(--panel); overflow: hidden;
}
.css-drawer.hidden { display: none; }
.css-head { display: flex; align-items: center; justify-content: space-between; padding: 10px 14px; border-bottom: 1px solid var(--border); font-size: 12px; font-weight: 700; }
#css-editor {
  width: 100%; min-height: 170px; background: #090e1a; color: #cbd5e1; border: none;
  padding: 12px 14px; font-family: ui-monospace, SFMono-Regular, monospace; font-size: 12px; resize: vertical;
}
#css-status { font-size: 11px; padding: 6px 14px 10px; color: var(--muted); }
</style>
</head>
<body>
<header>
  <div class="title-group">
    <h1 id="page-title">__TITLE__</h1>
    <div class="meta" id="page-meta">Loading deterministic WASM module…</div>
  </div>
  <div class="controls">
    <button id="btn-run" class="primary">Run</button>
    <button id="btn-step">Step</button>
    <button id="btn-reset">Reset</button>
    <button id="btn-css">CSS Sheet</button>
    <span id="runtime-pill" class="pill info">WASM</span>
  </div>
</header>
<div class="reqs-bar" id="reqs-bar"></div>
<div class="workspace" id="workspace">
  <svg id="wires"></svg>
  <div class="canvas" id="canvas"></div>
</div>
<div class="css-drawer hidden" id="css-drawer">
  <div class="css-head">
    <span>Graphical CSS Style Sheet (Live Safe Rules — No Arbitrary JS)</span>
    <button id="btn-apply-css" class="primary">Apply Styles</button>
  </div>
  <textarea id="css-editor" spellcheck="false"></textarea>
  <div id="css-status">Edit rules like <code>part Heater[state="Overtemp"] { --accent: #ef4444; }</code> or <code>part Heater[data.temp > 340] { --glow: rgba(239,68,68,0.4); }</code>.</div>
</div>

<script>
const PAYLOAD = __PAYLOAD__;
const SCENE = PAYLOAD.scene;
let RULES = PAYLOAD.rules || [];
let ex = null, f64 = null, i32 = null, running = false, timer = null, stepCount = 0;

function decodeB64(b64) {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

// Zero-eval WebAssembly 1.0 MVP bytecode VM fallback (handles CSP iframes without 'wasm-unsafe-eval').
function instantiateWasmVm(bytes) {
  const readUleb = (st) => {
    let res = 0, shift = 0;
    while (true) {
      const b = bytes[st.pos++];
      res |= (b & 0x7f) << shift;
      if ((b & 0x80) === 0) break;
      shift += 7;
    }
    return res >>> 0;
  };
  const readSleb = (st) => {
    let res = 0, shift = 0, b = 0;
    do { b = bytes[st.pos++]; res |= (b & 0x7f) << shift; shift += 7; } while (b & 0x80);
    if (shift < 32 && (b & 0x40)) res |= -(1 << shift);
    return res | 0;
  };
  const dvIn = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const types = [], funcTypeIdx = [], exportList = [], funcs = [];
  let memoryPages = 1;
  const st = { pos: 8 };
  while (st.pos < bytes.length) {
    const id = bytes[st.pos++], size = readUleb(st), secEnd = st.pos + size;
    if (id === 1) {
      const n = readUleb(st);
      for (let i = 0; i < n; i++) {
        st.pos++;
        const pc = readUleb(st); st.pos += pc;
        const rc = readUleb(st); st.pos += rc;
        types.push({ params: pc, results: rc });
      }
    } else if (id === 3) {
      const n = readUleb(st);
      for (let i = 0; i < n; i++) funcTypeIdx.push(readUleb(st));
    } else if (id === 5) {
      const n = readUleb(st);
      if (n > 0) { const fl = bytes[st.pos++]; memoryPages = readUleb(st); if (fl & 1) readUleb(st); }
    } else if (id === 7) {
      const n = readUleb(st);
      for (let i = 0; i < n; i++) {
        const nl = readUleb(st);
        const name = new TextDecoder().decode(bytes.subarray(st.pos, st.pos + nl));
        st.pos += nl;
        exportList.push({ name, kind: bytes[st.pos++], index: readUleb(st) });
      }
    } else if (id === 10) {
      const n = readUleb(st);
      for (let i = 0; i < n; i++) {
        const bodySize = readUleb(st), bodyEnd = st.pos + bodySize;
        const lg = readUleb(st);
        let localCount = 0;
        for (let g = 0; g < lg; g++) { localCount += readUleb(st); st.pos++; }
        const instrs = [], open = [];
        while (st.pos < bodyEnd) {
          const op = bytes[st.pos++], idx = instrs.length;
          if (op === 0x02 || op === 0x03 || op === 0x04) {
            st.pos++; instrs.push({ op, a: 0, end: -1, elseIdx: -1 }); open.push(idx);
          } else if (op === 0x05) {
            instrs[open[open.length - 1]].elseIdx = idx; instrs.push({ op, a: 0, end: -1, elseIdx: -1 });
          } else if (op === 0x0b) {
            if (open.length) {
              const oi = open.pop();
              instrs[oi].end = idx;
              if (instrs[oi].elseIdx >= 0) instrs[instrs[oi].elseIdx].end = idx;
            }
            instrs.push({ op, a: 0, end: idx, elseIdx: -1 });
          } else if (op === 0x0c || op === 0x0d || op === 0x10 || op === 0x20 || op === 0x21 || op === 0x22) {
            instrs.push({ op, a: readUleb(st) });
          } else if (op === 0x28 || op === 0x2b || op === 0x36 || op === 0x39) {
            readUleb(st); instrs.push({ op, a: readUleb(st) });
          } else if (op === 0x41) {
            instrs.push({ op, a: readSleb(st) });
          } else if (op === 0x44) {
            const v = dvIn.getFloat64(st.pos, true); st.pos += 8; instrs.push({ op, a: v });
          } else if (
            op === 0x0f || op === 0x1a || op === 0x1b ||
            (op >= 0x45 && op <= 0x48) || op === 0x4a || op === 0x4c || op === 0x4e ||
            (op >= 0x61 && op <= 0x66) || (op >= 0x6a && op <= 0x6d) || op === 0x6f ||
            op === 0x71 || op === 0x72 ||
            (op >= 0x99 && op <= 0xa6) || op === 0xaa || op === 0xb7
          ) {
            instrs.push({ op, a: 0 });
          } else {
            throw new Error("Unsupported WASM opcode 0x" + op.toString(16));
          }
        }
        const sig = types[funcTypeIdx[i]];
        funcs.push({ params: sig.params, results: sig.results, localCount, instrs });
        st.pos = bodyEnd;
      }
    }
    st.pos = secEnd;
  }
  const buffer = new ArrayBuffer(memoryPages * 65536);
  const dv = new DataView(buffer);
  function callFunc(fIdx, args) {
    const fn = funcs[fIdx];
    const locals = new Array(fn.params + fn.localCount).fill(0);
    for (let i = 0; i < fn.params; i++) locals[i] = args[i] || 0;
    const stack = [], ctrl = [{ kind: 0, start: 0, end: fn.instrs.length - 1 }], instrs = fn.instrs;
    let pc = 0;
    while (pc < instrs.length) {
      const ins = instrs[pc++];
      switch (ins.op) {
        case 0x02: ctrl.push({ kind: 2, start: pc - 1, end: ins.end }); break;
        case 0x03: ctrl.push({ kind: 3, start: pc - 1, end: ins.end }); break;
        case 0x04:
          if (stack.pop()) ctrl.push({ kind: 4, start: pc - 1, end: ins.end });
          else if (ins.elseIdx >= 0) { ctrl.push({ kind: 5, start: ins.elseIdx, end: ins.end }); pc = ins.elseIdx + 1; }
          else pc = ins.end + 1;
          break;
        case 0x05: pc = ctrl.pop().end + 1; break;
        case 0x0b: ctrl.pop(); if (!ctrl.length) return fn.results ? stack.pop() : undefined; break;
        case 0x0c: {
          const ti = ctrl.length - 1 - ins.a;
          if (ti <= 0) return fn.results ? stack.pop() : undefined;
          const f = ctrl[ti]; ctrl.length = ti; pc = f.kind === 3 ? f.start : f.end + 1; break;
        }
        case 0x0d:
          if (stack.pop()) {
            const ti = ctrl.length - 1 - ins.a;
            if (ti <= 0) return fn.results ? stack.pop() : undefined;
            const f = ctrl[ti]; ctrl.length = ti; pc = f.kind === 3 ? f.start : f.end + 1;
          }
          break;
        case 0x0f: return fn.results ? stack.pop() : undefined;
        case 0x10: {
          const cal = funcs[ins.a], ca = new Array(cal.params);
          for (let i = cal.params - 1; i >= 0; i--) ca[i] = stack.pop();
          const ret = callFunc(ins.a, ca);
          if (cal.results) stack.push(ret);
          break;
        }
        case 0x1a: stack.pop(); break;
        case 0x1b: { const c = stack.pop(), b = stack.pop(), a = stack.pop(); stack.push(c ? a : b); break; }
        case 0x20: stack.push(locals[ins.a]); break;
        case 0x21: locals[ins.a] = stack.pop(); break;
        case 0x22: { const v = stack[stack.length - 1]; locals[ins.a] = v; break; }
        case 0x28: stack.push(dv.getInt32((stack.pop() + ins.a) >>> 0, true)); break;
        case 0x2b: stack.push(dv.getFloat64((stack.pop() + ins.a) >>> 0, true)); break;
        case 0x36: { const v = stack.pop(); dv.setInt32((stack.pop() + ins.a) >>> 0, v | 0, true); break; }
        case 0x39: { const v = stack.pop(); dv.setFloat64((stack.pop() + ins.a) >>> 0, v, true); break; }
        case 0x41: case 0x44: stack.push(ins.a); break;
        case 0x45: stack.push((stack.pop() | 0) === 0 ? 1 : 0); break;
        case 0x46: { const b = stack.pop(); stack.push((stack.pop() | 0) === (b | 0) ? 1 : 0); break; }
        case 0x47: { const b = stack.pop(); stack.push((stack.pop() | 0) !== (b | 0) ? 1 : 0); break; }
        case 0x48: { const b = stack.pop(); stack.push((stack.pop() | 0) < (b | 0) ? 1 : 0); break; }
        case 0x4a: { const b = stack.pop(); stack.push((stack.pop() | 0) > (b | 0) ? 1 : 0); break; }
        case 0x4c: { const b = stack.pop(); stack.push((stack.pop() | 0) <= (b | 0) ? 1 : 0); break; }
        case 0x4e: { const b = stack.pop(); stack.push((stack.pop() | 0) >= (b | 0) ? 1 : 0); break; }
        case 0x6a: { const b = stack.pop(); stack.push((stack.pop() + b) | 0); break; }
        case 0x6b: { const b = stack.pop(); stack.push((stack.pop() - b) | 0); break; }
        case 0x6c: { const b = stack.pop(); stack.push(Math.imul(stack.pop(), b)); break; }
        case 0x6d: { const b = stack.pop() | 0; stack.push(Math.trunc((stack.pop() | 0) / b) | 0); break; }
        case 0x6f: { const b = stack.pop() | 0; stack.push(((stack.pop() | 0) % b) | 0); break; }
        case 0x71: { const b = stack.pop(); stack.push((stack.pop() & b) | 0); break; }
        case 0x72: { const b = stack.pop(); stack.push((stack.pop() | b) | 0); break; }
        case 0x61: { const b = stack.pop(); stack.push(stack.pop() === b ? 1 : 0); break; }
        case 0x62: { const b = stack.pop(); stack.push(stack.pop() !== b ? 1 : 0); break; }
        case 0x63: { const b = stack.pop(); stack.push(stack.pop() < b ? 1 : 0); break; }
        case 0x64: { const b = stack.pop(); stack.push(stack.pop() > b ? 1 : 0); break; }
        case 0x65: { const b = stack.pop(); stack.push(stack.pop() <= b ? 1 : 0); break; }
        case 0x66: { const b = stack.pop(); stack.push(stack.pop() >= b ? 1 : 0); break; }
        case 0x99: stack.push(Math.abs(stack.pop())); break;
        case 0x9a: stack.push(-stack.pop()); break;
        case 0x9b: stack.push(Math.ceil(stack.pop())); break;
        case 0x9c: stack.push(Math.floor(stack.pop())); break;
        case 0x9d: stack.push(Math.trunc(stack.pop())); break;
        case 0x9e: { const x = stack.pop(); const r = Math.round(x); stack.push(Math.abs(x - r) === 0.5 && (r & 1) ? r - 1 : r); break; }
        case 0x9f: stack.push(Math.sqrt(stack.pop())); break;
        case 0xa0: { const b = stack.pop(); stack.push(stack.pop() + b); break; }
        case 0xa1: { const b = stack.pop(); stack.push(stack.pop() - b); break; }
        case 0xa2: { const b = stack.pop(); stack.push(stack.pop() * b); break; }
        case 0xa3: { const b = stack.pop(); stack.push(stack.pop() / b); break; }
        case 0xa4: { const b = stack.pop(); stack.push(Math.min(stack.pop(), b)); break; }
        case 0xa5: { const b = stack.pop(); stack.push(Math.max(stack.pop(), b)); break; }
        case 0xa6: { const b = stack.pop(), a = stack.pop(); stack.push(Math.abs(a) * (Object.is(b, -0) || b < 0 ? -1 : 1)); break; }
        case 0xaa: stack.push(Math.trunc(stack.pop()) | 0); break;
        case 0xb7: stack.push(stack.pop() | 0); break;
      }
    }
    return fn.results ? stack.pop() : undefined;
  }
  const exports = {};
  for (const e of exportList) {
    if (e.kind === 2) exports[e.name] = { buffer };
    else if (e.kind === 0) { const fi = e.index; exports[e.name] = (...a) => callFunc(fi, a); }
  }
  return { instance: { exports } };
}

function iconSvg(kind) {
  const map = {
    flame: '<path d="M12 2c2.5 3.5 5 6 5 10a5 5 0 1 1-10 0c0-2.2 1.1-4.1 2.5-5.6.2 1.8 1.2 2.9 2.2 3.1C11.2 7 11.4 4.2 12 2z" fill="currentColor"/>',
    battery: '<rect x="3" y="7" width="16" height="10" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><path d="M21 10v4" stroke="currentColor" stroke-width="2"/><rect x="5.5" y="9.5" width="8" height="5" fill="currentColor"/>',
    sensor: '<circle cx="12" cy="12" r="4" fill="currentColor"/><path d="M5 12a7 7 0 0 1 14 0M2 12a10 10 0 0 1 20 0" fill="none" stroke="currentColor" stroke-width="1.8"/>',
    network: '<rect x="3" y="8" width="18" height="8" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="7" cy="12" r="1.4" fill="currentColor"/><circle cx="12" cy="12" r="1.4" fill="currentColor"/><circle cx="17" cy="12" r="1.4" fill="currentColor"/>',
    cpu: '<rect x="6" y="6" width="12" height="12" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><rect x="9.5" y="9.5" width="5" height="5" fill="currentColor"/>',
    motor: '<circle cx="12" cy="12" r="8" fill="none" stroke="currentColor" stroke-width="2"/><path d="M12 7v5l3 3" stroke="currentColor" stroke-width="2" fill="none"/>',
    clock: '<circle cx="12" cy="12" r="8" fill="none" stroke="currentColor" stroke-width="2"/><path d="M12 7v5l3.5 2" stroke="currentColor" stroke-width="2" fill="none"/>',
  };
  return `<svg width="16" height="16" viewBox="0 0 24 24">${map[kind] || '<rect x="5" y="5" width="14" height="14" rx="3" fill="none" stroke="currentColor" stroke-width="2"/>'}</svg>`;
}

function fmtNum(v, unit) {
  if (!Number.isFinite(v)) return "—";
  if (unit === "s" && Math.abs(v) > 0 && Math.abs(v) < 0.01) return (v * 1e6).toFixed(2);
  if (Math.abs(v) >= 1000) return v.toFixed(1);
  if (Math.abs(v) >= 1) return v.toFixed(2);
  if (Math.abs(v) === 0) return "0";
  return v.toPrecision(3);
}
function fmtUnit(v, unit) {
  if (unit === "s" && Math.abs(v) > 0 && Math.abs(v) < 0.01) return "µs";
  return unit;
}

function readAttr(a) {
  return a.kind === "i32" ? i32[a.offset / 4] : f64[a.offset / 8];
}
function writeAttr(a, v) {
  if (a.kind === "i32") i32[a.offset / 4] = v | 0;
  else f64[a.offset / 8] = v;
}
function readStateMode(p) {
  if (!p.state) return null;
  const raw = p.state.kind === "f64" ? Math.round(f64[p.state.offset / 8]) : i32[p.state.offset / 4];
  for (const [name, id] of Object.entries(p.state.mode_ids || {})) {
    if (id === raw) return name;
  }
  return p.state.modes[raw] || String(raw);
}

function matchCond(cond, mode, dataMap) {
  if (!cond) return true;
  if (cond.kind === "state") return mode === cond.mode;
  if (cond.kind === "data") {
    const v = dataMap[cond.attr];
    if (v === undefined) return false;
    switch (cond.op) {
      case "lt": return v < cond.value;
      case "le": return v <= cond.value;
      case "gt": return v > cond.value;
      case "ge": return v >= cond.value;
      case "eq": return v === cond.value;
      case "ne": return v !== cond.value;
    }
  }
  return false;
}

function applyPaintCss(card, p, mode, dataMap) {
  card.style.borderColor = "";
  card.style.background = "";
  card.style.setProperty("--accent", p.display.accent);
  card.style.setProperty("--glow", "transparent");
  card.classList.remove("pulse");
  for (const r of RULES) {
    if (r.part !== p.id && r.part !== "*") continue;
    if (!matchCond(r.cond, mode, dataMap)) continue;
    for (const [k, v] of Object.entries(r.props || {})) {
      if (k === "animation" && v.toLowerCase().includes("pulse")) card.classList.add("pulse");
      else card.style.setProperty(k, v);
    }
  }
}

const cardEls = {};
function buildCards() {
  const canvas = document.getElementById("canvas");
  canvas.innerHTML = "";
  for (const p of SCENE.parts) {
    const card = document.createElement("div");
    card.className = "part-card";
    card.dataset.partId = p.id;

    let displayHtml = "";
    if (p.display.gauge === "dial") {
      displayHtml = `<svg class="dial-svg" viewBox="0 0 64 40">
        <path d="M8 34 A24 24 0 0 1 56 34" fill="none" stroke="#233048" stroke-width="6" stroke-linecap="round"/>
        <path class="dial-arc" d="M8 34 A24 24 0 0 1 56 34" fill="none" stroke="var(--accent)" stroke-width="6" stroke-linecap="round" stroke-dasharray="75.4" stroke-dashoffset="75.4"/>
      </svg>`;
    } else if (p.display.gauge === "led") {
      displayHtml = `<div class="led"></div>`;
    }
    const meterLbl = p.display.meter_attr || "status";
    let html = `
      <div class="part-head">
        <div class="part-id">
          <div class="icon-box">${iconSvg(p.display.icon)}</div>
          <div><div>${p.title}</div><div class="part-sub">${p.kind}</div></div>
        </div>
        ${p.state ? `<span class="state-badge" data-role="state">—</span>` : ""}
      </div>
      <div class="display-zone">
        ${displayHtml}
        <div class="bar-wrap">
          <div class="bar-label"><span>${meterLbl}</span><span data-role="meter-val">—</span></div>
          <div class="bar-track"><div class="bar-fill" data-role="bar-fill"></div></div>
        </div>
      </div>`;
    if (p.attrs.length) {
      html += `<div class="section-lbl">Data (WASM Memory)</div>`;
      for (const a of p.attrs) {
        const ctrl = a.writable
          ? `<input type="number" step="any" data-attr="${a.name}" value="${a.default_val}">`
          : `<span data-attr-val="${a.name}">0</span>`;
        html += `<div class="attr-row"><span class="attr-name">${a.name}</span><span class="attr-val">${ctrl}<span class="attr-unit" data-attr-unit="${a.name}">${a.unit}</span></span></div>`;
      }
    }
    if (p.actions.length || p.calcs.length) {
      html += `<div class="section-lbl">Actions & Functions</div><div class="btn-row">`;
      p.actions.forEach((act, ai) => {
        html += `<button data-act="${ai}">${act.label}</button>`;
      });
      p.calcs.forEach((c, ci) => {
        html += `<button data-calc="${ci}">ƒ ${c.label}</button>`;
      });
      html += `</div><div class="calc-out" data-role="calc-out"></div>`;
    }
    card.innerHTML = html;

    // Bind writable inputs directly to WASM memory
    card.querySelectorAll("input[data-attr]").forEach((inp) => {
      const a = p.attrs.find((x) => x.name === inp.dataset.attr);
      inp.addEventListener("change", () => {
        const v = Number(inp.value);
        if (Number.isFinite(v) && a) { writeAttr(a, v); paintAll(); }
      });
    });
    // Bind actions to WASM exports
    card.querySelectorAll("button[data-act]").forEach((btn) => {
      const act = p.actions[Number(btn.dataset.act)];
      btn.addEventListener("click", () => {
        if (!ex || !ex[act.export]) return;
        if (act.event_id != null) ex[act.export](act.event_id);
        else ex[act.export]();
        paintAll();
      });
    });
    // Bind calcs to WASM exports
    card.querySelectorAll("button[data-calc]").forEach((btn) => {
      const c = p.calcs[Number(btn.dataset.calc)];
      btn.addEventListener("click", () => {
        if (!ex || !ex[c.export]) return;
        const args = c.params.map((pn) => {
          for (const qp of SCENE.parts) {
            const hit = qp.attrs.find((x) => x.name === pn);
            if (hit) return readAttr(hit);
          }
          return 0;
        });
        const out = ex[c.export](...args);
        card.querySelector('[data-role="calc-out"]').textContent = `${c.label}(${args.map((x) => fmtNum(x, "")).join(", ")}) = ${fmtNum(out, "")}`;
      });
    });

    canvas.appendChild(card);
    cardEls[p.id] = card;
  }
}

function drawWires() {
  const ws = document.getElementById("workspace");
  const svg = document.getElementById("wires");
  const wr = ws.getBoundingClientRect();
  svg.setAttribute("viewBox", `0 0 ${wr.width} ${wr.height}`);
  let s = "";
  for (const w of SCENE.wires) {
    const aEl = cardEls[w.from], bEl = cardEls[w.to];
    if (!aEl || !bEl) continue;
    const ar = aEl.getBoundingClientRect(), br = bEl.getBoundingClientRect();
    const x1 = ar.left - wr.left + ar.width / 2, y1 = ar.top - wr.top + ar.height / 2;
    const x2 = br.left - wr.left + br.width / 2, y2 = br.top - wr.top + br.height / 2;
    const mx = (x1 + x2) / 2, my = (y1 + y2) / 2;
    s += `<line x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}" stroke="rgba(56,189,248,0.35)" stroke-width="2" stroke-dasharray="5 4"/>`;
    if (w.label) s += `<text x="${mx}" y="${my - 4}" text-anchor="middle" fill="#94a3b8" font-size="10">${w.label}</text>`;
  }
  svg.innerHTML = s;
}

function paintAll() {
  if (!ex) return;
  for (const p of SCENE.parts) {
    const card = cardEls[p.id];
    const dataMap = {};
    for (const a of p.attrs) {
      const v = readAttr(a);
      dataMap[a.name] = v;
      const inp = card.querySelector(`input[data-attr="${a.name}"]`);
      if (inp && document.activeElement !== inp) inp.value = Number(v.toPrecision(6));
      const sp = card.querySelector(`[data-attr-val="${a.name}"]`);
      if (sp) sp.textContent = fmtNum(v, a.unit);
      const u = card.querySelector(`[data-attr-unit="${a.name}"]`);
      if (u) u.textContent = fmtUnit(v, a.unit);
    }
    const mode = readStateMode(p);
    if (mode !== null) {
      card.dataset.state = mode;
      const sb = card.querySelector('[data-role="state"]');
      if (sb) sb.textContent = mode;
    }
    applyPaintCss(card, p, mode, dataMap);
    const mAttr = p.display.meter_attr;
    const mVal = mAttr != null ? dataMap[mAttr] : (mode != null ? 1 : 0);
    const mv = card.querySelector('[data-role="meter-val"]');
    if (mv) {
      const unit = mAttr ? (p.attrs.find((x) => x.name === mAttr)?.unit || "") : "";
      mv.textContent = mAttr ? `${fmtNum(mVal, unit)} ${fmtUnit(mVal, unit)}` : (mode || "—");
    }
    const lo = p.display.meter_min, hi = p.display.meter_max;
    const frac = hi > lo ? Math.max(0, Math.min(1, ((mVal ?? 0) - lo) / (hi - lo))) : 0;
    const bf = card.querySelector('[data-role="bar-fill"]');
    if (bf) bf.style.width = `${(frac * 100).toFixed(1)}%`;
    const arc = card.querySelector('.dial-arc');
    if (arc) arc.setAttribute('stroke-dashoffset', String((75.4 * (1 - frac)).toFixed(2)));
  }

  const rbar = document.getElementById("reqs-bar");
  let rhtml = "";
  for (const r of SCENE.reqs) {
    const ok = ex[r.export] ? ex[r.export]() === 1 : true;
    rhtml += `<span class="pill ${ok ? "pass" : "fail"}">${r.id}: ${ok ? "PASS" : "FAIL"}</span>`;
  }
  if (SCENE.verdict_export && ex[SCENE.verdict_export]) {
    const allOk = ex[SCENE.verdict_export]() === 1;
    rhtml = `<span class="pill ${allOk ? "pass" : "fail"}">OVERALL: ${allOk ? "PASS" : "FAIL"}</span>` + rhtml;
  }
  rbar.innerHTML = rhtml || `<span class="pill info">No requirements declared</span>`;
  drawWires();
}

function doStep() {
  if (!ex || !SCENE.step_export || !ex[SCENE.step_export]) return;
  if (SCENE.kind === "network") ex[SCENE.step_export]();
  else ex[SCENE.step_export](0.05);
  stepCount++;
  paintAll();
}

// Safe client-side CSS parser mirroring css.rs rules for live editing.
function parseClientCss(src) {
  const clean = src.replace(/\/\*[\s\S]*?\*\//g, "");
  const out = [];
  const re = /([^{}]+)\{([^{}]*)\}/g;
  let m;
  while ((m = re.exec(clean))) {
    const sel = m[1].trim().replace(/^part\s+/, "").trim();
    const body = m[2].trim();
    const lb = sel.indexOf("[");
    let part = sel, cond = null;
    if (lb >= 0) {
      const rb = sel.indexOf("]", lb);
      if (rb < 0) throw new Error("Unclosed '[' in selector: " + sel);
      part = sel.slice(0, lb).trim();
      const inner = sel.slice(lb + 1, rb).trim();
      if (inner.startsWith("state")) {
        const mode = inner.replace(/^state\s*={1,2}\s*/, "").replace(/^['"]|['"]$/g, "");
        cond = { kind: "state", mode };
      } else if (inner.startsWith("data.")) {
        const dm = inner.slice(5).match(/^(\w+)\s*(<=|>=|==|!=|<|>|=)\s*([-+]?\d*\.?\d+(?:[eE][-+]?\d+)?)$/);
        if (!dm) throw new Error("Invalid data selector: " + inner);
        const opMap = { "<": "lt", "<=": "le", ">": "gt", ">=": "ge", "==": "eq", "=": "eq", "!=": "ne" };
        cond = { kind: "data", attr: dm[1], op: opMap[dm[2]], value: Number(dm[3]) };
      } else {
        throw new Error("Unsupported selector condition: " + inner);
      }
    }
    const props = {};
    for (const d of body.split(";")) {
      const t = d.trim();
      if (!t) continue;
      const idx = t.indexOf(":");
      if (idx < 0) throw new Error("Invalid declaration: " + t);
      const k = t.slice(0, idx).trim(), v = t.slice(idx + 1).trim();
      const lo = v.toLowerCase();
      if (!/^[a-zA-Z0-9_-]+$/.test(k)) throw new Error("Unsafe property: " + k);
      if (lo.includes("javascript:") || lo.includes("<script") || lo.includes("expression(") || lo.includes("@import") || (lo.includes("url(") && !lo.includes("url(#"))) {
        throw new Error("Unsafe CSS value rejected for " + k);
      }
      props[k] = v;
    }
    if (Object.keys(props).length) out.push({ part, cond, props });
  }
  return out;
}

(async () => {
  const bytes = decodeB64(SCENE.wasm_base64);
  let instance, fallback = false;
  try {
    ({ instance } = await WebAssembly.instantiate(bytes));
  } catch (_) {
    fallback = true;
    ({ instance } = instantiateWasmVm(bytes));
  }
  ex = instance.exports;
  f64 = new Float64Array(ex.memory.buffer);
  i32 = new Int32Array(ex.memory.buffer);
  if (SCENE.has_init && ex.init_defaults) ex.init_defaults();
  else if (SCENE.has_init && ex.init) ex.init();

  document.getElementById("runtime-pill").textContent = fallback ? "WASM VM (CSP-safe)" : "Native WASM";
  document.getElementById("page-meta").textContent = `${SCENE.parts.length} self-painting parts · ${SCENE.wires.length} wires · ${SCENE.wasm_bytes} B .wasm`;
  document.getElementById("css-editor").value = PAYLOAD.cssText || "";

  buildCards();
  paintAll();
  window.addEventListener("resize", drawWires);

  document.getElementById("btn-step").addEventListener("click", doStep);
  document.getElementById("btn-reset").addEventListener("click", () => {
    running = false;
    if (timer) { clearInterval(timer); timer = null; }
    document.getElementById("btn-run").textContent = "Run";
    document.getElementById("btn-run").classList.remove("active");
    if (ex.init_defaults) ex.init_defaults(); else if (ex.init) ex.init();
    stepCount = 0;
    paintAll();
  });
  document.getElementById("btn-run").addEventListener("click", (e) => {
    running = !running;
    e.target.textContent = running ? "Pause" : "Run";
    e.target.classList.toggle("active", running);
    if (running) timer = setInterval(doStep, SCENE.kind === "network" ? 350 : 80);
    else if (timer) { clearInterval(timer); timer = null; }
  });
  document.getElementById("btn-css").addEventListener("click", () => {
    document.getElementById("css-drawer").classList.toggle("hidden");
  });
  document.getElementById("btn-apply-css").addEventListener("click", () => {
    try {
      RULES = parseClientCss(document.getElementById("css-editor").value);
      document.getElementById("css-status").textContent = `Applied ${RULES.length} safe CSS rule(s).`;
      paintAll();
    } catch (err) {
      document.getElementById("css-status").textContent = `Error: ${err.message}`;
    }
  });
})();
</script>
</body>
</html>
"##;
