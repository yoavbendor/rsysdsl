#!/usr/bin/env python3
"""Headless Chromium smoke check for the 3-panel `.msysml` + live SDV network playground."""

import argparse
import json
import os
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

from playwright.sync_api import sync_playwright


def chromium_executable() -> str | None:
    for candidate in ("/opt/pw-browsers/chromium", "/usr/bin/chromium", "/usr/bin/google-chrome"):
        if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    return None


DROPPING = """pkg P {}
net T {
  gptp grandmaster host
  sensor cam [eth: 1 Gbps vlan 100]
  ecu host [eth: 1 Gbps vlan 100]
  switch sw [a b: 1 Gbps vlan 100] { rule noCam [a] -> drop }
  link l1 cam.eth <-> sw.a
  link l2 sw.b <-> host.eth
  stream video cam.eth -> host.eth vlan 100 { bytes 40000; period 33 ms; deadline 10 ms }
  req R_VID: stream_deadline video max_loss 0.0
}"""


def edit(page, text: str) -> None:
    page.eval_on_selector(
        "#editor",
        "(el, text) => { el.value = text; el.dispatchEvent(new Event('input', { bubbles: true })); }",
        text,
    )


def wait_for_verdict(page, word: str) -> None:
    page.wait_for_function(
        "word => [...document.querySelectorAll('#net-verdicts .vpill')].some(el => el.textContent.includes('R_VID: ' + word))",
        arg=word,
        timeout=10000,
    )


def check_network_verdicts(page) -> None:
    """The rule of a switch that drops every frame fails the requirement on the page."""
    edit(page, DROPPING)
    wait_for_verdict(page, "FAIL")
    edit(page, DROPPING.replace("-> drop", "-> requeue 3"))
    wait_for_verdict(page, "PASS")
    # A mistake in the text stays on the page as what it is, and no verdict stays beside it.
    edit(page, DROPPING.replace("-> drop", "-> dorp"))
    page.wait_for_function(
        "() => document.getElementById('status-badge').classList.contains('err')", timeout=5000
    )
    page.wait_for_timeout(500)
    assert "dorp" in page.locator("#diag-list").inner_text(), "expected the misspelled action in the list"
    assert page.locator("#net-verdicts .vpill").count() == 0, "a verdict stays beside an error"


def check_a_crash_is_shown(page) -> None:
    """When the module crashes, no old result stays, and the next text is read again."""
    page.evaluate(
        """() => { const real = wasmExports;
          wasmExports = { ...real, compile: () => { throw new WebAssembly.RuntimeError('unreachable'); } }; }"""
    )
    edit(page, DROPPING)
    page.wait_for_function(
        "() => document.getElementById('diag-list').textContent.includes('crashed')", timeout=5000
    )
    assert "err" in (page.get_attribute("#status-badge", "class") or ""), "expected an error badge"
    assert page.locator("#net-verdicts .vpill").count() == 0, "a verdict stays after a crash"
    assert "stale" in (page.get_attribute("#right-body", "class") or ""), "expected stale after a crash"
    edit(page, DROPPING + "\n")
    wait_for_verdict(page, "FAIL")


TOO_MANY = "pkg P {\n  part B { attr mass = 1.0 [kg] @role(mass) }\n  part B1 :> B {}\n  part B2 :> B {}\n%s  part All {\n%s  }\n}" % (
    "".join(f"  variation V{i} : B {{ a: B1, b: B2 }}\n" for i in range(15)),
    "".join(f"    part p{i} : V{i}\n" for i in range(15)),
)


def check_a_calculation_that_fails_is_shown(page) -> None:
    """No margins and no table of variants: the page says why."""
    edit(page, TOO_MANY)
    page.wait_for_function(
        "() => document.getElementById('diag-list').textContent.includes('variants cannot be compared')", timeout=5000
    )
    assert "32768 points" in page.locator("#diag-list").inner_text(), "expected the reason"


