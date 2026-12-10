"""Report a long modeling run's advance from its `progress.jsonl` (one line per write, written by the loop):
does it keep improving, go round in a loop (a file state it had before), or level out (metrics flat)?
Usage: progress_report.py <run_log_dir> [--crate DIR --score-every N] [--plateau K]
With --crate, every Nth snapshot is emitted in a scratch copy of the crate and scored against cards.csv."""
import argparse, json, re, shutil, subprocess, sys, tempfile
from pathlib import Path

CARDS = Path("/home/user/docmem/docs/eval/2026-12-06-product-corpora/harness/oresat_cards.py")
CONFIGS = Path("/home/user/work/oresat/oresat-configs/oresat_configs")
KEYS = ("valued", "tbds", "sources", "parts")


def score_snapshot(crate: Path, snap: Path, work: Path) -> float | None:
    for f in snap.glob("*.rs"):
        shutil.copy(f, work / "src" / f.name)
    toml = (work / "Cargo.toml").read_text()
    name = re.search(r'name\s*=\s*"(emit-[^"]+)"', toml).group(1)
    out = work / "snap.sysml"
    r = subprocess.run(["cargo", "run", "-q", "--manifest-path", str(work / "Cargo.toml"), "--bin", name, "--",
                        "-o", str(out), "--omit-std"], capture_output=True, text=True,
                       env={**__import__("os").environ, "CARGO_TARGET_DIR": str(crate / "target"),
                            "CARGO_PROFILE_DEV_DEBUG": "0"})
    if r.returncode != 0:
        return None
    s = subprocess.run([sys.executable, str(CARDS), str(out), str(CONFIGS)], capture_output=True, text=True)
    return json.loads(s.stdout)["card_count_f1"] if s.returncode == 0 else None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("log_dir", type=Path)
    ap.add_argument("--crate", type=Path)
    ap.add_argument("--score-every", type=int, default=10)
    ap.add_argument("--plateau", type=int, default=15, help="writes with no metric change that count as a plateau")
    a = ap.parse_args()
    rows = [json.loads(l) for l in (a.log_dir / "progress.jsonl").read_text().splitlines() if l.strip()]
    if not rows:
        print("no writes yet"); return
    f1 = {}
    if a.crate:
        work = Path(tempfile.mkdtemp(prefix="snapscore-"))
        shutil.copytree(a.crate, work, ignore=shutil.ignore_patterns("target"), dirs_exist_ok=True)
        for r in rows:
            if r["check_ok"] and (r["write"] % a.score_every == 0 or r is rows[-1]):
                f1[r["write"]] = score_snapshot(a.crate, a.log_dir / "snapshots" / f"{r['write']:04d}", work)
        shutil.rmtree(work, ignore_errors=True)
    print("| write | step | $ | phase | check | valued | TBDs | sources | parts | card F1 | note |")
    print("|---|---|---|---|---|---|---|---|---|---|---|")
    last_change, flat, longest, repeats = rows[0], 0, (0, 0, 0), []
    prev = None
    for r in rows:
        note = ""
        if r.get("seen_at_write") and r["seen_at_write"] != r["write"] - 1:
            note = f"same files as write {r['seen_at_write']}"
            repeats.append(r["write"])
        cur = tuple(r[k] for k in KEYS)
        if prev is not None and cur == prev:
            flat += 1
        else:
            flat, last_change = 0, r
        if flat > longest[0]:
            longest = (flat, r["write"] - flat, r["write"])
        prev = cur
        show = r is rows[0] or r is rows[-1] or r["write"] in f1 or note or r["write"] % 10 == 0
        if show:
            print(f"| {r['write']} | {r['step']} | {r['usd']} | {r['phase']} | {'ok' if r['check_ok'] else 'FAIL'} | "
                  f"{r['valued']} | {r['tbds']} | {r['sources']} | {r['parts']} | {f1.get(r['write'], '')} | {note} |")
    fails = sum(1 for r in rows if not r["check_ok"])
    tail_fails = 0
    for r in reversed(rows):
        if r["check_ok"]:
            break
        tail_fails += 1
    print()
    print(f"writes {len(rows)}, steps {rows[-1]['step']}, ${rows[-1]['usd']}; failed checks {fails} "
          f"(last {tail_fails} in a row)")
    print(f"metrics last changed at write {last_change['write']} (step {last_change['step']}); "
          f"longest flat stretch {longest[0]} writes ({longest[1]}-{longest[2]})")
    print(f"returned to an earlier file state {len(repeats)} times" + (f" (writes {repeats[:12]})" if repeats else ""))
    verdict = ("LOOP: keeps returning to earlier file states" if len(repeats) >= 3 and len(repeats) * 4 >= len(rows[-20:])
               else "PLATEAU: no metric change for the last %d writes" % flat if flat >= a.plateau
               else "STUCK: the last %d checks failed" % tail_fails if tail_fails >= a.plateau
               else "ADVANCING (or finished)")
    print("verdict:", verdict)


if __name__ == "__main__":
    main()
