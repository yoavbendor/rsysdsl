// The controls of a live page that act on the simulation: edit a cable, capture packets, export
// the changed model, choose the model. Loaded before live.js, which owns the workers; the two talk
// through window events, so a page with controls of its own can leave this file out:
//   network-port             {port, bundle, now}  from the viewer: the inspected port, on every draw
//   network-edit             {port, peer?, bps?, delay?}, or null to drop all edits
//   network-capture-request  {id, first, second, start, end}  -> network-capture-result {id, pcap | error}
//   network-model-export     {model, sysml | error}, after a click on #export-model or #export-sysml
(() => {
  "use strict";
  const WINDOW_S = 0.02;
  const NONE = 0xffffffff;
  const models = __MODELS__;
  const $ = id => document.getElementById(id);
  const hash = new URLSearchParams(location.hash.slice(1));

  const panel = $("port-actions");
  panel.innerHTML = `
    <form id="edit-form" class="actions">
      <label>Cable to <select id="edit-peer"></select></label>
      <label>Link speed <select id="edit-rate">${
        [["", "unchanged"], [10e6, "10 Mb/s"], [100e6, "100 Mb/s"], [1e9, "1 Gb/s"], [2.5e9, "2.5 Gb/s"], [5e9, "5 Gb/s"], [10e9, "10 Gb/s"]]
          .map(([v, t]) => `<option value="${v}">${t}</option>`).join("")}</select></label>
      <label>Cable delay <input id="edit-delay" type="number" min="0" max="1000000000" step="any" placeholder="unchanged"> ns</label>
      <button id="edit-apply">Apply and restart</button>
    </form>
    <div class="actions">
      <button id="capture">Capture ${WINDOW_S * 1e3} ms (pcapng)</button>
      <button id="export-model">Export model (Rust)</button>
      <button id="export-sysml">Export model (SysML)</button>
      <button id="edit-reset" hidden>Undo all edits</button>
      <span class="sub" id="action-status" role="status"></span>
    </div>`;
  const say = text => { $("action-status").textContent = text; };
  const send = (type, detail) => window.dispatchEvent(new CustomEvent(type, { detail }));
  function download(name, data, type) {
    const url = URL.createObjectURL(new Blob([data], { type }));
    const a = Object.assign(document.createElement("a"), { href: url, download: name });
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
  }

  let shown = null; // the inspected port, as the viewer last drew it
  const portName = (B, i) => `${B.nodes[B.ports[i].node].name}.${B.ports[i].name}`;
  const peerOf = (B, i) => {
    const link = B.links.find(l => l.port_ab === i || l.port_ba === i);
    return link && (link.port_ab === i ? link.port_ba : link.port_ab);
  };
  window.addEventListener("network-port", ({ detail }) => {
    const changed = !shown || shown.port !== detail.port;
    shown = detail;
    if (!changed) return;
    const { bundle: B, port } = detail;
    const peer = peerOf(B, port);
    const select = $("edit-peer");
    select.disabled = peer != null;
    select.replaceChildren();
    if (peer != null) {
      select.add(new Option(portName(B, peer), ""));
    } else {
      select.add(new Option("not connected", ""));
      B.ports.forEach((p, i) => {
        if (p.node !== B.ports[port].node && peerOf(B, i) == null) select.add(new Option(portName(B, i), i));
      });
    }
    $("edit-rate").value = $("edit-delay").value = "";
  });

  $("edit-form").onsubmit = event => {
    event.preventDefault();
    if (!shown) return;
    const edit = { port: shown.port };
    if ($("edit-peer").value !== "") edit.peer = Number($("edit-peer").value);
    if ($("edit-rate").value !== "") edit.bps = Number($("edit-rate").value);
    if ($("edit-delay").value !== "") edit.delay = Number($("edit-delay").value);
    if (Object.keys(edit).length === 1) { say("Nothing to change."); return; }
    if (edit.delay != null && edit.peer == null && peerOf(shown.bundle, shown.port) == null) {
      say("A delay needs a cable: choose the port to connect to.");
      return;
    }
    send("network-edit", edit);
  };
  $("edit-reset").hidden = !hash.has("scenario");
  $("edit-reset").onclick = () => send("network-edit", null);

  let captureId = 0, captureName = "";
  $("capture").onclick = () => {
    if (!shown || !shown.now) { say("Wait for the first results."); return; }
    const { bundle: B, port, now } = shown;
    const start = Math.max(0, now - WINDOW_S);
    captureName = `${portName(B, port)}-${start.toFixed(3)}s.pcapng`;
    say(`Replaying the run to ${now.toFixed(3)} s to capture ${portName(B, port)}…`);
    // Both ends of the cable: the same packet as it leaves one port and reaches the other.
    send("network-capture-request", { id: ++captureId, first: port, second: peerOf(B, port) ?? NONE, start, end: now });
  };
  window.addEventListener("network-capture-result", ({ detail }) => {
    if (detail.id !== captureId) return;
    if (detail.error) { say("Capture failed: " + detail.error); return; }
    download(captureName, detail.pcap, "application/x-pcapng");
    say(`Saved ${captureName} (${detail.pcap.length} bytes).`);
  });
  window.addEventListener("network-model-export", ({ detail }) => {
    if (detail.error) { say("Export failed: " + detail.error); return; }
    const name = detail.sysml ? "scenario_model.sysml" : "scenario_model.rs";
    download(name, detail.model, "text/plain");
    say(`Saved ${name}.`);
  });

  if (models.length > 1) {
    const label = document.createElement("label");
    label.className = "sub";
    label.textContent = "Model ";
    const select = document.createElement("select");
    select.id = "model-select";
    models.forEach((name, i) => select.add(new Option(name, i)));
    select.value = hash.get("board") ?? "0";
    // Edits name ports by index, so they do not carry over to another model.
    select.onchange = () => { location.hash = "board=" + select.value; location.reload(); };
    label.append(select);
    document.querySelector("header").append(label);
  }
})();
