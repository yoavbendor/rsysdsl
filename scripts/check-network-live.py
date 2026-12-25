#!/usr/bin/env python3
"""Headless Chromium check for a live network page (`scripts/build-network-live.py`).

The page must start the run in its worker, draw buckets while the run goes on, end with every
bucket drawn and a verdict for each requirement, and raise no page or console errors.
A rolling page (`--rolling`) is checked by using its controls instead: load, link edit, capture,
export, stop.
Usage: check-network-live.py PAGE.html

With `--serve RSYSDSL`, a rolling page is checked behind `rsysdsl net-serve` instead (RSYSDSL is
the built binary): two sensors stream packet captures into it while an agent
(`examples/network_live/agent_control_example.py`) controls it, the page is paused until the
sensors stall, and it is reloaded mid-stream. Last, a capture is loaded through its file button.
"""

import argparse
import json
import os
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from pathlib import Path

from playwright.sync_api import sync_playwright


ROLLING_MODEL = "multicast_fanout"
MANAGED_MODEL = "managed_switch"
DOMAINS_MODEL = "ecu_logger_mipi"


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

    # The checks below are written for this model; the page may open on another.
    page.locator("#model-select").select_option(label=ROLLING_MODEL)
    page.wait_for_function(
        "() => [...document.querySelectorAll('#port-select option')].some(o => o.textContent === 'sw.p5')")
    page.locator("#live-speed").select_option("0")
    wait_time(1.0)
    # Load: at 16x two 8 Mb/s sources ask 256 Mb/s of each display's 100 Mb/s link.
    port("sw.p3")
    expect("queue (7 is served first)" in (page.locator("#port-detail").text_content() or ""), "no queue table")
    expect(drops("sw.p3") == 0, "drops at the modeled load")
    # What it sent, and where the switch received it.
    page.wait_for_function(
        """() => { const tables = [...document.querySelectorAll('#port-detail .counts')].map(t => t.textContent);
             return tables.some(t => t.includes('sent on the cable') && /data[1-9]/.test(t))
               && tables.some(t => t.includes('received at') && /sw\\.p\\d, multicast/.test(t)); }""",
        timeout=60_000)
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
    with page.expect_download(timeout=60_000) as got:
        page.locator("#export-sysml").click()
    model = Path(got.value.path()).read_text(encoding="utf-8")
    expect(": EthLink connect" in model and "to spare.eth" in model.replace("spare.eth to", "to spare.eth to"),
           "the exported SysML lacks the new cable")
    page.locator("#edit-reset").click()
    page.wait_for_function("() => !location.hash.includes('scenario')")
    page.wait_for_function("() => /running · /.test(document.getElementById('live-status')?.textContent)", timeout=60_000)
    page.locator("#live-stop").click()
    page.wait_for_function("() => /^(complete|error)/.test(document.getElementById('live-status').textContent)", timeout=60_000)
    expect((page.locator("#live-status").text_content() or "").startswith("complete"), "the run did not stop cleanly")
    expect(page.locator("#verdicts li .badge").count() > 0, "no requirement verdicts")

    # A switch with a management controller: its CPU's load and states, through a reboot.
    expect(not page.locator("#mcu-panel").is_visible(), "a controller panel without a controller")
    page.locator("#model-select").select_option(label=MANAGED_MODEL)
    page.wait_for_function("() => /running · /.test(document.getElementById('live-status')?.textContent)", timeout=60_000)
    page.locator("#live-speed").select_option("0")
    expect(page.locator("#mcu-panel").is_visible(), "no controller panel")
    # The strip under the load keeps the three states: running, writing firmware, booting.
    page.wait_for_function(
        "() => new Set([...document.querySelectorAll('#mcus rect[rx]')].map(r => r.style.fill)).size === 3",
        timeout=60_000)
    expect("port0" in (page.locator("#mcus-table").text_content() or ""), "the internal port is not shown")
    expect("MCU" in (page.locator("#topo").text_content() or ""), "no controller at the switch")

    # Two gPTP domains: a group of clock rows and table rows for each, and its time messages.
    page.locator("#model-select").select_option(label=DOMAINS_MODEL)
    page.wait_for_function("() => /running · /.test(document.getElementById('live-status')?.textContent)", timeout=60_000)
    page.locator("#live-speed").select_option("0")
    for domain in ("veh_domain", "aux_domain"):
        expect(f"gPTP domain {domain}" in (page.locator("#clocks").text_content() or ""), f"no clock rows for {domain}")
        rows = page.locator("#clocks-table tr", has_text=domain)
        expect(rows.count() > 1, f"{rows.count()} clock(s) in the table for {domain}")
        expect(rows.filter(has_text="grandmaster").count() == 1, f"{domain} does not show one grandmaster")
    port("logger_pc.eth0")
    page.wait_for_function(
        "() => /time messages.*own clock/.test(document.getElementById('port-detail').textContent)", timeout=60_000)
    return problems