def check_a_phone(browser, url: str, errors: list) -> None:
    """On a narrow screen each panel has a size to work in, and nothing is wider than the screen."""
    page = browser.new_page(viewport={"width": 390, "height": 844}, has_touch=True)
    page.on("pageerror", lambda err: errors.append(f"pageerror (phone): {err}"))
    page.goto(url, wait_until="load")
    page.wait_for_function(
        "() => document.getElementById('status-badge').textContent.includes('PASS')", timeout=20000
    )
    for panel, least in {"#editor": 250, "#net-canvas": 200, "#right-body": 250}.items():
        page.locator(panel).scroll_into_view_if_needed()
        box = page.locator(panel).bounding_box()
        assert box and box["width"] > 300 and box["height"] > least, f"{panel} on a phone: {box}"
        assert box["x"] + box["width"] <= 390, f"{panel} is wider than a phone: {box}"
    assert page.evaluate("document.documentElement.scrollWidth") <= 390, "the page scrolls sideways on a phone"
    page.close()


def _pad4(data: bytes) -> bytes:
    rem = len(data) & 3
    return data + (b"\x00" * ((4 - rem) & 3))


def _pcapng_block(btype: int, body: bytes) -> bytes:
    padded = _pad4(body)
    total = 12 + len(padded)
    return struct.pack("<II", btype, total) + padded + struct.pack("<I", total)


def build_synthetic_pcapng(if_name: str = "frontCamL", frames: int = 4) -> bytes:
    shb = _pcapng_block(0x0A0D0D0A, struct.pack("<IHHq", 0x1A2B3C4D, 1, 0, -1))
    name_b = if_name.encode("utf-8")
    opts = (
        struct.pack("<HH", 2, len(name_b))
        + _pad4(name_b)
        + struct.pack("<HHBxxx", 9, 1, 9)
        + struct.pack("<HH", 0, 0)
    )
    idb = _pcapng_block(0x00000001, struct.pack("<HHI", 1, 0, 65535) + opts)
    out = bytearray(shb + idb)
    for i in range(frames):
        frame = bytearray(64)
        frame[0:6] = b"\xff\xff\xff\xff\xff\xff"
        frame[6:12] = b"\x02\x00\x00\x00\x00\x02"
        struct.pack_into(">HHH", frame, 12, 0x8100, (5 << 13) | 100, 0x0800)
        frame[18:22] = b"PIPE"
        struct.pack_into(">I", frame, 22, i)
        ts = (i + 1) * 10_000_000
        body = struct.pack("<IIIII", 0, (ts >> 32) & 0xFFFFFFFF, ts & 0xFFFFFFFF, len(frame), len(frame)) + bytes(frame)
        out.extend(_pcapng_block(0x00000006, body))
    return bytes(out)


def check_browser_pcapng(page) -> None:
    """Verify browser Rec/Save .pcapng and Feed .pcapng controls on the SDV network."""
    page.click("#net-cap-btn")
    page.wait_for_function(
        "() => document.getElementById('net-cap-btn').classList.contains('active-rec')",
        timeout=5000,
    )
    page.wait_for_timeout(450)
    page.click("#net-cap-btn")
    cap = page.evaluate(
        "() => window.__rsysdslLastCapture ? { total: window.__rsysdslLastCapture.totalBytes, magic: Array.from(window.__rsysdslLastCapture.bytes.slice(0, 4)) } : null"
    )
    assert cap and cap["total"] > 64, f"expected captured PCAPNG > 64 B, got {cap}"
    assert cap["magic"] == [0x0A, 0x0D, 0x0D, 0x0A], f"bad PCAPNG SHB magic: {cap['magic']}"

    with tempfile.NamedTemporaryFile(suffix=".pcapng", delete=False) as tf:
        tf.write(build_synthetic_pcapng("frontCamL", 4))
        feed_path = tf.name
    try:
        page.set_input_files("#net-feed-file", feed_path)
        page.wait_for_function("() => (window.__rsysdslFeedInjected || 0) >= 4", timeout=8000)
    finally:
        os.unlink(feed_path)

    # Verify active recording is auto-saved (not silently dropped) when Reset is clicked.
    page.evaluate("() => { window.__rsysdslLastCapture = null; }")
    page.click("#net-cap-btn")
    page.wait_for_timeout(300)
    page.click("#net-reset-btn")
    auto_cap = page.evaluate(
        "() => window.__rsysdslLastCapture ? { total: window.__rsysdslLastCapture.totalBytes, magic: Array.from(window.__rsysdslLastCapture.bytes.slice(0, 4)) } : null"
    )
    assert auto_cap and auto_cap["total"] > 64, f"expected auto-saved capture on reset, got {auto_cap}"
    assert auto_cap["magic"] == [0x0A, 0x0D, 0x0D, 0x0A], f"bad auto-saved SHB magic: {auto_cap['magic']}"

    # An edit begins a new run: what was recorded until then is saved too.
    page.evaluate("() => { window.__rsysdslLastCapture = null; }")
    page.click("#net-cap-btn")
    page.wait_for_timeout(300)
    page.eval_on_selector("#editor", "el => el.dispatchEvent(new Event('input', { bubbles: true }))")
    page.wait_for_function("() => (window.__rsysdslLastCapture || {}).totalBytes > 64", timeout=5000)


