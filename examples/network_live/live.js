// Runs the compiled-in model in a worker and feeds the net-view page bucket by bucket.
// `scripts/build-network-live.py` puts this into the page with the module and settings filled in.
(() => {
  "use strict";
  const WASM = "__NETWORK_LIVE_WASM_BASE64__";
  // The page's address keeps the model and the edits: #board=1&scenario=[...]
  const hash = new URLSearchParams(location.hash.slice(1));
  const BOARD = Number(hash.get("board") ?? 0);
  const BUCKETS = __BUCKETS__;
  const rolling = document.documentElement.dataset.runMode === "rolling";
  const scenario = document.documentElement.hasAttribute("data-scenario-editor");
  let edits = [];
  if (scenario && hash.has("scenario")) {
    try {
      const parsed = JSON.parse(hash.get("scenario"));
      if (Array.isArray(parsed)) edits = parsed;
    } catch {
      // An invalid location fragment leaves the compiled model at its defaults.
    }
  }
  const adjustableLoad = rolling && document.documentElement.hasAttribute("data-multicast-load");

  const workerCode = `
let api, paused = false, speed = 0, dtS = 0, t0 = 0, simAt = 0, chunk = 2, timer, complete = false, awaitingDraw = false;
const text = () => new TextDecoder().decode(new Uint8Array(api.memory.buffer, api.output_ptr(), api.output_len()));
function call(status) { const out = text(); if (status === 1) throw new Error(out); return out; }
function schedule(ms = 0) { clearTimeout(timer); timer = setTimeout(loop, ms); }
function finish() {
  if (complete) return;
  complete = true;
  clearTimeout(timer);
  postMessage({ summary: JSON.parse(call(api.live_finish())) });
}
function loop() {
  if (paused || complete || awaitingDraw) return;
  try {
    const due = speed > 0 ? t0 + (simAt + dtS) / speed * 1000 - performance.now() : 0;
    if (due > 0) { schedule(Math.min(due, 100)); return; }
    const started = performance.now();
    const count = speed > 0 ? Math.min(chunk, Math.max(1, Math.floor((started - t0) / 1000 * speed / dtS) - Math.round(simAt / dtS))) : chunk;
    const status = api.live_step(count);
    const rows = JSON.parse(call(status));
    simAt += rows.length * dtS;
    awaitingDraw = true;
    postMessage({ rows, now: simAt });
    const took = performance.now() - started;
    chunk = Math.max(1, Math.min(200, Math.round(chunk * (took > 0 ? 40 / took : 2))));
    if (status === 2) finish();
  } catch (error) {
    complete = true;
    postMessage({ error: String(error.message || error) });
  }
}
onmessage = async ({ data }) => {
  try {
    if (data.wasm) {
      const bytes = Uint8Array.from(atob(data.wasm), c => c.charCodeAt(0));
      api = (await WebAssembly.instantiate(bytes)).instance.exports;
      if (api.live_select_model(data.board) !== 0) throw new Error(text());
      for (const { port, peer, bps, delay } of data.edits ?? []) {
        api.live_add_scenario_edit(port, peer ?? 0xffffffff, bps ?? 0, delay ?? -1);
      }
    }
    if (data.exportModel) {
      postMessage({ model: call(api.live_export_model()) });
    } else if (data.capture) {
      const { id, first, second, start, end } = data.capture;
      try {
        for (const { at, target, multiplier } of data.loadChanges || []) api.live_capture_load(at, target, multiplier);
        call(api.live_capture(first, second, start, end));
        const pcap = new Uint8Array(api.memory.buffer, api.capture_ptr(), api.capture_len()).slice();
        api.capture_release();
        postMessage({ capture: { id, pcap } }, [pcap.buffer]);
      } catch (error) {
        postMessage({ capture: { id, error: String(error.message || error) } });
      }
    } else if (data.wasm) {
      speed = data.rolling ? 1 : 0;
      const init = JSON.parse(call(data.rolling ? api.live_init_rolling(data.buckets) : api.live_init(data.buckets)));
      dtS = init.bundle.dt_s;
      postMessage({ init });
      t0 = performance.now();
      schedule();
    } else if (data.drew) {
      awaitingDraw = false;
      if (!complete && !paused) schedule();
    } else if (data.stop) {
      finish();
    } else if ("multicastLoad" in data) {
      postMessage({ loadApplied: JSON.parse(call(api.live_set_multicast_load(data.multicastLoad.target, data.multicastLoad.multiplier))) });
    } else if ("speed" in data || "paused" in data) {
      if ("paused" in data) {
        paused = data.paused;
        postMessage({ paused, now: simAt });
      }
      if ("speed" in data) speed = data.speed;
      clearTimeout(timer);
      if (!paused) {
        t0 = performance.now() - (speed > 0 ? simAt / speed * 1000 : 0);
        schedule();
      }
    }
  } catch (error) { postMessage({ error: String(error.message || error) }); }
};`;

  const bar = document.createElement("div");
  bar.className = "controls";
  bar.setAttribute("aria-label", "Live simulation");
  bar.innerHTML =
    `<button id="live-pause" aria-label="Pause the simulation" disabled>Pause sim</button>` +
    (rolling ? `<button id="live-stop" disabled>Stop &amp; summarize</button>` : "") +
    `<label class="sub">Simulation speed <select id="live-speed" aria-label="Simulation speed">` +
    `<option value="0">As fast as possible</option><option value="1">Real time</option>` +
    `<option value="0.1">0.1× real time</option><option value="0.01">0.01× real time</option></select></label>` +
    (adjustableLoad ? `<label class="sub">Load target <select id="live-load-target" disabled>
      <option value="">Choose a source</option>
    </select></label><label class="sub">Offered load <select id="live-multicast-load" disabled>
      <option value="" hidden>Mixed</option>${
      [1, 1.25, 1.5, 2, 4, 8, 16, 32].map(n => `<option value="${n}">${n}×</option>`).join("")
    }</select></label><span class="sub" id="live-load-status" role="status"></span>` : "") +
    `<span class="sub" id="live-status" role="status">loading the model…</span>`;
  const root = document.getElementById("root");
  root.insertBefore(bar, root.children[1]);
  const status = document.getElementById("live-status");
  const pauseBtn = document.getElementById("live-pause");
  const stopBtn = document.getElementById("live-stop");
  const speed = document.getElementById("live-speed");
  const load = document.getElementById("live-multicast-load");
  const target = document.getElementById("live-load-target");
  const allSources = 0xffffffff;
  const sourceLoads = new Map();
  const sourceDetails = new Map();
  let loadPending = false;
  const loadStatus = document.getElementById("live-load-status");
  const loadChanges = [];
  speed.value = rolling ? "1" : "0";
  speed.disabled = true;
  const createWorker = () => {
    const url = URL.createObjectURL(new Blob([workerCode], { type: "text/javascript" }));
    const w = new Worker(url);
    URL.revokeObjectURL(url);
    return w;
  };
  const worker = createWorker();
  let captureWorker;
  let view = null, pending = [], paused = false, done = false, disposed = false;
  let startedAt = performance.now();
  let drawing = 0;
  function flush() {
    drawing = 0;
    if (pending.length && view) {
      view.append(pending);
      pending = [];
      if (!done) worker.postMessage({ drew: true });
    }
  }
  window.addEventListener("network-capture-request", ({ detail }) => {
    if (disposed) return;
    captureWorker?.terminate();
    const capture = createWorker();
    captureWorker = capture;
    function reply(result) {
      capture.terminate();
      if (captureWorker === capture) captureWorker = null;
      window.dispatchEvent(new CustomEvent("network-capture-result", { detail: result }));
    }
    capture.onmessage = ({ data }) => reply(data.capture || { id: detail.id, error: data.error });
    capture.onerror = e => reply({ id: detail.id, error: e.message || "The capture worker did not start" });
    capture.postMessage({ wasm: WASM, board: BOARD, capture: detail, loadChanges, edits });
  });
  if (scenario) {
    const exportButton = document.getElementById("export-model");
    window.addEventListener("network-edit", ({ detail }) => {
      if (detail === null) hash.delete("scenario");
      else hash.set("scenario", JSON.stringify([...edits, detail]));
      const url = new URL(location.href);
      url.hash = hash.toString();
      history.replaceState(null, "", url);
      location.reload();
    });
    exportButton.onclick = () => {
      exportButton.disabled = true;
      const exporter = createWorker();
      function complete(message) {
        exporter.terminate();
        exportButton.disabled = false;
        window.dispatchEvent(new CustomEvent("network-model-export", { detail: message }));
      }
      exporter.onmessage = ({ data }) => complete(data);
      exporter.onerror = e => complete({ error: e.message });
      exporter.postMessage({ wasm: WASM, board: BOARD, edits, exportModel: true });
    };
  }
  function syncLoadControl() {
    const selected = target.value;
    const source = sourceDetails.get(Number(selected));
    const values = new Set(sourceLoads.values());
    const current = selected === String(allSources)
      ? (values.size === 1 ? values.values().next().value : "")
      : sourceLoads.get(Number(selected));
    load.value = selected ? String(current ?? "") : "1";
    target.disabled = done || loadPending;
    load.disabled = done || loadPending || !selected;
    if (!selected) {
      loadStatus.textContent = "Choose a multicast source here or click it in the topology.";
    } else if (selected === String(allSources)) {
      loadStatus.textContent = current === "" ? "The sources have different loads." : `All multicast sources · ${current}×`;
    } else if (source) {
      const rate = (source[2] * current / 1e6).toLocaleString(undefined, { maximumFractionDigits: 1 });
      loadStatus.textContent = `${source[1].replaceAll("_", " ")} · ${current}× · ${rate} Mb/s offered payload`;
    }
  }

  function stop(message) {
    done = true;
    worker.terminate();
    pauseBtn.disabled = speed.disabled = true;
    if (stopBtn) stopBtn.disabled = true;
    if (load) target.disabled = load.disabled = true;
    status.textContent = message;
    if (rolling) {
      const restart = document.createElement("button");
      restart.textContent = "Restart from 0";
      restart.onclick = () => location.reload();
      bar.append(restart);
    }
  }
  worker.onmessage = ({ data }) => {
    if (disposed) return;
    if (data.error) {
      stop("error: " + data.error);
      if (!view && edits.length) { // the edits may be the reason, and the port panel never opened
        const undo = document.createElement("button");
        undo.textContent = "Undo all edits";
        undo.onclick = () => window.dispatchEvent(new CustomEvent("network-edit", { detail: null }));
        bar.append(undo);
      }
      return;
    }
    if (data.init) {
      if (load) {
        data.init.bundle.load_sources = data.init.load_sources;
        target.add(new Option("All multicast sources", allSources));
        for (const source of data.init.load_sources) {
          sourceDetails.set(source[0], source);
          sourceLoads.set(source[0], 1);
          target.add(new Option(source[1].replaceAll("_", " "), source[0]));
        }
        syncLoadControl();
        if (!sourceDetails.size) target.parentElement.hidden = load.parentElement.hidden = loadStatus.hidden = true;
      }
      data.init.bundle.scenario_edits = edits;
      view = window.netView(data.init.bundle);
      pauseBtn.disabled = speed.disabled = false;
      if (document.hidden) worker.postMessage({ paused: true });
      status.textContent = "running";
      status.title = (data.init.warnings || []).join("\n");
    }
    if (data.loadApplied && load && !done) {
      const change = data.loadApplied;
      loadChanges.push(change);
      const nodes = change.target === allSources ? sourceLoads.keys() : [change.target];
      for (const node of nodes) sourceLoads.set(node, change.multiplier);
      loadPending = false;
      syncLoadControl();
      view.showSourceLoads?.(sourceLoads, change);
    }
    if (data.paused && !done) status.textContent = `paused · ${data.now.toFixed(2)} s simulated`;
    if (data.rows) {
      pending.push(...data.rows);
      if (!drawing) drawing = requestAnimationFrame(flush);
      if (stopBtn) stopBtn.disabled = false;
      status.textContent = rolling ? `running · ${data.now.toFixed(2)} s simulated`
        : `running · ${view.filled() + pending.length} of ${BUCKETS} buckets`;
    }
    if (data.summary) {
      if (pending.length) { view.append(pending); pending = []; }
      view.finish(data.summary);
      const failed = (data.summary.requirements || []).filter(r => !r.pass).length;
      stop(`complete in ${((performance.now() - startedAt) / 1000).toFixed(1)} s wall time · ` +
        `${data.summary.events} events · ${failed ? failed + " requirement(s) failed" : "all requirements pass"}`);
    }
  };
  worker.onerror = e => stop("error: " + (e.message || "the simulation worker did not start"));
  pauseBtn.onclick = () => {
    paused = !paused;
    worker.postMessage({ paused: paused || document.hidden });
    pauseBtn.textContent = paused ? "Resume sim" : "Pause sim";
  };
  if (stopBtn) stopBtn.onclick = () => worker.postMessage({ stop: true });
  speed.onchange = () => worker.postMessage({ speed: Number(speed.value) });
  if (load) {
    target.onchange = syncLoadControl;
    function selectLoadTarget({ detail }) {
      if (!done && !loadPending && sourceDetails.has(detail)) {
        target.value = String(detail);
        syncLoadControl();
      }
    }
    window.addEventListener("network-selection", selectLoadTarget);
    window.addEventListener("network-load-target", selectLoadTarget);
    load.onchange = () => {
      const change = { target: Number(target.value), multiplier: Number(load.value) };
      loadPending = true;
      target.disabled = load.disabled = true;
      loadStatus.textContent = "Applying load…";
      worker.postMessage({ multicastLoad: change });
    };
  }
  document.addEventListener("visibilitychange", () => {
    if (view && !done && !disposed) worker.postMessage({ paused: paused || document.hidden });
  });
  window.addEventListener("pagehide", () => {
    disposed = true;
    worker.terminate();
    captureWorker?.terminate();
    cancelAnimationFrame(drawing);
  });
  window.addEventListener("pageshow", e => { if (e.persisted && disposed) location.reload(); });
  worker.postMessage({ wasm: WASM, board: BOARD, buckets: BUCKETS, rolling, edits });
})();
