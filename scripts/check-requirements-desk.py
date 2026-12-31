#!/usr/bin/env python3
"""Open the requirements page in a browser: findings, the cursor, the items, and a corrected text."""

import argparse
import os
from pathlib import Path
import sys

from playwright.sync_api import sync_playwright

# The line of the cursor, counted from 1.
CURSOR = "() => { const t = document.getElementById('text'); return t.value.slice(0, t.selectionStart).split('\\n').length; }"
TYPE = """text => { const t = document.getElementById('text');
  t.value = text; t.dispatchEvent(new Event('input', { bubbles: true })); }"""


def findings(page) -> list[str]:
    return page.locator("#findings .what").all_inner_texts()


def wait_for_findings(page, count: int) -> None:
    page.wait_for_function(
        "n => document.querySelectorAll('#findings .finding').length === n", arg=count, timeout=10000
    )


def check_the_robot(page) -> None:
    """The first text has problems, and the cursor stands at the first of them."""
    wait_for_findings(page, 9)
    assert findings(page)[0] == "Contradiction", findings(page)
    assert page.evaluate(CURSOR) == 14, f"cursor in line {page.evaluate(CURSOR)}"
    assert page.evaluate("document.activeElement.id") == "text"
    page.keyboard.press("F8")
    assert page.evaluate(CURSOR) == 20, "F8 goes to the next finding"
    page.keyboard.press("Shift+F3")
    assert page.evaluate(CURSOR) == 14, "Shift+F3 goes back"
    # Line 20 is corrected: the next finding is the one after it, not the first of all.
    page.keyboard.press("F3")
    page.evaluate("() => document.execCommand('insertText', false, 'other')")
    page.wait_for_function("() => document.querySelectorAll('#findings .finding').length === 8", timeout=5000)
    assert page.evaluate(CURSOR) == 20, "an edit leaves the cursor where it is"
    page.keyboard.press("F3")
    assert page.evaluate(CURSOR) == 29, "F3 goes on from the cursor"
    page.select_option("#sample", "robot")
    wait_for_findings(page, 9)
    assert page.locator("#marks .row.bad u").count() == 2, "each contradiction is underlined"


def check_the_tabs(page) -> None:
    page.click("#tab-items")
    assert "No value is left: SYS-004 and SYS-003" in page.locator("#items").inner_text()
    page.locator("#items .ref", has_text="SYS-010").click()
    assert page.evaluate(CURSOR) == 32, "a requirement of an item leads to its line"
    page.click("#tab-table")
    assert page.locator("#table tbody tr").count() == 14
    page.click("#tab-view")
    assert page.locator("#view button.node").count() == 14 and page.locator("#view .thing").count() == 6
    assert page.locator("#view path.clash").count() >= 2, "a line for each contradiction"
    page.locator("#view button.node", has_text="SYS-010").first.hover()
    assert page.locator("#view .node.lit").count() >= 2, "what is linked to it stays bright"
    page.locator("#view button.node", has_text="SYS-010").first.click()
    assert page.evaluate(CURSOR) == 32, "a requirement of the view leads to its line"
    page.click("#tab-model")
    assert "abstract part Battery @tbd(" in page.locator("#model pre").inner_text()
    with page.expect_download() as download:
        page.click("#save-sysml")
    assert "package WarehouseRobot" in Path(download.value.path()).read_text("utf-8")
    page.click("#tab-findings")


def check_typing(page) -> None:
    """While somebody types, the marks are new and the cursor stays."""
    page.evaluate(TYPE, "pkg P {\n  req A \"R-1\" on Door { require\n}")
    page.wait_for_function("() => document.getElementById('counts').textContent.includes('cannot be read')", timeout=5000)
    page.evaluate(TYPE, 'pkg P {\n  /// Source: letter.\n  req A "R-1" on Door { exposes width; require width >= 0.9 [m] }\n}')
    page.wait_for_function("() => document.querySelector('#findings .good')", timeout=5000)
    # A text of somebody else runs nothing in the page.
    page.evaluate(TYPE, 'pkg P {\n  /// <img src=x onerror="window.hacked = 1">\n  req A "R-1" {}\n}')
    wait_for_findings(page, 2)
    page.click("#tab-table")
    assert page.evaluate("window.hacked") is None and page.locator("img").count() == 0
    page.click("#tab-findings")


def check_a_long_text(page) -> None:
    """300 requirements are pasted: the browser tells of each line, and the page draws once."""
    lines = [f'  req R{i} "R-{i}" on Item{i // 5} {{ require v{i % 5} >= {i}.0 [m] }}' for i in range(300)]
    page.fill("#text", "\n".join(["pkg P {", *lines, "}"]), timeout=8000)
    page.wait_for_function("() => document.getElementById('tab-table').textContent.includes('(300)')", timeout=8000)


def check_a_file(page, corrected: Path) -> None:
    page.set_input_files("#file", str(corrected))
    page.wait_for_function("() => document.querySelector('#findings .good')", timeout=5000)
    assert page.locator("#name").inner_text() == corrected.name
    page.reload()
    page.wait_for_function("() => document.querySelector('#findings .good')", timeout=10000)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("page", type=Path)
    args = parser.parse_args()
    corrected = Path(__file__).resolve().parents[1] / "examples/requirements_desk/warehouse_robot_corrected.msysml"
    errors: list[str] = []
    with sync_playwright() as p:
        own = "/opt/pw-browsers/chromium"
        browser = p.chromium.launch(executable_path=own if os.path.isfile(own) else None)
        page = browser.new_page(viewport={"width": 1400, "height": 900})
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.goto(args.page.resolve().as_uri())
        check_the_robot(page)
        check_the_tabs(page)
        check_typing(page)
        check_a_long_text(page)
        check_a_file(page, corrected)
        page.set_viewport_size({"width": 390, "height": 844})
        assert page.evaluate("document.documentElement.scrollWidth") <= 390, "wider than a phone"
        browser.close()
    if errors:
        sys.exit("\n".join(errors))
    print("the requirements page works")


if __name__ == "__main__":
    main()