def block(kind: int, body: bytes) -> bytes:
    size = struct.pack("<I", len(body) + 12)
    return struct.pack("<I", kind) + size + body + size


def option(code: int, value: bytes) -> bytes:
    return struct.pack("<HH", code, len(value)) + value + bytes(-len(value) % 4)


def pcapng_head(if_name: str) -> bytes:
    """A capture's first blocks: one Ethernet interface with nanosecond times."""
    return (block(0x0A0D0D0A, struct.pack("<IHHq", 0x1A2B3C4D, 1, 0, -1))
            + block(1, struct.pack("<HHI", 1, 0, 65535) + option(2, if_name.encode())
                    + option(9, b"\x09") + option(0, b"")))


def packet(t_ns: int, size: int) -> bytes:
    frame = (bytes.fromhex("01005e000101") + bytes.fromhex("02aabbccdd01") + b"\x08\x00").ljust(size, b"\0")
    return block(6, struct.pack("<IIIII", 0, t_ns >> 32, t_ns & 0xFFFFFFFF, size, size)
                 + frame + bytes(-size % 4))


class Sensor(threading.Thread):
    """Streams `rate` packets a second into `/ingest/<name>` until `stop()`, on the wall clock."""

    def __init__(self, host: str, name: str, rate: int, size: int):
        super().__init__(daemon=True)
        self.sock = socket.create_connection(tuple(host.split(":")))
        self.sock.sendall(f"POST /ingest/{name} HTTP/1.1\r\nHost: {host}\r\n"
                          "Transfer-Encoding: chunked\r\n\r\n".encode())
        self.send(pcapng_head("eth0"))
        self.rate, self.size = rate, size
        self.sent = 0
        self.error = None
        self.stopping = threading.Event()
        self.start()

    def send(self, data: bytes) -> None:
        self.sock.sendall(b"%x\r\n%s\r\n" % (len(data), data))

    def run(self) -> None:
        t0 = time.time_ns()
        try:
            while not self.stopping.wait(0.01):
                due = int((time.time_ns() - t0) * 1e-9 * self.rate)
                # A sensor that was held up goes on with what is current when it gets through.
                self.sent = max(self.sent, due - self.rate // 10)
                times = [t0 + n * 10**9 // self.rate for n in range(self.sent, due)]
                if times:
                    self.send(b"".join(packet(t, self.size) for t in times))
                self.sent = due
                self.last_send = time.monotonic()
            self.sock.sendall(b"0\r\n\r\n")
            answer = self.sock.recv(4096)
            if b"200 OK" not in answer:
                self.error = answer.decode("latin-1")
        except OSError as e:
            self.error = str(e)

    def held_up_for(self) -> float:
        return time.monotonic() - self.last_send

    def stop(self) -> None:
        self.stopping.set()
        self.join(10)


def wait_until(what: str, ok, seconds: float = 20.0):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        value = ok()
        if value:
            return value
        time.sleep(0.02)
    raise TimeoutError(f"never saw: {what}")


def diagnose(probes: dict) -> list[str]:
    """What each probe says, for the log of a failed run."""
    lines = []
    for name, probe in probes.items():
        try:
            lines.append(f"  {name}: {probe()}")
        except Exception as e:  # a dead page or server is itself the diagnosis
            lines.append(f"  {name}: {type(e).__name__}: {e}")
    return lines


def check_served(page, page_path: Path, rsysdsl: Path) -> list[str]:
    """Feed, control, stall and reload the page behind `net-serve`, as in the README."""
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "examples/network_live"))
    from agent_control_example import Control, ControlError

    problems = []

    def expect(ok: bool, what: str) -> None:
        if not ok:
            problems.append(what)

    token = "a+b/c="  # needs escaping in a URL
    quoted = "a%2Bb%2Fc%3D"
    server = subprocess.Popen(
        [rsysdsl, "net-serve", "--bind", "127.0.0.1:0", "--dir", str(page_path.parent),
         "--coop-coep", "--max-queue-bytes", "65536"], stdout=subprocess.PIPE, text=True)
    secured = subprocess.Popen(
        [rsysdsl, "net-serve", "--bind", "127.0.0.1:0", "--token", token], stdout=subprocess.PIPE, text=True)
    sensors = []
    try:
        host = json.loads(server.stdout.readline())["listening"]
        url = (f"http://{host}/{page_path.name}?board=0&ws=ws://{host}/ws/sim&control=ws://{host}/ws/control"
               "&feed_map=__PORT0__:replace:passthrough,__PORT1__:overlay:drop")

        def health() -> dict:
            with urllib.request.urlopen(f"http://{host}/health", timeout=5) as r:
                return json.load(r)

        def attach() -> Control:
            """An agent on the page that is open now."""
            wait_until("the page attached", lambda: health()["sim_clients"] > 0)
            return wait_until("the page answers agents", lambda: try_control(Control, ControlError, host))

        def feed() -> dict:
            return sim("feed.status")["stats"]

        # The network's own ports give the map.
        page.goto(f"http://{host}/{page_path.name}?control=ws://{host}/ws/control")
        sim = wait_until("the page answers agents", lambda: try_control(Control, ControlError, host))
        ports = [p for p in sim("get_schema")["topology"]["ports"]][:2]
        url = url.replace("__PORT0__", f"cam0={ports[0]}").replace("__PORT1__", f"cam1={ports[1]}")

        # 1. Two sensors stream into the page while an agent works on it.
        page.goto(url)
        sim = attach()
        expect(page.evaluate("() => crossOriginIsolated"), "--coop-coep did not isolate the page")
        sensors = [Sensor(host, "cam0", 2000, 200), Sensor(host, "cam1", 500, 900)]
        wait_until("frames in the run", lambda: feed()["packets_injected"] > 500)
        link = sim("get_schema")["topology"]["links"][0]
        before = sim.now_s
        for i in range(1, 6):
            changed = sim.set(f"links.{link}.bit_error_rate", i * 1e-9, expected_revision=sim.revision)
            expect(changed["restarted"] is False, "a live patch restarted the run")
        wait_until("the run goes on", lambda: sim("get_state")["now_s"] > before + 0.5)
        stats = feed()
        expect(stats["packets_dropped_unmapped"] == 0, f"unmapped frames: {stats}")
        expect(stats["watermark_ns"] < 60e9, f"the capture's wall clock got into the run: {stats}")
        expect(health()["late_frames"] == 0, f"late frames: {health()}")

        # 2. Pause: page and server fill up, and the sensors are held. Step meanwhile. Resume: all
        # of it flows again, nothing was dropped. Bigger frames than before make it fill sooner.
        sensors.append(Sensor(host, "cam0", 40_000, 1400))
        sim("pause")
        page.wait_for_function("() => document.getElementById('live-pause').textContent === 'Resume sim'")
        wait_until("a stalled sensor", lambda: sensors[2].held_up_for() > 0.5, 30)
        expect(health()["queued_bytes"] <= 65536 + 2000, f"the server's queue grew: {health()}")
        before = sim("get_state")["now_s"]
        stepped = sim("step", dt_s=0.1)
        expect(abs(stepped["now_s"] - before - 0.1) < 1e-6 or stepped["clamped_by_feed"], f"step: {stepped}")
        shown = f"{int(stepped['now_s'] / 0.05 + 1e-6) * 0.05:.2f} s simulated"
        page.wait_for_function("t => document.getElementById('live-status').textContent.includes(t)", arg=shown)
        sensors.pop().stopping.set()
        sim("set_speed", speed=0)
        sim("resume")
        wait_until("the sensors flow again", lambda: all(s.held_up_for() < 0.3 for s in sensors))
        injected = feed()["packets_injected"]
        wait_until("new frames in the run", lambda: feed()["packets_injected"] > injected + 1000)
        expect(feed()["packets_dropped_backpressure"] == 0, f"dropped frames: {feed()}")
        expect(page.locator("#live-speed").input_value() == "0", "the page does not show the agent's speed")

        # 3. Reload mid-stream: the new page decodes the rest, and agents reach it.
        page.reload()
        sim = attach()
        expect(sim("get_state")["revision"] <= 2, "an agent still reached the page before the reload")
        # The sensors were held up in step 2, so what they sent has a gap of that length, and a page in
        # real time plays the silence in real time too. As fast as possible, no wait depends on it.
        sim("set_speed", speed=0)
        wait_until("frames after the reload", lambda: feed()["packets_injected"] > 500)
        expect("error" not in (page.locator("#live-feed-status").text_content() or ""), "feed error after the reload")
        expect(feed()["packets_dropped_backpressure"] == 0, f"dropped after the reload: {feed()}")
        # A new feeder in the running page gets the headers again too.
        port = ports[0].split(".")
        sim("feed.configure", config={"ports": [{"if_name": "cam0", "node": port[0], "port": port[1]}]})
        wait_until("frames in the new feeder", lambda: feed()["packets_injected"] > 100)

        # 4. A restart by the agent starts the drawing again, and the end shows the verdicts.
        for s in sensors:
            s.stop()
            expect(s.error is None, f"sensor: {s.error}")
        sensors = []
        sim("reset")
        verdicts = len(sim("stop")["requirements"])
        page.wait_for_function("() => document.getElementById('live-status').textContent.startsWith('complete')")
        expect(page.locator("#verdicts li .badge").count() >= verdicts, "the page lacks the verdicts")

        # 5. The page escapes the token.
        shost = json.loads(secured.stdout.readline())["listening"]
        page.goto(f"http://{host}/{page_path.name}?control=ws://{shost}/ws/control&token={quoted}")
        sim = wait_until("the page got in with its token",
                         lambda: try_control(Control, ControlError, shost, f"?token={quoted}"))

        # 6. A capture from a file, larger than the feeder's queue.
        with tempfile.TemporaryDirectory() as tmp:
            capture = Path(tmp) / "drive.pcapng"
            count = 20_000
            t0 = 1_767_225_637 * 10**9
            capture.write_bytes(pcapng_head("eth7") + b"".join(packet(t0 + n * 50_000, 100) for n in range(count)))
            page.locator("#live-speed").select_option("0")
            page.locator("#live-feed-file").set_input_files(capture)
            page.wait_for_function("() => document.getElementById('live-feed-status').textContent.startsWith('loaded')")
            wait_until("the whole file in the run", lambda: feed()["packets_injected"] == count)
            expect(feed()["packets_dropped_backpressure"] == 0, f"dropped from the file: {feed()}")
        expect(sim("get_state")["speed"] == 0, "agents do not see the speed chosen on the page")
    except (TimeoutError, ControlError, OSError) as e:
        problems.append(f"{type(e).__name__}: {e}")
        problems += diagnose({
            "server": health, "feeder": feed, "run": lambda: sim("get_state"),
            "sensors held up for": lambda: [round(s.held_up_for(), 1) for s in sensors],
            "sensor errors": lambda: [s.error for s in sensors],
            "page": lambda: page.locator(".controls").first.inner_text(),
        })
    finally:
        for s in sensors:
            s.stopping.set()
        for p in (server, secured):
            p.kill()
            p.wait()
    return problems


