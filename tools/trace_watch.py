#!/usr/bin/env python3
"""Zero-dependency folder watcher that appends Rust/SysML edits into the unified session trace JSONL.

Watches one or more directories (e.g. an out-of-source model crate AND common-parts / sysml-std
directories) using Python stdlib only — works completely offline on corporate networks.

Emits JSONL records with ``"tool": "watch"`` compatible with ``DOCMEM_TRACE_LOG`` and
``RSYSDSL_TRACE_LOG``:
  - ``watch_start`` / ``watch_stop``
  - ``file_created`` / ``file_modified`` / ``file_deleted`` (hash-debounced, with ``sha256``,
    ``bytes``, ``lines_added``, ``lines_removed``, and at ``--level 3`` a full unified diff)

Usage:
    python3 tools/trace_watch.py --log /tmp/session_trace.jsonl --level 3 \\
        ~/my_sys/my_model /path/to/common_parts
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from datetime import datetime, timezone
import difflib
import hashlib
import json
import os
from pathlib import Path
import signal
import sys
import time
import uuid

DEFAULT_EXTENSIONS = (".rs", ".sysml", ".kerml", ".toml")
DEFAULT_IGNORE_DIRS = frozenset(
    {
        "target",
        ".git",
        "node_modules",
        "__pycache__",
        ".venv",
        "venv",
        ".pytest_cache",
        ".mypy_cache",
        "dist",
        "build",
    }
)


def _now_iso() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds")


@dataclass(frozen=True)
class FileSnap:
    sha256: str
    size: int
    text: str


def _should_watch(path: Path, extensions: tuple[str, ...]) -> bool:
    name = path.name
    if name == "Cargo.toml":
        return True
    return any(name.endswith(ext) for ext in extensions)


def scan_roots(
    roots: list[Path],
    *,
    extensions: tuple[str, ...] = DEFAULT_EXTENSIONS,
    ignore_dirs: frozenset[str] = DEFAULT_IGNORE_DIRS,
    max_bytes: int = 2_000_000,
) -> dict[str, tuple[str, FileSnap]]:
    """Return ``{abs_path: (root_str, FileSnap)}`` for all matching files under ``roots``."""
    out: dict[str, tuple[str, FileSnap]] = {}
    for root in roots:
        if not root.exists():
            continue
        root_str = str(root.resolve())
        if root.is_file():
            try:
                raw = root.read_bytes()
                if len(raw) <= max_bytes:
                    out[root_str] = (
                        str(root.parent.resolve()),
                        FileSnap(
                            sha256=hashlib.sha256(raw).hexdigest(),
                            size=len(raw),
                            text=raw.decode("utf-8", errors="replace"),
                        ),
                    )
            except OSError:
                pass
            continue
        for dirpath, dirnames, filenames in os.walk(root_str):
            dirnames[:] = [d for d in dirnames if d not in ignore_dirs]
            for fn in filenames:
                p = Path(dirpath) / fn
                if not _should_watch(p, extensions):
                    continue
                try:
                    st = p.stat()
                    if st.st_size > max_bytes:
                        continue
                    raw = p.read_bytes()
                    out[str(p)] = (
                        root_str,
                        FileSnap(
                            sha256=hashlib.sha256(raw).hexdigest(),
                            size=len(raw),
                            text=raw.decode("utf-8", errors="replace"),
                        ),
                    )
                except OSError:
                    continue
    return out


def compute_diff_events(
    prev: dict[str, tuple[str, FileSnap]],
    curr: dict[str, tuple[str, FileSnap]],
    *,
    level: int = 2,
) -> list[dict]:
    """Compare two directory snapshots and return structured watch events (only on hash changes)."""
    events: list[dict] = []
    for path in sorted(set(prev) | set(curr)):
        old_entry = prev.get(path)
        new_entry = curr.get(path)
        if old_entry is None and new_entry is not None:
            root_str, snap = new_entry
            new_lines = snap.text.splitlines()
            ev: dict = {
                "event": "file_created",
                "level": 1,
                "root": root_str,
                "path": path,
                "rel_path": os.path.relpath(path, root_str),
                "sha256": snap.sha256,
                "bytes": snap.size,
                "lines_added": len(new_lines),
                "lines_removed": 0,
            }
            if level >= 3:
                ev["diff"] = "".join(
                    difflib.unified_diff(
                        [],
                        snap.text.splitlines(keepends=True),
                        fromfile="/dev/null",
                        tofile=ev["rel_path"],
                        n=2,
                    )
                )
            events.append(ev)
        elif old_entry is not None and new_entry is None:
            root_str, old_snap = old_entry
            old_lines = old_snap.text.splitlines()
            events.append(
                {
                    "event": "file_deleted",
                    "level": 1,
                    "root": root_str,
                    "path": path,
                    "rel_path": os.path.relpath(path, root_str),
                    "prev_sha256": old_snap.sha256,
                    "lines_added": 0,
                    "lines_removed": len(old_lines),
                }
            )
        elif old_entry is not None and new_entry is not None:
            _, old_snap = old_entry
            root_str, new_snap = new_entry
            if old_snap.sha256 == new_snap.sha256:
                continue
            rel = os.path.relpath(path, root_str)
            diff_lines = list(
                difflib.unified_diff(
                    old_snap.text.splitlines(keepends=True),
                    new_snap.text.splitlines(keepends=True),
                    fromfile=f"a/{rel}",
                    tofile=f"b/{rel}",
                    n=2,
                )
            )
            added = sum(1 for ln in diff_lines if ln.startswith("+") and not ln.startswith("+++"))
            removed = sum(1 for ln in diff_lines if ln.startswith("-") and not ln.startswith("---"))
            ev = {
                "event": "file_modified",
                "level": 1,
                "root": root_str,
                "path": path,
                "rel_path": rel,
                "prev_sha256": old_snap.sha256,
                "sha256": new_snap.sha256,
                "bytes": new_snap.size,
                "lines_added": added,
                "lines_removed": removed,
            }
            if level >= 3:
                ev["diff"] = "".join(diff_lines)
            events.append(ev)
    return events


def append_jsonl(log_path: Path, run_id: str, payload: dict, *, to_stderr: bool = False) -> None:
    rec = {
        "ts": _now_iso(),
        "tool": "watch",
        "run_id": run_id,
        "pid": os.getpid(),
        **payload,
    }
    log_path.parent.mkdir(parents=True, exist_ok=True)
    is_new = not log_path.exists()
    with log_path.open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(rec, ensure_ascii=False) + "\n")
    if is_new:
        try:
            os.chmod(log_path, 0o600)
        except OSError:
            pass
    if to_stderr:
        ev = payload.get("event", "")
        rel = payload.get("rel_path", "")
        print(f"[watch:trace {ev}] {rel}", file=sys.stderr, flush=True)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="trace_watch.py",
        description="Zero-dependency folder watcher appending Rust/SysML edits into a unified JSONL trace log.",
    )
    ap.add_argument("paths", nargs="+", type=Path, help="model and common-parts directories to watch")
    ap.add_argument(
        "--log",
        type=Path,
        default=Path(os.environ.get("RSYSDSL_TRACE_LOG") or os.environ.get("DOCMEM_TRACE_LOG") or "/tmp/session_trace.jsonl"),
        help="shared JSONL trace file (defaults to RSYSDSL_TRACE_LOG / DOCMEM_TRACE_LOG / /tmp/session_trace.jsonl)",
    )
    ap.add_argument("--level", type=int, default=3, choices=(1, 2, 3), help="1-2 = metadata+line counts, 3 = +unified diff (default: 3)")
    ap.add_argument("--interval", type=float, default=0.4, help="poll interval in seconds (default: 0.4)")
    ap.add_argument("--ext", default=",".join(DEFAULT_EXTENSIONS), help="comma-separated file extensions to watch")
    ap.add_argument("--stderr", action="store_true", help="mirror compact change lines to stderr")
    args = ap.parse_args(argv)

    exts = tuple(e.strip() if e.strip().startswith(".") else "." + e.strip() for e in args.ext.split(",") if e.strip())
    roots = [p.expanduser() for p in args.paths]
    run_id = uuid.uuid4().hex[:12]

    stop = False

    def _handle_sig(_signum, _frame):
        nonlocal stop
        stop = True

    signal.signal(signal.SIGINT, _handle_sig)
    signal.signal(signal.SIGTERM, _handle_sig)

    prev = scan_roots(roots, extensions=exts)
    append_jsonl(
        args.log,
        run_id,
        {
            "event": "watch_start",
            "level": 1,
            "roots": [str(r.resolve()) for r in roots],
            "initial_files": len(prev),
            "trace_level": args.level,
            "interval_s": args.interval,
        },
        to_stderr=args.stderr,
    )

    try:
        while not stop:
            time.sleep(max(0.05, args.interval))
            curr = scan_roots(roots, extensions=exts)
            for ev in compute_diff_events(prev, curr, level=args.level):
                append_jsonl(args.log, run_id, ev, to_stderr=args.stderr)
            prev = curr
    finally:
        append_jsonl(args.log, run_id, {"event": "watch_stop", "level": 1}, to_stderr=args.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
