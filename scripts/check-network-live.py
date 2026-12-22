#!/usr/bin/env python3
"""Headless Chromium check for a live network page (`scripts/build-network-live.py`).

The page must start the run in its worker, draw buckets while the run goes on, end with every
bucket drawn and a verdict for each requirement, and raise no page or console errors.
A rolling page (`--rolling`) is checked by using its controls instead: load, link edit, capture,
export, stop.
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


def check_rolling(page) -> list[str]:
    """Use every control of a rolling multicast page the way a reader does."""
    problems = []

    def expect(ok: bool, what: str) -> None:
        if not ok:
            problems.append(what)

    def wait_time(seconds: float) -> None:
        page.wait_for_function(
            "s => parseFloat(document.getElementById('live-status').textContent.split('· ')[1]) >= s",
            arg=seconds, timeout=60_000)

    def port(name: str) -> None:
        page.locator("#port-select").select_option(label=name)

    def drops(name: str) -> int:
        text = page.locator("#ports-table tr", has_text=name).locator("td").nth(4).text_content() or ""
        return int(text.split()[0])

    page.locator("#live-speed").select_option("0")
    wait_time(1.0)
    # Load: at 16x two 8 Mb/s sources ask 256 Mb/s of each display's 100 Mb/s link.
    port("sw.p3")
    expect("queue (7 is served first)" in (page.locator("#port-detail").text_content() or ""), "no queue table")
    expect(drops("sw.p3") == 0, "drops at the modeled load")
    page.locator("#live-load-target").select_option(label="All multicast sources")
    page.locator("#live-multicast-load").select_option("16")
    page.wait_for_function("() => document.getElementById('live-load-status').textContent.includes('16×')")
    page.wait_for_function(
        """() => [...document.querySelectorAll('#ports-table tr')]
             .some(r => r.cells[0].textContent === 'sw.p3' && parseInt(r.cells[4].textContent) > 0)""",
        timeout=60_000)
    # Capture, replayed with the changed load.
    with page.expect_download(timeout=120_000) as got:
        page.locator("#capture").click()
    data = Path(got.value.path()).read_bytes()
    expect(data[:4] == b"\x0a\x0d\x0d\x0a" and len(data) > 1000, f"capture of {len(data)} bytes")
    # Edits restart the run: a faster link, then a cable from the free port to the spare node.
    port("sw.p3")
    page.locator("#edit-rate").select_option(label="1 Gb/s")
    page.locator("#edit-delay").fill("500")
    page.locator("#edit-apply").click()
    page.wait_for_url("**scenario=**")
    page.wait_for_function("() => /running · /.test(document.getElementById('live-status').textContent)", timeout=60_000)
    port("sw.p3")
    detail = page.locator("#port-detail").text_content() or ""
    expect("1 Gb/s" in detail and "500.0 ns" in detail, f"edited link not shown: {detail[:120]}")
    port("sw.p5")
    page.locator("#edit-peer").select_option(label="spare.eth")
    page.locator("#edit-apply").click()
    page.wait_for_function("() => decodeURIComponent(location.hash).includes('peer')")
    page.wait_for_function("() => /running · /.test(document.getElementById('live-status')?.textContent)", timeout=60_000)
    port("sw.p5")
    expect("to spare.eth" in (page.locator("#port-detail").text_content() or ""), "new cable not shown")
    with page.expect_download(timeout=60_000) as got:
        page.locator("#export-model").click()
    model = Path(got.value.path()).read_text(encoding="utf-8")
    expect("scenario_link_" in model, "the exported model lacks the new cable")
    page.locator("#edit-reset").click()
    page.wait_for_function("() => !location.hash.includes('scenario')")
    page.wait_for_function("() => /running · /.test(document.getElementById('live-status')?.textContent)", timeout=60_000)
    page.locator("#live-stop").click()
    page.wait_for_function("() => /^(complete|error)/.test(document.getElementById('live-status').textContent)", timeout=60_000)
    expect((page.locator("#live-status").text_content() or "").startswith("complete"), "the run did not stop cleanly")
    expect(page.locator("#verdicts li .badge").count() > 0, "no requirement verdicts")
    return problems


def report(problems: list[str], ok: str) -> int:
    for problem in problems:
        print(f"FAIL: {problem}", file=sys.stderr)
    if not problems:
        print(f"ok: {ok}")
    return 1 if problems else 0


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
        if page.locator("html").get_attribute("data-run-mode") == "rolling":
            page.wait_for_function("() => /running · /.test(document.getElementById('live-status').textContent)")
            problems = check_rolling(page)
            browser.close()
            return report(problems + [f"page error: {e}" for e in errors],
                          "load, capture, link edits, export and stop work")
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
    return report(problems, f"{final} · {verdicts} verdict(s) · {buckets} buckets")


if __name__ == "__main__":
    sys.exit(main())
