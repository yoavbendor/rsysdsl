"""What the sources say an element has that the model does not: passages with composition wording whose listed
things are nowhere in the model.

The coverage report asks "what is it made of?" of every part; this finds the passages that answer it. A passage
counts when it names a model element (or the model cites it) and says what something has:

  has, have, with, uses, includes, contains, consists of, comprises, equipped with, carries, made of, built-in,
  on board

The phrases after that wording (to the end of the sentence, split at commas, semicolons and "and") are kept when
at least half of their content words are not in the model. They are candidates (a part, a port, or a value of a part), not facts:
read the passage. Ranked by how many new phrases a passage lists, whether the model cites it, and how many model
elements it names. Domain-free.

    part_finder.py MODEL.sysml WIKI [--top 15] [--json]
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

CUE = re.compile(r"\b(?:has|have|having|with|uses?|using|includes?|including|contains?|consists? of|comprises?|"
                 r"equipped with|carr(?:y|ies)|made (?:up )?of|built-in|on ?board)\b", re.I)
SPLIT = re.compile(r",|;|\band\b|\bor\b|\bplus\b", re.I)
WORD = re.compile(r"[a-z0-9][a-z0-9-]{2,}")
STOP = gr.STOP | set("""about our we us you your they them some each other more most very just only all any every
such like well both its it's that's lot lots thing things way ways part parts system systems board boards card
cards here there done work works working status""".split())


def phrases(sentence: str) -> list[str]:
    out = []
    for m in CUE.finditer(sentence):
        tail = sentence[m.end():]
        tail = re.split(r"[.!?:()]|\b(?:that|which|who|to|so|because|while|where)\b", tail)[0]
        for p in SPLIT.split(tail):
            p = re.sub(r"\s+", " ", p).strip(" -*_`\"'")
            if 2 < len(p) <= 60 and len(p.split()) <= 7:
                out.append(p)
    return out


def _names(c, ntext: str) -> list[str]:
    return sorted({el for el, ts in c.terms.items() for t in ts if re.search(rf"\b{re.escape(t)}(?:s|es)?\b", ntext)})


def find(model_path: Path, wiki_dir: Path, top: int = 15) -> list[dict]:
    model = gr.parse_model(model_path.read_text(encoding="utf-8"))
    c = gr.Corpus(wiki_kb.Wiki(wiki_dir), model, set())
    known = set(WORD.findall(c.model_norm)) | {w for ws in c.terms.values() for t in ws for w in t.split()}
    known |= {w.lower() for ident in re.findall(r"\b[A-Za-z]\w+", model["text"]) for w in gr.camel_words(ident)}
    out = []
    for sec in c.sections:
        for i, ps in enumerate(sec["passages"]):
            text = gr.prose(ps["text"])
            if len(text) < 30 or text.count("|") > 3 or '"header"' in ps["text"]:
                continue
            new = []
            prev = gr.norm(gr.prose(sec["passages"][max(i - 1, 0)]["text"]))[:200]
            about = ps["cited"] or _names(c, gr.norm(sec["heading"]) + " " + prev)
            for sentence in re.split(r"(?<=[.!?])\s+", text):
                if not (about or _names(c, gr.norm(sentence))):
                    continue  # what a sentence naming a model element (or a passage about one) says it has
                for p in phrases(sentence):
                    words = [w for w in WORD.findall(p.lower()) if w not in STOP]
                    unknown = [w for w in words if w not in known and w.rstrip("s") not in known]
                    if words and 2 * len(unknown) >= len(words) and p not in new:
                        new.append(p)
            if not new:
                continue
            names = _names(c, ps["norm"])
            score = min(len(new), 5) + (3.0 if ps["cited"] else 0) + (1.0 if about else 0) + 0.5 * min(len(names), 4)
            out.append({"path": sec["path"], "line": ps["line"], "heading": sec["heading"], "new": new,
                        "elements": names, "cited": ps["cited"], "score": round(score, 2), "text": text[:400]})
    out.sort(key=lambda x: -x["score"])
    return out[:top]


def main():
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("model", type=Path)
    ap.add_argument("wiki", type=Path)
    ap.add_argument("--top", type=int, default=15)
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    hits = find(a.model, a.wiki, a.top)
    if a.json:
        print(json.dumps(hits, indent=1))
        return
    for h in hits:
        print(f"{h['path']} (line {h['line']}) § {h['heading']}{'  (cited)' if h['cited'] else ''}\n"
              f"    names: {', '.join(h['elements'][:5]) or '-'}\n    not in the model: {'; '.join(h['new'][:6])}\n"
              f"    \"{h['text'][:260]}\"")


if __name__ == "__main__":
    main()
