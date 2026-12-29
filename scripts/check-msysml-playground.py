#!/usr/bin/env python3
"""Headless Chromium smoke check for the two-panel `.msysml` learning playground."""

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
        page = browser.new_page(viewport={"width": 1440, "height": 900})
        page.on("pageerror", lambda err: errors.append(f"pageerror: {err}"))
        page.on("console", lambda msg: errors.append(f"console.error: {msg.text}") if msg.type == "error" else None)

        page.goto(page_path.as_uri(), wait_until="load")
        page.wait_for_function(
            "() => document.getElementById('status-badge').textContent.includes('PASS')",
            timeout=15000,
        )

        # Verify SysML v2 Text tab emits package Cooler.
        page.click("#tab-sysml")
        sysml_text = page.locator("#sysml-code").inner_text()
        assert "package Cooler" in sysml_text, f"missing package Cooler in SysML text: {sysml_text[:200]}"

        # Verify Diagram iframe and Live Paint iframe have compiled srcdoc content.
        view_len = page.eval_on_selector("#view-frame", "el => (el.srcdoc || '').length")
        paint_len = page.eval_on_selector("#paint-frame", "el => (el.srcdoc || '').length")
        assert view_len > 500, f"view-frame srcdoc too short: {view_len}"
        assert paint_len > 500, f"paint-frame srcdoc too short: {paint_len}"

        # Click Live Paint tab cleanly.
        page.click("#tab-paint")
        assert "active" in (page.get_attribute("#paint-frame", "class") or "")

        # Break the model and assert status bar, red underline, and selection jump.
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

        browser.close()

    if errors:
        print("browser errors:\n" + "\n".join(errors), file=sys.stderr)
        return 1
    print(f"OK: {page_path} (view={view_len} B, paint={paint_len} B, squiggles={sq_count}, jumped_line={sel_line})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
