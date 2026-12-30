#!/usr/bin/env python3
"""Headless Chromium smoke check for the 3-panel `.msysml` + live SDV network playground."""

import os
import sys
from pathlib import Path

from playwright.sync_api import sync_playwright


def chromium_executable() -> str | None:
    for candidate in ("/opt/pw-browsers/chromium", "/usr/bin/chromium", "/usr/bin/google-chrome"):
        if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    return None


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: check-msysml-playground.py PAGE.html", file=sys.stderr)
        return 2
    page_path = Path(sys.argv[1]).resolve()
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

        # Verify SysML v2 Text tab emits both SDV architecture and SdvNetworkPkg.
        page.click("#tab-sysml")
        sysml_text = page.locator("#sysml-code").inner_text()
        assert "package SoftwareDefinedVehicle" in sysml_text, f"missing SDV package: {sysml_text[:200]}"
        assert "package SdvNetworkPkg" in sysml_text, f"missing SdvNetworkPkg: {sysml_text[-300:]}"

        # Verify Diagram and Live Paint iframes have compiled srcdoc content.
        view_len = page.eval_on_selector("#view-frame", "el => (el.srcdoc || '').length")
        paint_len = page.eval_on_selector("#paint-frame", "el => (el.srcdoc || '').length")
        assert view_len > 500, f"view-frame srcdoc too short: {view_len}"
        assert paint_len > 500, f"paint-frame srcdoc too short: {paint_len}"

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
        net_line = page.eval_on_selector(
            "#net-canvas",
            """canvas => {
              const r = canvas.getBoundingClientRect();
              const ev = new MouseEvent('click', { clientX: r.left + r.width * 0.5, clientY: r.top + r.height * 0.48, bubbles: true });
              canvas.dispatchEvent(ev);
              return document.getElementById('editor').value.slice(0, document.getElementById('editor').selectionStart).split('\\n').length;
            }""",
        )
        assert net_line >= 1, f"unexpected net line: {net_line}"
        hi_count = page.locator("#editor-backdrop .ed-line.sym-hi").count()
        assert hi_count >= 1, f"expected .ed-line.sym-hi after click, got {hi_count}"

        # Trigger OTA Storm and verify zero console errors.
        page.click("#net-ota-btn")
        page.wait_for_timeout(450)
        assert "active-storm" in (page.get_attribute("#net-ota-btn", "class") or "")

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

        browser.close()

    if errors:
        print("browser errors:\n" + "\n".join(errors), file=sys.stderr)
        return 1
    print(
        f"OK: {page_path} (view={view_len} B, paint={paint_len} B, "
        f"net={int(box['width'])}x{int(box['height'])}, frames={frames}, "
        f"traces={trace_count}, squiggles={sq_count}, jumped_line={sel_line})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