def check_diagram(page) -> None:
    """The diagram is drawn, tells the editor what is clicked, and stays when only the drawing is new."""
    frame = page.frame_locator("#view-frame")
    page.click("#tab-diagram")
    box = frame.locator("[data-element-name='motionEcu']").first
    box.wait_for(timeout=10000)
    assert frame.locator("svg").count() >= 1, "expected the drawing as SVG"

    box.click()
    page.wait_for_function(
        "() => { const e = document.getElementById('editor');"
        " return e.value.slice(e.selectionStart, e.selectionEnd) === 'motionEcu'; }",
        timeout=5000,
    )
    assert page.locator("#editor-backdrop .ed-line.sym-hi").count() >= 1, "expected the line of the clicked box marked"

    frame.locator("body").evaluate("() => { window.isTheSamePage = true; }")
    for old, new in (("motionEcu", "motionUnit"), ("motionUnit", "motionEcu")):
        page.eval_on_selector(
            "#editor",
            """(el, [from, to]) => {
              el.value = el.value.replaceAll(from, to);
              el.dispatchEvent(new Event('input', { bubbles: true }));
            }""",
            [old, new],
        )
        frame.locator(f"[data-element-name='{new}']").first.wait_for(timeout=5000)
        assert frame.locator(f"[data-element-name='{old}']").count() == 0, f"`{old}` is still drawn"
    # The theme button draws the last drawing again, and not the one the page began with.
    frame.locator("#rsysdsl-theme-toggle").click()
    frame.locator("html[data-theme='dark'] [data-element-name='motionEcu']").first.wait_for(timeout=5000)
    assert frame.locator("body").evaluate("() => window.isTheSamePage"), "an edit loaded the diagram's page again"


def check_every_view_of_a_lesson(page, lesson: str, name: str) -> None:
    """The diagram, the text and the simulation are those of the lesson."""
    page.select_option("#lesson-select", lesson)
    page.click("#tab-diagram")
    frame = page.frame_locator("#view-frame")
    # In a page of its own: the zoom of another model does not fit.
    frame.locator(f"body:not([data-seen]) [data-element-name='{name}']").first.wait_for(timeout=10000)
    frame.locator("body").evaluate("body => body.setAttribute('data-seen', '')")
    page.click("#tab-sysml")
    assert name in page.locator("#sysml-code").inner_text(), f"{lesson}: no `{name}` in the SysML text"
    page.click("#tab-paint")
    page.frame_locator("#paint-frame").locator("body *").first.wait_for(state="attached", timeout=5000)


def check_cli_net_wasm(cli_bin: Path, wasm_path: Path) -> None:
    """Verify localhost `rsysdsl net-wasm` streams PCAPNG from stdin into wasmi and captures to disk."""
    repo = Path(__file__).resolve().parent.parent
    model = repo / "examples/sdv/sdv.msysml"
    pcap_in = build_synthetic_pcapng("frontCamL", 4)
    with tempfile.TemporaryDirectory() as tmp:
        out_pcap = Path(tmp) / "sdv_out.pcapng"
        proc = subprocess.run(
            [
                str(cli_bin),
                "net-wasm",
                "--wasm",
                str(wasm_path),
                "--model",
                str(model),
                "--duration",
                "0.2",
                "--feed",
                "-",
                "--feed-map",
                "frontCamL=frontCamL.eth",
                "--pcapng",
                str(out_pcap),
                "--capture",
                "*.swCore.*",
            ],
            input=pcap_in,
            capture_output=True,
            check=False,
        )
        assert proc.returncode == 0, f"rsysdsl net-wasm failed ({proc.returncode}): {proc.stderr.decode()}"
        summary = json.loads(proc.stdout.decode())
        assert summary["feed_injected"] >= 4, f"expected >= 4 fed frames, got {summary}"
        assert summary["feed_dropped_backpressure"] == 0, f"unexpected backpressure drops: {summary}"
        assert summary["feed_dropped_unmapped"] == 0, f"unexpected unmapped drops: {summary}"
        raw = out_pcap.read_bytes()
        assert summary["captured_bytes"] == len(raw), f"captured_bytes mismatch: {summary['captured_bytes']} vs {len(raw)}"
        assert raw[:4] == b"\x0a\x0d\x0d\x0a", "captured PCAPNG missing SHB magic"
        assert raw.count(b"PIPE") >= 4, f"expected >= 4 PIPE frames in captured PCAPNG, found {raw.count(b'PIPE')}"


