// Runs the compiled-in model in a worker and feeds the net-view page bucket by bucket.
// `scripts/build-network-live.py` puts this into the page with the module and settings filled in.
(() => {
  "use strict";
  const WASM = "__NETWORK_LIVE_WASM_BASE64__";
  const BUCKETS = __BUCKETS__;

  const workerCode = `
let api, paused = false, speed = 0, dtS = 0, t0 = 0, simAt = 0, chunk = 2;
const text = () => new TextDecoder().decode(new Uint8Array(api.memory.buffer, api.output_ptr(), api.output_len()));
function call(status) { const out = text(); if (status === 1) throw new Error(out); return out; }
function loop() {
  if (paused) return;
  // Real-time pacing: wait until the wall clock has caught up with the run.
  if (speed > 0) {
    const due = t0 + (simAt / speed) * 1000 - performance.now();
    if (due > 0) { setTimeout(loop, Math.min(due, 100)); return; }
  }
  const started = performance.now();
  const status = api.live_step(chunk);
  const rows = JSON.parse(call(status));
  simAt += rows.length * dtS;
  postMessage({ rows });
  // Aim for about 40 ms of work per message, so the page stays smooth.
  const took = performance.now() - started;
  chunk = Math.max(1, Math.min(200, Math.round(chunk * (took > 0 ? 40 / took : 2))));
  if (speed > 0) chunk = Math.max(1, Math.min(chunk, Math.ceil(0.05 * speed / dtS)));
  if (status === 2) { postMessage({ summary: JSON.parse(call(api.live_finish())) }); return; }
  setTimeout(loop, 0);
}
onmessage = async ({ data }) => {
  try {
    if (data.wasm) {
      const bytes = Uint8Array.from(atob(data.wasm), (c) => c.charCodeAt(0));
      api = (await WebAssembly.instantiate(bytes)).instance.exports;
      const init = JSON.parse(call(api.live_init(data.buckets)));
      dtS = init.bundle.dt_s;
      postMessage({ init });
      t0 = performance.now(); loop();
    } else if ("speed" in data) {
      speed = data.speed; t0 = performance.now() - (speed > 0 ? (simAt / speed) * 1000 : 0);
    } else if ("paused" in data) {
      paused = data.paused;
      if (!paused) { t0 = performance.now() - (speed > 0 ? (simAt / speed) * 1000 : 0); loop(); }
    }
  } catch (e) { postMessage({ error: String(e && e.message || e) }); }
};`;

  // Controls above the viewer.
  const bar = document.createElement("div");
  bar.className = "controls";
  bar.setAttribute("aria-label", "Live simulation");
  bar.innerHTML =
    `<button id="live-pause" aria-label="Pause the simulation">&#10074;&#10074; Pause sim</button>` +
    `<label class="sub">speed <select id="live-speed" aria-label="Simulation speed">` +
    `<option value="0">as fast as possible</option><option value="1">real time</option>` +
    `<option value="0.1">0.1× real time</option><option value="0.01">0.01× real time</option></select></label>` +
    `<span class="sub" id="live-status" role="status">loading the model…</span>`;
  const root = document.getElementById("root");
  root.insertBefore(bar, root.children[1]);
  const status = document.getElementById("live-status");
  const pauseBtn = document.getElementById("live-pause");

  const url = URL.createObjectURL(new Blob([workerCode], { type: "text/javascript" }));
  const worker = new Worker(url);
  URL.revokeObjectURL(url);
  let view = null, pending = [], paused = false, done = false, startedAt = performance.now();
  // Draw at most once per frame, with every row that came in since the last one.
  function flush() {
    if (pending.length && view) { view.append(pending); pending = []; }
    if (!done) requestAnimationFrame(flush);
  }
  worker.onmessage = ({ data }) => {
    if (data.error) { status.textContent = "error: " + data.error; done = true; return; }
    if (data.init) {
      view = window.netView(data.init.bundle);
      const w = data.init.warnings || [];
      status.textContent = w.length ? `running · ${w.length} model warning(s): ${w.join("; ")}` : "running";
      requestAnimationFrame(flush);
    }
    if (data.rows) {
      pending.push(...data.rows);
      if (view) {
        const n = view.filled() + pending.length;
        status.textContent = `running · ${n} of ${BUCKETS} buckets · ${((performance.now() - startedAt) / 1000).toFixed(1)} s wall time`;
      }
    }
    if (data.summary) {
      if (pending.length) { view.append(pending); pending = []; }
      view.finish(data.summary);
      done = true;
      pauseBtn.disabled = true;
      const failed = (data.summary.requirements || []).filter((r) => !r.pass).length;
      status.textContent = `complete in ${((performance.now() - startedAt) / 1000).toFixed(1)} s wall time · ` +
        `${data.summary.events} events · ${failed ? failed + " requirement(s) failed" : "all requirements pass"}`;
    }
  };
  worker.onerror = (e) => { status.textContent = "error: " + (e.message || "the simulation worker did not start"); };
  pauseBtn.addEventListener("click", () => {
    paused = !paused;
    worker.postMessage({ paused });
    pauseBtn.innerHTML = paused ? "&#9654; Resume sim" : "&#10074;&#10074; Pause sim";
  });
  document.getElementById("live-speed").addEventListener("change", (e) => worker.postMessage({ speed: Number(e.target.value) }));
  worker.postMessage({ wasm: WASM, buckets: BUCKETS });
})();
