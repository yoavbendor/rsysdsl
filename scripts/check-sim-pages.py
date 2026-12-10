#!/usr/bin/env python3
"""Headless Chromium check for the generated live simulation pages (`rsysdsl sim-view --all`).

For every page listed in `index.html`, and every scenario tab on it, the check requires:
no page errors or console errors, at least one block in the derived diagram, at least one
signal row, and a verdict line. Usage: check-sim-pages.py DIR
"""

from __future__ import annotations

import os
import re
import sys
from pathlib import Path
from playwright.sync_api import sync_playwright


def detect_chromium_executable() -> str | None:
    for candidate in (
        "/opt/pw-browsers/chromium",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
    ):
        if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    return None


def main() -> int:
    root = Path(sys.argv[1] if len(sys.argv) > 1 else "target/sim-live").resolve()
    index = root / "index.html"
    if not index.is_file():
        print(f"FAIL: no index.html in {root}", file=sys.stderr)
        return 2
    pages = re.findall(r'<a href="([^"]+\.html)"', index.read_text(encoding="utf-8"))
    if not pages:
        print("FAIL: index.html lists no pages", file=sys.stderr)
        return 2

    launch: dict[str, object] = {"headless": True}
    exe = detect_chromium_executable()
    if exe:
        launch["executable_path"] = exe

    failures = 0
    with sync_playwright() as pw:
        browser = pw.chromium.launch(**launch)
        try:
            context = browser.new_context(viewport={"width": 1440, "height": 900})
            for rel in pages:
                page = context.new_page()
                errors: list[str] = []
                page.on("pageerror", lambda e, out=errors: out.append(str(e)))
                page.on(
                    "console",
                    lambda m, out=errors: out.append(m.text) if m.type == "error" else None,
                )
                page.goto((root / rel).as_uri(), wait_until="load")
                tabs = page.locator("#tabs button")
                n_tabs = tabs.count()
                problems: list[str] = []
                if n_tabs == 0:
                    problems.append("no scenario tabs")
                for i in range(n_tabs):
                    tabs.nth(i).click()
                    blocks = page.locator('#diagram rect[rx="10"]').count()
                    rows = page.locator(".sig").count()
                    verdicts = page.locator("#checks .chip").count()
                    name = tabs.nth(i).inner_text().strip()
                    if blocks == 0:
                        problems.append(f"{name}: no diagram blocks")
                    if rows == 0:
                        problems.append(f"{name}: no signal rows")
                    if verdicts == 0:
                        problems.append(f"{name}: no verdict chips")
                page.close()
                if errors:
                    problems.extend(f"error: {e}" for e in errors)
                status = "PASS" if not problems else "FAIL"
                print(f"{status}  {rel:28s} tabs={n_tabs}")
                for p in problems:
                    print(f"      {p}")
                if problems:
                    failures += 1
        finally:
            browser.close()

    if failures:
        print(f"\nSim page check FAILED: {failures} page(s)", file=sys.stderr)
        return 1
    print(f"\nSim page check PASSED: {len(pages)} pages")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
