#!/usr/bin/env python3
"""Headless Chromium check for a live network page (`scripts/build-network-live.py`).

The page must start the run in its worker, draw buckets while the run goes on, end with every
bucket drawn and a verdict for each requirement, and raise no page or console errors.
Usage: check-network-live.py PAGE.html
"""

import os
import sys
from pathlib import Path

from playwright.sync_api import sync_playwright


def chromium_executable() -> str | None:
    """A system Chromium when Playwright's own browser is not installed (as check-sim-pages.py)."""
    for candidate in ("/opt/pw-browsers/chromium", "/usr/bin/chromium", "/usr/bin/google-chrome"):
        if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    return None


def main() -> int:
    page_path = Path(sys.argv[1]).resolve()
    errors: list[str] = []
    with sync_playwright() as p:
        try:
            browser = p.chromium.launch()
        except Exception:
            exe = chromium_executable()
            if exe is None:
                raise
            browser = p.chromium.launch(executable_path=exe)
        page = browser.new_page()
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
        page.goto(page_path.as_uri())
        status = page.locator("#live-status")
        # Partway: the scrubber follows the run before it is complete.
        page.wait_for_function(
            "() => window.netView && /running · [1-9]/.test(document.getElementById('live-status').textContent)",
            timeout=120_000,
        )
        page.wait_for_function(
            "() => /^(complete|error)/.test(document.getElementById('live-status').textContent)",
            timeout=600_000,
        )
        final = status.text_content() or ""
        verdicts = page.locator("#verdicts li .badge").count()
        scrub_max = int(page.locator("#scrub").get_attribute("max") or "0")
        meta = page.locator("#meta").text_content() or ""
        browser.close()
    problems = []
    if not final.startswith("complete"):
        problems.append(f"the run did not complete: {final}")
    if verdicts == 0:
        problems.append("no requirement verdicts")
    buckets = int(meta.split(" buckets")[0].split("·")[-1].strip())
    if scrub_max != buckets - 1:
        problems.append(f"{scrub_max + 1} of {buckets} buckets drawn")
    problems += [f"page error: {e}" for e in errors]
    for problem in problems:
        print(f"FAIL: {problem}", file=sys.stderr)
    if not problems:
        print(f"ok: {final} · {verdicts} verdict(s) · {buckets} buckets")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