def main() -> int:
    parser = argparse.ArgumentParser(description="Smoke check for the .msysml playground and WASM PCAPNG I/O.")
    parser.add_argument("page", help="Path to msysml-playground.html")
    parser.add_argument("--cli", type=Path, default=None, help="Optional path to rsysdsl binary to test `net-wasm` pipe")
    parser.add_argument("--wasm", type=Path, default=None, help="Optional path to msysml_playground.wasm for `net-wasm`")
    args = parser.parse_args()
    page_path = Path(args.page).resolve()
    if not page_path.is_file():
        print(f"missing page: {page_path}", file=sys.stderr)
        return 1

    errors: list[str] = []
    with sync_playwright() as p:
        exe = chromium_executable()
        browser = p.chromium.launch(executable_path=exe) if exe else p.chromium.launch()
        page = browser.new_page(viewport={"width": 1600, "height": 960})
        page.on("pageerror", lambda err: errors.append(f"pageerror: {err}"))
        page.on("console", lambda msg: errors.append(f"console.error: {msg.text}") if msg.type == "error" else None)

        page.goto(page_path.as_uri(), wait_until="load")
        page.wait_for_function(
            "() => document.getElementById('status-badge').textContent.includes('PASS')",
            timeout=20000,
        )

        # Verify SysML v2 Text tab emits both SDV architecture and SdvNetworkModel.
        page.click("#tab-sysml")
        sysml_text = page.locator("#sysml-code").inner_text()
        assert "package SoftwareDefinedVehicle" in sysml_text, f"missing SDV package: {sysml_text[:200]}"
        assert "package SdvNetworkModel" in sysml_text, f"missing SdvNetworkModel: {sysml_text[-300:]}"

        # Verify Diagram and Live Paint iframes have compiled srcdoc content.
        view_len = page.eval_on_selector("#view-frame", "el => (el.srcdoc || '').length")
        paint_len = page.eval_on_selector("#paint-frame", "el => (el.srcdoc || '').length")
        assert view_len > 500, f"view-frame srcdoc too short: {view_len}"
        assert paint_len > 500, f"paint-frame srcdoc too short: {paint_len}"

        check_diagram(page)

        # Verify 2D network canvas is sized, advancing, and emitting traces.
        box = page.locator("#net-canvas").bounding_box()
        assert box and box["width"] > 200 and box["height"] > 200, f"invalid canvas box: {box}"
        page.wait_for_function(
            "() => parseFloat((document.getElementById('net-time').textContent || '').replace(/[^0-9.]/g,'')) > 0.05",
            timeout=10000,
        )
        frames = int((page.locator("#kpi-frames").inner_text() or "0").replace(",", ""))
        assert frames > 0, f"expected live network frames > 0, got {frames}"
        trace_count = page.locator("#net-trace .tr-line").count()
        assert trace_count >= 1, f"expected live packet trace lines, got {trace_count}"

        # Verify live Requirements & Margins strip renders SDV margins and reacts to edits.
        page.wait_for_function(
            "() => document.querySelectorAll('#req-margins .mpill').length >= 6",
            timeout=5000,
        )
        pwr_pill = page.locator("#req-margins .mpill", has_text="PWR-01").first
        pwr_text = pwr_pill.inner_text()
        assert "362" in pwr_text and "400" in pwr_text, f"unexpected PWR-01 pill: {pwr_text}"
        assert "thin" in (pwr_pill.get_attribute("class") or ""), f"expected thin PWR-01 pill: {pwr_text}"

        page.eval_on_selector(
            "#editor",
            """el => {
              el.value = el.value.replace('attr power = 180.0 [W]', 'attr power = 230.0 [W]');
              el.dispatchEvent(new Event('input', { bubbles: true }));
            }""",
        )
        page.wait_for_function(
            "() => { const p = [...document.querySelectorAll('#req-margins .mpill')].find(el => el.textContent.includes('PWR-01')); return p && p.classList.contains('fail'); }",
            timeout=5000,
        )
        pwr_fail_text = pwr_pill.inner_text()
        assert "412" in pwr_fail_text and "-12" in pwr_fail_text, f"unexpected violated PWR-01: {pwr_fail_text}"

        page.eval_on_selector(
            "#editor",
            """el => {
              el.value = el.value.replace('attr power = 230.0 [W]', 'attr power = 180.0 [W]');
              el.dispatchEvent(new Event('input', { bubbles: true }));
            }""",
        )
        page.wait_for_function(
            "() => { const p = [...document.querySelectorAll('#req-margins .mpill')].find(el => el.textContent.includes('PWR-01')); return p && p.classList.contains('thin'); }",
            timeout=5000,
        )

        # Verify clicking a SysML v2 Text declaration highlights and jumps in .msysml editor.
        page.click("#tab-sysml")
        page.locator("#sysml-code .sysml-line", has_text="part def SafetyController").first.click()
        page.wait_for_function(
            "() => document.querySelectorAll('#editor-backdrop .ed-line.sym-hi').length >= 1",
            timeout=5000,
        )
        sym_line_pkg = page.eval_on_selector(
            "#editor",
            "el => el.value.slice(0, el.selectionStart).split('\\n').length",
        )
        assert sym_line_pkg > 1, f"expected SafetyController jump > 1, got {sym_line_pkg}"

        # Verify clicking a node on the 2D network canvas highlights the net block in .msysml.
        before = page.eval_on_selector("#editor", "el => el.value.split('\\nnet ')[0].split('\\n').length")
        net_line = page.eval_on_selector(
            "#net-canvas",
            """canvas => {
              const r = canvas.getBoundingClientRect();
              const ev = new MouseEvent('click', { clientX: r.left + r.width * 0.5, clientY: r.top + r.height * 0.48, bubbles: true });
              canvas.dispatchEvent(ev);
              return document.getElementById('editor').value.slice(0, document.getElementById('editor').selectionStart).split('\\n').length;
            }""",
        )
        assert net_line > before, f"a click on the network goes to line {net_line}, the network begins after {before}"
        hi_count = page.locator("#editor-backdrop .ed-line.sym-hi").count()
        assert hi_count >= 1, f"expected .ed-line.sym-hi after click, got {hi_count}"

        # Trigger OTA Storm and verify zero console errors.
        page.click("#net-ota-btn")
        page.wait_for_timeout(450)
        assert "active-storm" in (page.get_attribute("#net-ota-btn", "class") or "")

        # Verify browser Rec/Save .pcapng and Feed .pcapng controls on the live SDV simulation.
        check_browser_pcapng(page)

        # Switch back to Diagram tab, break the model, assert red underline & jump.
        page.click("#tab-diagram")
        page.click("#break-btn")
        page.wait_for_function(
            "() => document.getElementById('status-badge').classList.contains('err')",
            timeout=5000,
        )
        diag_text = page.locator("#diag-list").inner_text()
        assert "fix:" in diag_text, f"expected fix hint in status bar, got: {diag_text}"
        sq_count = page.locator("#editor-backdrop .squiggle-err").count()
        assert sq_count >= 1, f"expected .squiggle-err underline in backdrop, got {sq_count}"
        sel_line = page.eval_on_selector(
            "#editor",
            "el => el.value.slice(0, el.selectionStart).split('\\n').length",
        )
        assert sel_line > 1, f"expected selection to jump to error line, got line {sel_line}"
        assert "stale" in (page.get_attribute("#right-body", "class") or ""), "expected stale indicator"

        # Switch to E-Bike 5/7: verify Live WASM Simulation fills the right panel.
        page.select_option("#lesson-select", "ebike-5")
        page.wait_for_function(
            "() => document.getElementById('status-badge').textContent.includes('PASS') && !document.getElementById('sim-paint-frame').hidden",
            timeout=10000,
        )
        assert page.locator("#sim-paint-frame").is_visible(), "expected #sim-paint-frame visible for ebike-5"
        assert not page.locator("#net-empty").is_visible(), "expected #net-empty hidden for ebike-5"
        sim_len = page.eval_on_selector("#sim-paint-frame", "el => (el.srcdoc || '').length")
        assert sim_len > 500, f"sim-paint-frame srcdoc too short: {sim_len}"
        assert page.locator("#req-margins .mpill", has_text="EB-R4").count() >= 1, "expected EB-R4 pill on ebike-5"

        # Switch to E-Bike 6/7: verify live Trade Study table (3 variants, 2 Pareto, 1 infeasible).
        page.select_option("#lesson-select", "ebike-6")
        page.wait_for_function(
            "() => document.getElementById('status-badge').textContent.includes('PASS') && !document.getElementById('trade-study-panel').hidden",
            timeout=10000,
        )
        assert page.locator("#trade-study-panel tbody tr").count() == 3, "expected 3 Trade Study rows"
        assert page.locator("#trade-study-panel .tbadge.pareto").count() == 2, "expected 2 Pareto badges"
        infeas = page.locator("#trade-study-panel tr.infeasible")
        assert infeas.count() == 1 and "LongRangeBattery" in infeas.first.inner_text(), "expected LongRangeBattery infeasible"

        # Switch to E-Bike 7/7: verify EB-R1 margin squeeze (6.95 / 7.00 kg), overweight fail, and break guardrail.
        page.select_option("#lesson-select", "ebike-7")
        page.wait_for_function(
            "() => document.getElementById('status-badge').textContent.includes('PASS') && document.querySelectorAll('#req-margins .mpill').length >= 6",
            timeout=10000,
        )
        eb1 = page.locator("#req-margins .mpill", has_text="EB-R1").first
        eb1_txt = eb1.inner_text()
        assert "6.95" in eb1_txt and "7" in eb1_txt, f"unexpected EB-R1 pill: {eb1_txt}"
        assert "thin" in (eb1.get_attribute("class") or ""), f"expected thin EB-R1 pill: {eb1_txt}"

        page.eval_on_selector(
            "#editor",
            """el => {
              el.value = el.value.replace('attr mass = 0.25 [kg]', 'attr mass = 0.35 [kg]');
              el.dispatchEvent(new Event('input', { bubbles: true }));
            }""",
        )
        page.wait_for_function(
            """() => {
              const pills = [...document.querySelectorAll('#req-margins .mpill')];
              const r1 = pills.find(el => el.textContent.includes('EB-R1'));
              const r6 = pills.find(el => el.textContent.includes('EB-R6'));
              return r1 && r1.classList.contains('fail') && r6 && r6.classList.contains('fail');
            }""",
            timeout=5000,
        )

        page.click("#break-btn")
        page.wait_for_function(
            "() => document.getElementById('status-badge').classList.contains('err')",
            timeout=5000,
        )
        assert "fix:" in page.locator("#diag-list").inner_text(), "expected fix hint on ebike-7 break"
        assert page.locator("#editor-backdrop .squiggle-err").count() >= 1, "expected red squiggle on ebike-7 break"

        for lesson, name in (("ebike-5", "drivetrain"), ("ebike-6", "drivetrain"), ("ebike-7", "drivetrain"), ("sdv", "motionEcu")):
            check_every_view_of_a_lesson(page, lesson, name)

        check_network_verdicts(page)
        check_a_crash_is_shown(page)
        check_a_calculation_that_fails_is_shown(page)
        check_a_phone(browser, page_path.as_uri(), errors)

        browser.close()

    if errors:
        print("browser errors:\n" + "\n".join(errors), file=sys.stderr)
        return 1
    if args.cli and args.wasm:
        check_cli_net_wasm(args.cli.resolve(), args.wasm.resolve())
    print(
        f"OK: {page_path} (view={view_len} B, paint={paint_len} B, "
        f"net={int(box['width'])}x{int(box['height'])}, frames={frames}, "
        f"traces={trace_count}, squiggles={sq_count}, jumped_line={sel_line})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
