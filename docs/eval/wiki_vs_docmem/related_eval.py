#!/usr/bin/env python3
"""Do the wiki's `Related:` links lead to what a run missed? Offline, from the runs' own reads.

Usage: related_eval.py <corpus> <run_id>... [--wiki /dev/shm/wiki] [--logs /home/user/work/runs]

For each run: the sections its wiki_read / wiki_grep calls showed (the coverage rounds are left out: the model did
not choose them). From those sections, follow (a) the `Related:` links and (b) the links written in the text
(authored), 1 and 2 hops, and report which *target* sections each reaches: the sections that state a fact the
runs missed (TARGETS, per corpus). Also: how many sections each kind of link adds per hop (the breadth it opens),
and how many of the reached sections are in a page the run never opened (new documents) vs pages it opened.
"""
import argparse
import json
import re
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools" / "modeling_loop"))
import wiki_kb  # noqa: E402

TARGETS = {
    "apollo": {
        "SIM bay": r"scientific instrument module|\bSIM bay\b",
        "LRV": r"lunar roving vehicle|\blunar rover\b",
        "extended LM": r"extended lunar module|\bELM\b|J-mission LM|extended (stay|LM)",
    },
    "oresat": {
        "cell efficiency 30 %": r"30\s*%|30 percent",
        "16 GB eMMC": r"16\s*GB|eMMC",
        "battery 7.2 V": r"7\.2\s*V",
    },
}
LINK = re.compile(r"\[\[([^\]|]+)(?:\|[^\]]*)?\]\]")


def parse(wiki):
    """{(file, heading): {"lines": (start, end), "text": str, "related": [keys], "authored": [keys]}}."""
    secs, raw = {}, {}
    for p in wiki.pages:
        rel = wiki.rel(p)
        lines = p.read_text(encoding="utf-8").splitlines()
        heading, start, body, rlinks, alinks = p.stem, 1, [], [], []

        def close(end):
            if body or rlinks or alinks:
                secs[(rel, heading)] = {"lines": (start, end), "text": "\n".join(body)}
                raw[(rel, heading)] = (list(rlinks), list(alinks))

        for i, ln in enumerate(lines, 1):
            m = wiki_kb.HEADING.match(ln)
            if m:
                close(i - 1)
                heading, start, body, rlinks, alinks = m.group(2).strip(), i, [], [], []
            elif ln.startswith("Related: "):
                rlinks += LINK.findall(ln)
            elif not ln.startswith(">"):
                body.append(ln)
                alinks += LINK.findall(ln)
        close(len(lines))

    def key(target):
        f, heading = wiki.resolve(target)
        if f is None:
            return None
        rel = wiki.rel(f)
        h = heading.split("#")[-1].strip() if heading else None
        if h and (rel, h) in secs:
            return (rel, h)
        firsts = [k for k in secs if k[0] == rel]
        return firsts[0] if firsts else None

    cache = {}
    for k, (rl, al) in raw.items():
        secs[k]["related"] = [x for t in rl if (x := cache.setdefault(t, key(t)))]
        secs[k]["authored"] = [x for t in al if (x := cache.setdefault(t, key(t)))]
    return secs


def read_sections(wiki, secs, log):
    """The sections the run's own wiki_read / wiki_grep calls showed, and the files it opened."""
    by_file = defaultdict(list)
    for k, s in secs.items():
        by_file[k[0]].append((s["lines"], k))
    seen, files = set(), set()
    for line in (log / "agent_trace.jsonl").read_text().splitlines():
        e = json.loads(line)
        args = e.get("args") or {}
        if e.get("tool") == "wiki_read":
            out, rel, _ = wiki.read(str(args.get("path") or ""), args.get("start"), args.get("end"))
            m = re.match(r".*\(lines (\d+)-(\d+) of", out.splitlines()[0]) if rel else None
            if m:
                a, b = int(m.group(1)), int(m.group(2))
                files.add(rel)
                seen |= {k for (s, t), k in by_file[rel] if s <= b and t >= a}
        elif e.get("tool") == "wiki_grep":
            out, _ = wiki.grep(str(args.get("pattern") or ""), str(args.get("path") or ""))
            for m in re.finditer(r"^(.+?):(\d+): ", out, re.M):
                rel, n = m.group(1), int(m.group(2))
                seen |= {k for (s, t), k in by_file.get(rel, []) if s <= n <= t}
    return seen, files


def hops(secs, start, kind, n):
    frontier, reached, sizes = set(start), set(start), []
    for _ in range(n):
        nxt = {t for k in frontier for t in secs.get(k, {}).get(kind, [])} - reached
        sizes.append(len(nxt))
        reached |= nxt
        frontier = nxt
    return reached, sizes


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("corpus", choices=sorted(TARGETS))
    ap.add_argument("runs", nargs="+")
    ap.add_argument("--wiki", type=Path, default=Path("/dev/shm/wiki"))
    ap.add_argument("--logs", type=Path, default=Path("/home/user/work/runs"))
    a = ap.parse_args()
    wiki = wiki_kb.Wiki(a.wiki / a.corpus / a.corpus)
    secs = parse(wiki)
    targets = {name: {k for k, s in secs.items() if re.search(rx, s["text"], re.I)}
               for name, rx in TARGETS[a.corpus].items()}
    print(json.dumps({"sections": len(secs), "targets": {n: len(t) for n, t in targets.items()},
                      "related_links": sum(len(s["related"]) for s in secs.values()),
                      "authored_links": sum(len(s["authored"]) for s in secs.values())}))
    for run in a.runs:
        seen, files = read_sections(wiki, secs, a.logs / run)
        row = {"run": run, "read_sections": len(seen), "read_files": len(files),
               "targets_already_read": {n: len(t & seen) for n, t in targets.items()}}
        for kind in ("related", "authored"):
            for n in (1, 2):
                reached, sizes = hops(secs, seen, kind, n)
                new = reached - seen
                row[f"{kind}_{n}hop"] = {
                    "new_sections": len(new),
                    "in_unopened_files": len({k for k in new if k[0] not in files}),
                    "per_hop": sizes,
                    "targets": {name: len(t & new) for name, t in targets.items()},
                }
        print(json.dumps(row))


if __name__ == "__main__":
    main()
