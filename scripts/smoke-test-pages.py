#!/usr/bin/env python3
"""Headless Chromium smoke test for the generated rsysdsl static Pages site."""

from __future__ import annotations

import os
import sys
from pathlib import Path
from playwright.sync_api import sync_playwright

PORTAL_PAGES = [
    "index.html",
    "trace-matrix.html",
    "safety-report.html",
    "verification-dial.html",
    "simulation-ladder.html",
    "wiki-to-model.html",
]

VIEWER_PAGES = [
    "starter-ibd.html",
    "starter-general.html",
    "fc-state.html",
    "fc-ibd.html",
    "apollo11-rust.html",
    "apollo11-corpus.html",
    "omg-vehicle.html",
    "omg-vehicle-ibd.html",
    "omg-camera.html",
    "net-baseline8.html",
]


def detect_chromium_executable() -> str | None:
    for candidate in (
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
    ):
        if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    return None


def main() -> int:
    site_dir = Path(sys.argv[1] if len(sys.argv) > 1 else "_site").resolve()
    if not site_dir.is_dir():
        print(f"FAIL: site directory does not exist: {site_dir}", file=sys.stderr)
        return 2

    launch_kwargs: dict[str, object] = {"headless": True}
    exe = detect_chromium_executable()
    if exe:
        launch_kwargs["executable_path"] = exe

    failures = 0
    all_pages = [(p, False) for p in PORTAL_PAGES] + [(p, True) for p in VIEWER_PAGES]

    with sync_playwright() as pw:
        browser = pw.chromium.launch(**launch_kwargs)
        try:
            context = browser.new_context(viewport={"width": 1440, "height": 900})
            for rel, is_viewer in all_pages:
                path = site_dir / rel
                if not path.is_file():
                    print(f"FAIL  {rel:24s} missing file: {path}")
                    failures += 1
                    continue

                page = context.new_page()
                page_errors: list[str] = []
                console_errors: list[str] = []
                page.on("pageerror", lambda err, out=page_errors: out.append(str(err)))
                page.on(
                    "console",
                    lambda msg, out=console_errors: (
                        out.append(msg.text) if msg.type == "error" else None
                    ),
                )

                page.goto(path.as_uri(), wait_until="load")
                if is_viewer:
                    page.wait_for_timeout(1500)
                    metrics = page.evaluate(
                        """() => {
                            const svgs = Array.from(document.querySelectorAll('svg'));
                            let shapeCount = 0;
                            let textCount = 0;
                            for (const svg of svgs) {
                                shapeCount += svg.querySelectorAll('rect, path, circle, polygon, line, ellipse').length;
                                textCount += svg.querySelectorAll('text, tspan').length;
                            }
                            return {
                                svgCount: svgs.length,
                                shapeCount,
                                textCount,
                            };
                        }"""
                    )
                elif rel == "verification-dial.html":
                    lvl1 = page.locator("#lvl-badge").inner_text()
                    page.locator("#step-buttons button").nth(9).click()
                    lvl10 = page.locator("#lvl-badge").inner_text()
                    stage4 = page.locator("#stage-pill").inner_text()
                    if lvl1 != "LEVEL 1 / 10" or lvl10 != "LEVEL 10 / 10" or "Stage 4" not in stage4:
                        page_errors.append(
                            f"dial interaction mismatch: lvl1={lvl1!r}, lvl10={lvl10!r}, stage4={stage4!r}"
                        )
                    metrics = {"svgCount": 0, "shapeCount": 0, "textCount": 0}
                elif rel == "wiki-to-model.html":
                    first = page.locator("#stage-badge").inner_text()
                    page.locator("#stage-buttons button").nth(2).click()
                    third = page.locator("#stage-badge").inner_text()
                    cmd = page.locator("#stage-cmd").inner_text()
                    if first != "STAGE 1 / 4" or third != "STAGE 3 / 4" or "ratchet.py round" not in cmd:
                        page_errors.append(f"wiki-to-model mismatch: first={first!r}, third={third!r}, cmd={cmd[:60]!r}")
                    metrics = {"svgCount": 0, "shapeCount": 0, "textCount": 0}
                elif rel == "simulation-ladder.html":
                    first = page.locator("#step-badge").inner_text()
                    page.locator("#step-buttons button").nth(8).click()
                    last = page.locator("#step-badge").inner_text()
                    fig_visible = page.locator("#fig-scale").is_visible()
                    bars = page.locator("#fig-scale path.bar").count()
                    rows = page.locator("#matrix-body tr").count()
                    page.locator("#step-buttons button").nth(7).click()
                    viewer = page.locator("#viewer-link").get_attribute("href")
                    if (first != "STEP 1 / 9" or last != "STEP 9 / 9" or not fig_visible
                            or bars != 6 or rows != 4 or viewer != "net-baseline8.html"):
                        page_errors.append(
                            f"ladder interaction mismatch: first={first!r}, last={last!r}, "
                            f"figure={fig_visible}, bars={bars}, rows={rows}, viewer={viewer!r}"
                        )
                    metrics = {"svgCount": 0, "shapeCount": 0, "textCount": 0}
                else:
                    metrics = {"svgCount": 0, "shapeCount": 0, "textCount": 0}

                if rel == "net-baseline8.html":
                    # The scrubber moves the time, and clicking a node selects it.
                    t_end = page.locator("#time").inner_text()
                    page.locator("#scrub").fill("0")
                    t0 = page.locator("#time").inner_text()
                    page.locator(".node").first.click()
                    selected = page.locator("#clocks-table tr.sel").count()
                    if t0 == t_end or not t0.startswith("t = 0") or selected != 1:
                        page_errors.append(
                            f"net-view interaction mismatch: end={t_end!r}, start={t0!r}, selected rows={selected}"
                        )

                page.close()

                ok = len(page_errors) == 0 and len(console_errors) == 0
                if is_viewer:
                    ok = (
                        ok
                        and metrics["svgCount"] > 0
                        and metrics["shapeCount"] > 0
                        and metrics["textCount"] > 0
                    )

                status = "PASS" if ok else "FAIL"
                if is_viewer:
                    detail = (
                        f"svgs={metrics['svgCount']} shapes={metrics['shapeCount']} "
                        f"texts={metrics['textCount']} pageerrors={len(page_errors)} "
                        f"console_errors={len(console_errors)}"
                    )
                else:
                    detail = (
                        f"pageerrors={len(page_errors)} console_errors={len(console_errors)}"
                    )
                print(f"{status:4s}  {rel:24s} {detail}")
                if not ok:
                    failures += 1
                    for err in page_errors:
                        print(f"      pageerror: {err}")
                    for err in console_errors:
                        print(f"      console.error: {err}")
        finally:
            browser.close()

    if failures:
        print(f"\nSmoke test FAILED: {failures} page(s) failed", file=sys.stderr)
        return 1
    print(f"\nSmoke test PASSED: all {len(all_pages)} pages rendered cleanly")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
