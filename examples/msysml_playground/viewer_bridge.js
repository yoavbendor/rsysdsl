// Runs in the frame of the diagram, which is sandboxed: messages are the only way in and out.
(function () {
  // The runtime draws an `update` itself. The theme button draws the last one again.
  window.addEventListener("message", (ev) => {
    if (ev.source === window.parent && ev.data && ev.data.command === "update") {
      window.__RSYSDSL_SNAPSHOT__ = ev.data;
    }
  });
  const nameAt = (target) => {
    const at = (selector) => (target && target.closest ? target.closest(selector) : null);
    const el = at("[data-element-name]");
    if (el) return el.getAttribute("data-element-name");
    const text = at("text");
    const label = text ? (text.textContent || "").trim().replace(/^«[^»]+»\s*/, "") : "";
    return label.split(/\s*[:(]/)[0].trim() || null;
  };
  const tell = (diagram, name) => window.parent.postMessage({ diagram, name }, "*");
  // `true`: the runtime stops some of these events on their way up.
  document.addEventListener("mouseover", (ev) => tell("hover", nameAt(ev.target)), true);
  document.addEventListener("mouseleave", () => tell("hover", null));
  // Not `click`: a box can be dragged, and moves in the document when it is pressed, so there is none.
  let pressed = null;
  document.addEventListener("pointerdown", (ev) => {
    pressed = { x: ev.clientX, y: ev.clientY, name: nameAt(ev.target) };
  }, true);
  document.addEventListener("pointerup", (ev) => {
    const isClick = pressed && Math.hypot(ev.clientX - pressed.x, ev.clientY - pressed.y) < 4;
    if (isClick) tell("click", pressed.name);
    pressed = null;
  }, true);
})();
