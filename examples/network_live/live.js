// Runs the compiled-in model in a worker and feeds the net-view page bucket by bucket.
// `scripts/build-network-live.py` puts this into the page with the module and settings filled in.
(() => {
  "use strict";
  const WASM = "__NETWORK_LIVE_WASM_BASE64__";
  // The page's address keeps the model and the edits: #board=1&scenario=[...]
  const hash = new URLSearchParams(location.hash.slice(1));
  const query = new URLSearchParams(location.search);
  const BOARD = Number(hash.get("board") ?? query.get("board") ?? 0);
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

  function parseFeedMaps(rawList) {
    const ports = [];
    for (const raw of rawList) {
      for (const entry of raw.split(",").map(s => s.trim()).filter(Boolean)) {
        const eq = entry.indexOf("=");
        if (eq <= 0) continue;
        const if_name = entry.slice(0, eq).trim();
        const parts = entry.slice(eq + 1).split(":");
        const np = parts[0].split(".");
        if (np.length !== 2) continue;
        const mode = (parts[1] || "replace").toLowerCase();
        const ptp = (parts[2] || "channel").toLowerCase();
        ports.push({
          if_name,
          node: np[0].trim(),
          port: np[1].trim(),
          mode: mode === "overlay" ? "overlay" : "replace",
          ptp: ptp === "passthrough" || ptp === "pass_as_data" ? "pass_as_data" : ptp === "drop" || ptp === "ignore" ? "ignore" : "channel",
          default_pcp: 0,
          rewrite: null,
        });
      }
    }
    return ports;
  }

  const wsUrl = query.get("ws") || hash.get("ws") || "";
  const controlUrl = query.get("control") || hash.get("control") || "";
  const feedToken = query.get("token") || hash.get("token") || "";
  const feedScale = Number(query.get("feed_scale") || hash.get("feed_scale") || 1) || 1;
  const feedMaps = parseFeedMaps([...query.getAll("feed_map"), ...hash.getAll("feed_map")]);
  const withToken = url => {
    if (!url || !feedToken) return url;
    const u = new URL(url, location.href);
    if (!u.searchParams.has("token")) u.searchParams.set("token", feedToken);
    return u.toString();
  };

  const workerCode = `
let api, paused = false, speed = 0, dtS = 0, t0 = 0, simAt = 0, chunk = 2, timer, complete = false, awaitingDraw = false;
let feedActive = false, simWs = null, simUrl = "", ctrlWs = null, feedFile = null;
const enc = new TextEncoder(), dec = new TextDecoder();
const text = () => dec.decode(new Uint8Array(api.memory.buffer, api.output_ptr(), api.output_len()));
function call(status) { const out = text(); if (status === 1) throw new Error(out); return out; }
function writeInput(bytes) {
  const ptr = api.live_input_ptr(bytes.length);
  new Uint8Array(api.memory.buffer, ptr, bytes.length).set(bytes);
  return bytes.length;
}
function callWithStr(fn, str) { return call(fn(writeInput(enc.encode(str)))); }
function sendFeedTx(force = false) {
  if (!feedActive || !simWs || simWs.readyState !== 1) return;
  const n = api.live_feed_poll_tx(speed, force ? 1 : 0);
  if (n > 0) {
    const out = new Uint8Array(api.memory.buffer, api.tx_ptr(), n).slice();
    api.tx_release();
    simWs.send(out.buffer);
  }
}
function configureFeed(cfg) {
  const stats = JSON.parse(callWithStr(api.live_feed_configure, JSON.stringify(cfg)));
  feedActive = true;
  postMessage({ feedStatus: "feed configured (" + (cfg.ports || []).length + " port(s))" });
  return stats;
}
// Push a loaded file as the simulation consumes it: the feeder drops what it has no room for.
function pumpFile() {
  const CHUNK = 16384;
  while (feedFile) {
    const { bytes, name, at } = feedFile;
    if (at >= bytes.length) {
      feedFile = null;
      const { late } = JSON.parse(call(api.live_feed_push(writeInput(new Uint8Array(0)))));
      call(api.live_feed_mark_eof());
      const note = late > 0 ? ", " + late + " packets were too far out of order and moved to a later time" : "";
      postMessage({ feedStatus: "loaded " + name + " (" + bytes.length + " B)" + note });
      return;
    }
    const room = JSON.parse(call(api.live_feed_push(writeInput(new Uint8Array(0)))));
    // The smallest packet block is 48 bytes long.
    if (room.queued_frames > 0 && (room.free_bytes < CHUNK || room.free_frames * 48 < CHUNK)) return;
    call(api.live_feed_push(writeInput(bytes.subarray(at, at + CHUNK))));
    feedFile.at = at + CHUNK;
  }
}
function connectSimWs(url, cfg) {
  simUrl = url;
  if (cfg) configureFeed(cfg);
  const old = simWs;
  const ws = simWs = new WebSocket(url);
  if (old) try { old.close(); } catch {}
  simWs.binaryType = "arraybuffer";
  simWs.onopen = () => {
    postMessage({ feedStatus: "WS feed connected" });
    sendFeedTx(true);
  };
  simWs.onmessage = ev => {
    if (ws !== simWs || !(ev.data instanceof ArrayBuffer) || !feedActive) return;
    try {
      const bytes = new Uint8Array(ev.data);
      const info = JSON.parse(call(api.live_feed_push(writeInput(bytes))));
      sendFeedTx(false);
      if (!paused && !complete && !awaitingDraw) schedule(0);
      if (info.dropped_backpressure > 0) {
        postMessage({ feedStatus: "WS feed (dropped " + info.dropped_backpressure + ")" });
      }
    } catch (error) {
      postMessage({ feedStatus: "WS feed error: " + String(error.message || error) });
    }
  };
  simWs.onclose = () => {
    if (ws === simWs && feedActive) {
      try { call(api.live_feed_mark_eof()); } catch {}
      postMessage({ feedStatus: "WS feed closed (EOF)" });
      if (!paused && !complete && !awaitingDraw) schedule(0);
    }
  };
  simWs.onerror = () => postMessage({ feedStatus: "WS feed error" });
}
const rebase = () => { t0 = performance.now() - (speed > 0 ? simAt / speed * 1000 : 0); };
// Tell the control session what the reader did on the page, so that agents see it.
function tellSession(cmd) {
  callWithStr(api.live_control, JSON.stringify({ v: 1, id: "page", actor: "page", ...cmd }));
}
// An agent's command: the session does it, and the page follows.
function handleControlText(raw) {
  const respText = callWithStr(api.live_control, raw);
  let op = null, resp = {};
  try { op = JSON.parse(raw).op; resp = JSON.parse(respText); } catch {}
  if (!resp.ok) return respText;
  const { bundle, rows } = JSON.parse(call(api.live_control_effects()));
  if (bundle) {
    simAt = 0;
    dtS = bundle.dt_s;
    rebase();
    postMessage({ restarted: bundle });
  }
  if (rows.length) {
    simAt += rows.length * dtS;
    rebase();
    postMessage({ rows, now: simAt });
  }
  if (op === "pause" || op === "resume") {
    paused = op === "pause";
    postMessage({ paused, now: simAt, byAgent: true });
    rebase();
  } else if (op === "set_speed") {
    speed = resp.result.speed;
    postMessage({ speed });
    rebase();
  } else if (op === "feed.configure") {
    feedActive = true;
    // The new feeder has seen no headers: a new connection starts with them.
    if (simUrl) connectSimWs(simUrl);
  } else if (op === "stop" || op === "finish") {
    complete = true;
    // The page ends this worker when it has the summary; let the reply leave first.
    setTimeout(() => postMessage({ summary: resp.result }), 200);
  }
  if (paused || complete) clearTimeout(timer);
  else if (!awaitingDraw) schedule();
  return respText;
}
function connectControlWs(url) {
  if (ctrlWs) try { ctrlWs.close(); } catch {}
  const sep = url.includes("?") ? "&" : "?";
  const target = url.includes("role=") ? url : url + sep + "role=sim";
  ctrlWs = new WebSocket(target);
  ctrlWs.onopen = () => postMessage({ controlStatus: "control WS connected" });
  ctrlWs.onmessage = ev => {
    if (typeof ev.data !== "string") return;
    try {
      const reply = handleControlText(ev.data);
      if (ctrlWs && ctrlWs.readyState === 1) ctrlWs.send(reply);
    } catch (error) {
      if (ctrlWs && ctrlWs.readyState === 1) {
        ctrlWs.send(JSON.stringify({ v: 1, id: "", ok: false, error: { code: "internal", message: String(error.message || error) } }));
      }
    }
  };
  ctrlWs.onclose = () => postMessage({ controlStatus: "control WS closed" });
}
function schedule(ms = 0) { clearTimeout(timer); timer = setTimeout(loop, ms); }
function finish() {
  if (complete) return;
  complete = true;
  clearTimeout(timer);
  sendFeedTx(true);
  postMessage({ summary: JSON.parse(call(api.live_finish())) });
}
function loop() {
  if (paused || complete || awaitingDraw) return;
  try {
    const due = speed > 0 ? t0 + (simAt + dtS) / speed * 1000 - performance.now() : 0;
    if (due > 0) { schedule(Math.min(due, 100)); return; }
    pumpFile();
    const started = performance.now();
    const count = speed > 0 ? Math.min(chunk, Math.max(1, Math.floor((started - t0) / 1000 * speed / dtS) - Math.round(simAt / dtS))) : chunk;
    const status = api.live_step(count);
    const rows = JSON.parse(call(status));
    if (feedActive) sendFeedTx(false);
    if (rows.length === 0 && status === 0 && feedActive) {
      schedule(5);
      return;
    }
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
      const sysml = data.exportModel === "sysml";
      postMessage({ sysml, model: call(sysml ? api.live_export_sysml() : api.live_export_model()) });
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
      if (data.wsUrl) connectSimWs(data.wsUrl, data.feedConfig);
      if (data.controlUrl) connectControlWs(data.controlUrl);
      t0 = performance.now();
      schedule();
    } else if (data.feedFile) {
      const { config, bytes, name } = data.feedFile;
      // The run may be under way: the file's first packet is due now.
      configureFeed({ ...config, t_anchor_ns: Math.round(simAt * 1e9) });
      feedFile = { bytes: new Uint8Array(bytes), name, at: 0 };
      pumpFile();
      if (!paused && !complete && !awaitingDraw) schedule(0);
    } else if (data.controlReq) {
      const { id, json } = data.controlReq;
      postMessage({ controlResp: { id, json: handleControlText(json) } });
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
        tellSession({ op: paused ? "pause" : "resume" });
        postMessage({ paused, now: simAt });
      }
      if ("speed" in data) {
        speed = data.speed;
        tellSession({ op: "set_speed", speed });
      }
      clearTimeout(timer);
      if (!paused) {
        rebase();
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
    `<button id="live-feed-btn" type="button" disabled>Feed .pcapng</button>` +
    `<input id="live-feed-file" type="file" accept=".pcapng,.pcap" hidden>` +
    (adjustableLoad ? `<label class="sub">Load target <select id="live-load-target" disabled>
      <option value="">Choose a source</option>
    </select></label><label class="sub">Offered load <select id="live-multicast-load" disabled>
      <option value="" hidden>Mixed</option>${
      [1, 1.25, 1.5, 2, 4, 8, 16, 32].map(n => `<option value="${n}">${n}×</option>`).join("")
    }</select></label><span class="sub" id="live-load-status" role="status"></span>` : "") +
    `<span class="sub" id="live-feed-status" role="status"></span>` +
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
  let view = null, bundle = null, pending = [], paused = false, done = false, disposed = false;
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
    const exportButtons = [[exportButton, "rust"], [document.getElementById("export-sysml"), "sysml"]].filter(([b]) => b);
    const enableExport = on => exportButtons.forEach(([button]) => { button.disabled = !on; });
    for (const [button, language] of exportButtons) button.onclick = () => {
      enableExport(false);
      const exporter = createWorker();
      function complete(message) {
        exporter.terminate();
        enableExport(true);
        window.dispatchEvent(new CustomEvent("network-model-export", { detail: message }));
      }
      exporter.onmessage = ({ data }) => complete(data);
      exporter.onerror = e => complete({ error: e.message });
      exporter.postMessage({ wasm: WASM, board: BOARD, edits, exportModel: language });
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
      bundle = data.init.bundle;
      view = window.netView(bundle);
      pauseBtn.disabled = speed.disabled = false;
      if (feedBtn) feedBtn.disabled = false;
      if (document.hidden) worker.postMessage({ paused: true });
      status.textContent = "running";
      status.title = (data.init.warnings || []).join("\n");
    }
    if (data.feedStatus && feedStatus) feedStatus.textContent = data.feedStatus;
    if (data.controlStatus && feedStatus) feedStatus.textContent = data.controlStatus;
    if (data.controlResp) {
      const resolve = pendingControls.get(data.controlResp.id);
      if (resolve) {
        pendingControls.delete(data.controlResp.id);
        resolve(JSON.parse(data.controlResp.json));
      }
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
    if (data.byAgent) {
      paused = data.paused;
      pauseBtn.textContent = paused ? "Resume sim" : "Pause sim";
    }
    if ("speed" in data) {
      const value = String(data.speed);
      if (![...speed.options].some(o => o.value === value)) speed.add(new Option(`${value}× real time`, value));
      speed.value = value;
    }
    if (data.restarted) {
      pending = [];
      if (!view.restart(data.restarted)) {
        status.title = "An agent loaded another network. The drawing still shows the one before it.";
      }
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
      const failed = (data.summary.requirements || []).filter(r => r.status !== 'pass').length;
      stop(`complete in ${((performance.now() - startedAt) / 1000).toFixed(1)} s wall time · ` +
        `${data.summary.events} events · ${failed ? failed + " requirement(s) not passed" : "all requirements pass"}`);
    }
  };
  const feedBtn = document.getElementById("live-feed-btn");
  const feedFile = document.getElementById("live-feed-file");
  const feedStatus = document.getElementById("live-feed-status");
  const pendingControls = new Map();
  let controlSeq = 0;
  window.networkLiveControl = req => new Promise(resolve => {
    const id = "ui_" + (++controlSeq);
    pendingControls.set(id, resolve);
    const json = typeof req === "string" ? req : JSON.stringify(req);
    worker.postMessage({ controlReq: { id, json } });
  });
  if (feedBtn && feedFile) {
    feedBtn.onclick = () => feedFile.click();
    feedFile.onchange = async () => {
      const file = feedFile.files?.[0];
      if (!file || !view) return;
      const bytes = await file.arrayBuffer();
      // Without a map, everything in the file goes out of the network's first port.
      const ports = feedMaps.length ? feedMaps : bundle.ports.slice(0, 1).map(p => ({
        if_name: "*",
        node: bundle.nodes[p.node].name,
        port: p.name,
        mode: "replace",
        ptp: "channel",
        default_pcp: 0,
        rewrite: null,
      }));
      worker.postMessage({
        feedFile: { name: file.name, bytes, config: { ports, feed_scale: feedScale } },
      }, [bytes]);
      feedFile.value = "";
    };
  }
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
  const initFeedConfig = feedMaps.length ? { ports: feedMaps, feed_scale: feedScale } : null;
  worker.postMessage({
    wasm: WASM,
    board: BOARD,
    buckets: BUCKETS,
    rolling,
    edits,
    wsUrl: withToken(wsUrl),
    controlUrl: withToken(controlUrl),
    feedConfig: initFeedConfig,
  });
})();
