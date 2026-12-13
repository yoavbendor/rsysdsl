"""Where the sources describe behaviour: passages that name model elements and say what happens.

The coverage report says which behaviour questions a model leaves open (what does it do, which states, what
order, what triggers what); this finds the passages that could answer them. A passage counts when it names at
least one model element (its terms, as gap_report finds them, plural too) and has behaviour wording of one kind
or more:

  sequence    after, then, before, followed by, once, until, first ... then, prior to, subsequently
  state       mode, state, phase, enters, exits, switches to, safe mode, standby, idle, armed, nominal
  trigger     when, if, upon, triggers, in response to, on command, as soon as, causes, initiates
  flow        sends, receives, transmits, feeds, supplies, powers, commands, signals, downlinks, routes
  control     controls, regulates, maintains, adjusts, feedback, loop, monitors, corrects, stabilizes

Ranked by how many kinds of wording a passage has, how many model elements it names, and whether the model
already cites it (a cited passage's behaviour is the cheapest to add). Domain-free.

    behaviour_finder.py MODEL.sysml WIKI [--top 15] [--kind state] [--json]
"""

from __future__ import annotations

import argparse
import json
import re
import signal
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gap_report as gr  # noqa: E402
import wiki_kb  # noqa: E402

CUES = {
    "sequence": r"\b(after|then|before|followed by|once|until|prior to|subsequently|next|finally|first)\b",
    "state": r"\b(modes?|states?|phases?|enters?|entered|exits?|switch(?:es|ed)? (?:to|into)|safe mode|standby|"
             r"idle|armed|nominal|dormant|deployed|activated|deactivated)\b",
    "trigger": r"\b(when|upon|triggers?|triggered|in response to|on command|as soon as|causes?|initiat\w+|"
               r"if the|whenever)\b",
    "flow": r"\b(sends?|receives?|transmits?|feeds?|supplies|supplied|powers?|powered|commands?|signals?|"
            r"downlinks?|uplinks?|routes?|relays?|delivers?)\b",
    "control": r"\b(controls?|controlled|regulat\w+|maintains?|adjusts?|feedback|loop|monitors?|corrects?|"
               r"stabiliz\w+|throttl\w+)\b",
}


def find(model_path: Path, wiki_dir: Path, top: int = 15, kind: str | None = None) -> list[dict]:
    model = gr.parse_model(model_path.read_text(encoding="utf-8"))
    c = gr.Corpus(wiki_kb.Wiki(wiki_dir), model, set())
    out = []
    for sec in c.sections:
        for ps in sec["passages"]:
            text = gr.prose(ps["text"])
            if len(text) < 40 or text.count("|") > 3 or re.match(r"\s*(\w[^:;]{0,40}: [^;]*; ){2}", text):
                continue  # table rows hold values, not behaviour
            kinds = {k: len(re.findall(p, text, re.I)) for k, p in CUES.items()}
            kinds = {k: v for k, v in kinds.items() if v}
            if kind and kind not in kinds or not kinds:
                continue
            names = sorted({el for el, ts in c.terms.items() for t in ts
                            if re.search(rf"\b{re.escape(t)}(?:s|es)?\b", ps["norm"])})
            if not names:
                continue
            score = len(kinds) + 0.5 * min(len(names), 4) + (1.0 if ps["cited"] else 0) + 0.1 * sum(kinds.values())
            out.append({"path": sec["path"], "line": ps["line"], "heading": sec["heading"], "kinds": sorted(kinds),
                        "elements": names, "cited": ps["cited"], "score": round(score, 2), "text": text[:400]})
    out.sort(key=lambda x: -x["score"])
    return out[:top]


def main():
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("model", type=Path)
    ap.add_argument("wiki", type=Path)
    ap.add_argument("--top", type=int, default=15)
    ap.add_argument("--kind", choices=sorted(CUES))
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    hits = find(a.model, a.wiki, a.top, a.kind)
    if a.json:
        print(json.dumps(hits, indent=1))
        return
    for h in hits:
        print(f"{h['path']} (line {h['line']}) § {h['heading']}  [{', '.join(h['kinds'])}]"
              f"{'  (cited)' if h['cited'] else ''}\n    names: {', '.join(h['elements'][:5])}\n    \"{h['text'][:260]}\"")


if __name__ == "__main__":
    main()
