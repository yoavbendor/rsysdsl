#!/usr/bin/env python3
"""Precision of Related vs authored links: a judge model rates whether each link's target section states a fact
useful for the modeling goal. Links are sampled from the sections the given runs read (related_eval.read_sections).
Usage: related_judge.py <corpus> <run_id>... [--n 60] [--seed 1] [--model claude-haiku-5-5]
Needs ANTHROPIC_API_KEY. Prints the yes-rate per kind and writes the judgements as JSON lines to stdout's end."""
import argparse, json, os, random, re, sys
from pathlib import Path
import anthropic
sys.path.insert(0, str(Path(__file__).resolve().parent))
import related_eval as ev  # noqa: E402

GOALS = {"apollo": "model the crewed Apollo flights as a product line: mission types (C, C', D, F, G, H, J), and the "
                   "spacecraft and launch-vehicle hardware each type flew (stages, CSM, LM and its variants, rover, "
                   "instrument bays), with quantities",
         "oresat": "model the OreSat CubeSat product line: the cards each satellite flies, their versions and the "
                   "quantities (power, orbit, frequencies)"}
ASK = ("Goal: {goal}.\n\nA modeler reading the section '{src}' sees a link to the section '{dst}'. Its text:\n"
       "<<<\n{text}\n>>>\nDoes this target section state a fact the modeler could use for the goal (a part, a variant, "
       "which mission or product has what, or a quantity of one)? Answer exactly YES or NO.")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("corpus"); ap.add_argument("runs", nargs="+")
    ap.add_argument("--n", type=int, default=60); ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--model", default="claude-haiku-5-5")
    ap.add_argument("--wiki", type=Path, default=Path("/dev/shm/wiki"))
    ap.add_argument("--logs", type=Path, default=Path("/home/user/work/runs"))
    a = ap.parse_args()
    wiki = ev.wiki_kb.Wiki(a.wiki / a.corpus / a.corpus)
    secs = ev.parse(wiki)
    read = set()
    for r in a.runs:
        read |= ev.read_sections(wiki, secs, a.logs / r)[0]
    rng = random.Random(a.seed)
    client = anthropic.Anthropic()
    out = {}
    for kind in ("related", "authored"):
        pairs = sorted({(s, t) for s in read for t in secs[s][kind] if t not in read})
        sample = rng.sample(pairs, min(a.n, len(pairs)))
        yes = 0
        for s, t in sample:
            text = re.sub(r"\s+", " ", secs[t]["text"]).strip()[:1500]
            msg = client.messages.create(model=a.model, max_tokens=400, messages=[{"role": "user", "content": ASK.format(
                goal=GOALS[a.corpus], src=f"{s[0][:-3]} › {s[1]}", dst=f"{t[0][:-3]} › {t[1]}", text=text)}])
            ok = "".join(b.text for b in msg.content if b.type == "text").strip().upper().startswith("YES")
            yes += ok
            print(json.dumps({"kind": kind, "src": s, "dst": t, "useful": ok}), file=sys.stderr)
        out[kind] = {"pairs": len(pairs), "sampled": len(sample), "useful": yes,
                     "rate": round(yes / max(len(sample), 1), 2)}
    print(json.dumps(out))


if __name__ == "__main__":
    main()
