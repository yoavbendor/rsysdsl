"""The replay agent: plays modeler, judge and reviewer from recorded answers, so the lifecycle runs end to end
with the real tools (next.py, ratchet.py, judge.py, review.py, cargo, rsysdsl lint) and no model calls.

    modeler   copies rounds/rNN.rs over the crate's src/lib.rs and writes the round's plan.md and notes.md
    judge     reads the batch judge.py prepared: in round 1 the battery voltage is `not_stated`, all else supported
    reviewer  upholds every pending dispute with review.py rule

It runs in the project folder (lifecycle_run.py's cwd), the prompt on stdin.
"""

import json
import re
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
prompt = sys.stdin.read()
proj = Path.cwd()


def modeler(plan_or_notes: str) -> None:
    rdir = Path(re.search(rf"Write `([^`]+)/{plan_or_notes}`", prompt).group(1))
    n = int(rdir.name[1:])
    (proj / "crate/src/lib.rs").write_text((HERE / "rounds" / f"r{n:02d}.rs").read_text())
    rdir.mkdir(parents=True, exist_ok=True)
    first = (HERE / "rounds" / f"r{n:02d}.rs").read_text().splitlines()[0]
    (rdir / "plan.md").write_text(f"1. {first}\n")
    (rdir / "notes.md").write_text(f"{first}\nLists used up: no\n")
    print(f"modeler: replayed round {n}")


def judge() -> None:
    out = Path(re.search(r"`(/[^`]+judge_verdicts\.jsonl)`", prompt).group(1))
    n = int(out.parent.name[1:])
    rows = [json.loads(x) for x in (out.parent / "judge_batch.jsonl").read_text().splitlines() if x.strip()]
    verdicts = [{"id": r["id"], "verdict": "not_stated" if n == 1 and "voltage" in r["key"] else "supported",
                 "note": "replayed"} for r in rows]
    out.write_text("".join(json.dumps(v) + "\n" for v in verdicts))
    print(f"judge: {len(verdicts)} verdicts for round {n}")


def reviewer() -> None:
    review = re.search(r"python3 (\S+/review\.py) rule", prompt).group(1)
    n = re.search(r"--round (\d+)", prompt).group(1)
    for did in re.findall(r"^\[([^\]]+)\]", prompt, re.M):
        subprocess.run([sys.executable, review, "rule", str(proj), "--id", did, "--ruling", "uphold", "--note",
                        "replayed: the passage does not say it", "--round", n], check=True)
    print("reviewer: upheld")


if prompt.startswith("# Brief: one improvement round"):
    modeler("plan.md")
elif prompt.startswith("# Brief: one model-led round"):
    modeler("notes.md")
elif prompt.startswith("# Brief: judge"):
    judge()
elif prompt.startswith("You are the reviewer"):
    reviewer()
else:
    print("replay agent: unknown prompt")
    sys.exit(1)
