#!/usr/bin/env python3
"""A minimal client for the simulator's JSON control protocol, for scripts and AI agents.

The same commands work on a native run and on a page in the browser; only the address differs:

    unix:/tmp/sim.sock            rsysdsl net-sim ... --control unix:/tmp/sim.sock
    tcp:127.0.0.1:7777            rsysdsl net-sim ... --control tcp:127.0.0.1:7777
    ws://127.0.0.1:8765/ws/control   rsysdsl net-serve, with a page attached (?token=... if set)

Run it to see one round: read the schema, pause, try a patch, apply it, step, set the speed and
resume. Import `Control` to write your own. It needs only the Python standard library.
"""

import argparse
import base64
import json
import os
import socket
import struct
import sys
from urllib.parse import urlsplit


class ControlError(Exception):
    """The simulator refused a command; `code` says why (e.g. `structural_change_required`)."""

    def __init__(self, error: dict):
        super().__init__(f"{error['code']}: {error['message']}")
        self.code = error["code"]
        self.detail = error.get("detail")


class LineTransport:
    """`net-sim --control unix:|tcp:`: one JSON object per line."""

    def __init__(self, sock: socket.socket):
        self.sock = sock
        self.lines = sock.makefile("r", encoding="utf-8")

    def send(self, text: str) -> None:
        self.sock.sendall(text.encode() + b"\n")

    def receive(self) -> str:
        line = self.lines.readline()
        if not line:
            raise ConnectionError("the simulator closed the connection")
        return line


class WebSocketTransport:
    """`net-serve` `/ws/control`: one JSON object per text message (RFC 6455, client side)."""

    def __init__(self, url: str, timeout: float):
        parts = urlsplit(url)
        if parts.scheme != "ws":
            raise ValueError("only ws:// is supported")
        self.sock = socket.create_connection((parts.hostname, parts.port or 80), timeout)
        path = (parts.path or "/") + (f"?{parts.query}" if parts.query else "")
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall(
            f"GET {path} HTTP/1.1\r\nHost: {parts.netloc}\r\nUpgrade: websocket\r\n"
            f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n"
            "Sec-WebSocket-Version: 13\r\n\r\n".encode())
        self.file = self.sock.makefile("rb")
        status = self.file.readline().decode("latin-1")
        while self.file.readline().strip():
            pass
        if " 101 " not in status:
            raise ConnectionError(f"no WebSocket at {parts.netloc}{parts.path}: {status.strip()}")

    def _frame(self, opcode: int, payload: bytes) -> None:
        n = len(payload)
        size = bytes([0x80 | n]) if n < 126 else b"\xfe" + struct.pack(">H", n) if n < 65536 \
            else b"\xff" + struct.pack(">Q", n)
        mask = os.urandom(4)
        masked = bytes(b ^ mask[i & 3] for i, b in enumerate(payload))
        self.sock.sendall(bytes([0x80 | opcode]) + size + mask + masked)

    def _read(self, n: int) -> bytes:
        data = self.file.read(n)
        if len(data) < n:
            raise ConnectionError("the server closed the connection")
        return data

    def send(self, text: str) -> None:
        self._frame(1, text.encode())

    def receive(self) -> str:
        # The server sends every message in one unmasked frame.
        while True:
            opcode, size = self._read(2)
            if size == 126:
                size, = struct.unpack(">H", self._read(2))
            elif size == 127:
                size, = struct.unpack(">Q", self._read(8))
            payload = self._read(size)
            if opcode & 15 == 1:
                return payload.decode()
            if opcode & 15 == 8:
                raise ConnectionError("the server closed the connection")
            if opcode & 15 == 9:
                self._frame(10, payload)


class Control:
    """A control connection. `sim("step", dt_s=0.01)` returns the command's result."""

    def __init__(self, address: str, actor: str = "agent", timeout: float = 30.0):
        if address.startswith("unix:"):
            sock = socket.socket(socket.AF_UNIX)
            sock.settimeout(timeout)
            sock.connect(address[len("unix:"):])
            self.transport = LineTransport(sock)
        elif address.startswith("tcp:"):
            host, port = address[len("tcp:"):].rsplit(":", 1)
            self.transport = LineTransport(socket.create_connection((host, int(port)), timeout))
        else:
            self.transport = WebSocketTransport(address, timeout)
        self.actor = actor
        self.count = 0
        self.events: list[dict] = []  # what `subscribe` asked for (native runs)
        self.revision = 0
        self.now_s = 0.0

    def __call__(self, op: str, **args):
        self.count += 1
        request_id = f"{self.actor}-{self.count}"
        self.transport.send(json.dumps({"v": 1, "id": request_id, "actor": self.actor, "op": op, **args}))
        while True:
            reply = json.loads(self.transport.receive())
            if "event" in reply:
                self.events.append(reply)
                continue
            if reply["id"] not in (request_id, ""):
                continue  # the answer to a command that timed out
            self.revision = reply.get("revision", self.revision)
            self.now_s = reply.get("now_s", self.now_s)
            if not reply["ok"]:
                raise ControlError(reply["error"])
            return reply.get("result")

    def set(self, path: str, value, **options):
        """Change one setting, e.g. `links.trunk.bit_error_rate`."""
        return self("patch", ops=[{"op": "set", "path": path, "value": value}], **options)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("address", help="unix:PATH, tcp:HOST:PORT or ws://HOST:PORT/ws/control")
    parser.add_argument("--link", help="the link to disturb (default: the first one)")
    parser.add_argument("--bit-error-rate", type=float, default=1e-6)
    parser.add_argument("--step", type=float, default=0.1, metavar="S", help="simulated seconds to step")
    parser.add_argument("--speed", type=float, default=1.0, help="speed to resume at (0: as fast as possible)")
    parser.add_argument("--stop", action="store_true", help="end the run and print the verdicts")
    args = parser.parse_args()

    try:
        sim = Control(args.address)
        schema = sim("get_schema")
        link = args.link or schema["topology"]["links"][0]
        path = f"links.{link}.bit_error_rate"
        print(f"{sim('get_state')['system']}: {len(schema['topology']['links'])} links, "
              f"{len(schema['live_editable'])} kinds of settings can change while it runs")

        sim("pause")
        # A dry run tells whether the change is possible and needs a restart. The revision makes
        # the change fail if another agent got in between.
        plan = sim.set(path, args.bit_error_rate, dry_run=True)
        print(f"{path} = {args.bit_error_rate:g}: restart needed: {plan['requires_restart']}")
        sim.set(path, args.bit_error_rate, expected_revision=sim.revision)

        before = sim.now_s
        step = sim("step", dt_s=args.step)
        held = " (held by the feed)" if step["clamped_by_feed"] else ""
        print(f"stepped {before:.3f} s -> {step['now_s']:.3f} s{held}")

        sim("set_speed", speed=args.speed)
        sim("resume")
        state = sim("get_state")
        print(f"running at speed {state['speed']:g}, revision {state['revision']}")
        if args.stop:
            for verdict in sim("stop")["requirements"]:
                print(f"{'pass' if verdict['pass'] else 'FAIL'}  {verdict['id']}")
    except (ControlError, OSError) as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