def try_control(Control, ControlError, host: str, query: str = ""):
    """An agent connection to the page behind `host`, or None if no page is there yet."""
    try:
        sim = Control(f"ws://{host}/ws/control{query}", timeout=15)
        sim("hello")
        return sim
    except ControlError:
        return None


def report(problems: list[str], ok: str) -> int:
    for problem in problems:
        print(f"FAIL: {problem}", file=sys.stderr)
    if not problems:
        print(f"ok: {ok}")
    return 1 if problems else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("page", type=Path)
    parser.add_argument("--serve", type=Path, metavar="RSYSDSL", help="check the page behind this binary's net-serve")
    args = parser.parse_args()
    page_path = args.page.resolve()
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
        if args.serve:
            problems = check_served(page, page_path, args.serve.resolve())
            browser.close()
            return report(problems + [f"page error: {e}" for e in errors],
                          "feed, control, stall, reload, restart and file loading work behind net-serve")
        page.goto(page_path.as_uri())
        status = page.locator("#live-status")
        if page.locator("html").get_attribute("data-run-mode") == "rolling":
            page.wait_for_function("() => /running · /.test(document.getElementById('live-status').textContent)")
            problems = check_rolling(page)
            browser.close()
            return report(problems + [f"page error: {e}" for e in errors],
                          "load, capture, link edits, export, stop and the switch controller work")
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
