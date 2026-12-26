"""What next? Read a modeling project's state and print its stage, what blocks it and the exact next command.

A project is a directory PROJ that holds the model crate and the loop's records (ratchet.py lays it out):

    PROJ/crate/            the rsysdsl crate (scaffold it with `rsysdsl new NAME --dir PROJ/crate`)
    PROJ/config.json       written by `ratchet.py init` when the first model becomes round 0
    PROJ/rounds/rNN/       one folder per round: plan.md, notes.md (modeler), decision.json (ratchet),
                           judge_batch.md, judge_verdicts.jsonl, judge.json (judge)
    PROJ/disputes.jsonl    facts the judge found unsupported

The stages (`.agents/skills/rsysdsl-modeling/LIFECYCLE.md`):

  1 start        no crate yet: decide product line or single product, scaffold the crate
  2 first model  a crate, no round 0: build the whole model once, until it passes the gates; then `ratchet init`
  3 improve      rounds: modeler -> ratchet -> judge -> reviewer, until the stop rule holds
  4 done         the stop rule holds: the wiki has nothing more the tools can find, or two rounds added nothing

    next.py PROJ [--wiki WIKI] [--no-build] [--json]
"""

from __future__ import annotations

import argparse
import json
import os
import re
import signal
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import review as rv  # noqa: E402

T = Path(__file__).resolve().parent
ROOT = T.parents[1]
SKILL = ROOT / ".agents/skills/rsysdsl-modeling"
LIFECYCLE = SKILL / "LIFECYCLE.md"
RS = os.environ.get("RSYSDSL_BIN", str(ROOT / "target/release/rsysdsl"))
GROWTH = ("true values", "structure and behaviour facts", "requirements")
USED_UP = re.compile(r"^\s*lists used up:\s*yes\b", re.I | re.M)


def emit_bin(crate: Path) -> str | None:
    """The crate's emit binary (`[[bin]] name = "emit-..."` in Cargo.toml)."""
    toml = crate / "Cargo.toml"
    if not toml.exists():
        return None
    m = re.search(r'\[\[bin\]\][^\[]*?name\s*=\s*"([^"]+)"', toml.read_text())
    return m.group(1) if m else None


def rounds(proj: Path) -> list[Path]:
    return sorted(d for d in (proj / "rounds").glob("r[0-9][0-9]") if d.is_dir())


def decision(rdir: Path) -> dict | None:
    p = rdir / "decision.json"
    return json.loads(p.read_text()) if p.exists() else None


def grew(dec: dict | None) -> bool:
    """A round grew the model: more true values, structure/behaviour facts, or requirements (accepted rounds only)."""
    if not dec or dec.get("decision") != "accepted":
        return False
    return any(p.startswith(GROWTH) for p in dec.get("progress", []))


CHECKED_KINDS = ("conflict", "read_unused", "named_value", "pipe_table")


def finder_values(rdir: Path) -> list[dict]:
    """The value gaps the finders list for a round's model (gap_report.py --values, the kinds a modeler can act on)."""
    import gap_report as gr  # noqa: PLC0415
    if not (rdir / "model.sysml").exists():
        return []
    proj = rdir.parents[1]
    cfg = json.loads((proj / "config.json").read_text())
    log = proj / "gap_decisions.jsonl"  # decided gaps (harvest.py decide) are addressed, whichever round decided them
    return [g for g in gr.report(rdir / "model.sysml", Path(cfg["wiki"]), [], log if log.exists() else None)
            if g["kind"] in CHECKED_KINDS]


def finder_reqs(rdir: Path) -> list[dict]:
    """Open, non-superseded requirement candidates from req_finder.py for a round's model."""
    import req_finder as rf  # noqa: PLC0415
    model = rdir / "model.sysml"
    if not model.exists():
        return []
    proj = rdir.parents[1]
    cfg_path = proj / "config.json"
    if not cfg_path.exists():
        return []
    cfg = json.loads(cfg_path.read_text())
    wiki = cfg.get("wiki")
    if not wiki or not Path(wiki).is_dir():
        return []
    log = proj / "gap_decisions.jsonl"
    res = rf.find(model, Path(wiki), log if log.exists() else None, top=50, patterns=cfg.get("req_id_patterns"))
    return [it for it in res["items"] if not it.get("superseded")]


def unaddressed(rdir: Path, gaps: list[dict], top: int = 10, min_score: float = 0.5) -> list[str]:
    """The finders' strongest value gaps that the round's plan and notes never mention (`Page.md (line N)`)."""
    text = "".join((rdir / f).read_text() for f in ("plan.md", "notes.md") if (rdir / f).exists())
    out = []
    for g in sorted(gaps, key=lambda g: -g["score"])[:top]:
        e = g["evidence"][0]
        if g["score"] >= min_score and not re.search(rf"{re.escape(e['path'])}\W{{0,4}}line\s*{e['line']}\b", text):
            out.append(f"{e['path']} (line {e['line']})")
    return out


def unaddressed_reqs(rdir: Path, reqs: list[dict], top: int = 10) -> list[str]:
    """Open non-superseded requirements from req_finder that the round's plan and notes never mention."""
    text = "".join((rdir / f).read_text() for f in ("plan.md", "notes.md") if (rdir / f).exists())
    out = []
    for item in [r for r in reqs if not r.get("superseded")][:top]:
        mentioned_path = bool(re.search(rf"{re.escape(item['path'])}\W{{0,4}}line\s*{item['line']}\b", text))
        wid = item.get("id")
        if wid:
            mentioned_id = bool(re.search(rf"(?<![A-Za-z0-9_-]){re.escape(wid)}(?![A-Za-z0-9_])", text, re.I))
            if not (mentioned_id or mentioned_path):
                out.append(f"{wid} ({item['path']} line {item['line']})")
        elif not mentioned_path:
            out.append(f"{item['path']} (line {item['line']})")
    return out


def stop_rule(proj: Path, value_gaps=finder_values, req_gaps=finder_reqs) -> dict:
    """Stop when, over the last two improvement rounds, either the modeler found every finder list used up both
    times, or nothing new and true was added and no dispute is open. Coverage is not a stop signal: it is a ratio
    and falls as elements are added."""
    done = [d for d in rounds(proj) if d.name != "r00" and decision(d)]
    last2 = done[-2:]
    open_disputes = [r for r in rv.read(proj) if r.get("status", "open") == "open"]
    claimed = [d for d in last2 if (d / "notes.md").exists() and USED_UP.search((d / "notes.md").read_text())]
    # a claim holds only if the round's notes or plan address the finders' strongest value gaps and open requirements
    left_vals = {d.name: unaddressed(d, value_gaps(d)) for d in claimed} if len(claimed) == 2 else {}
    left_reqs = {d.name: unaddressed_reqs(d, req_gaps(d)) for d in claimed} if len(claimed) == 2 else {}
    used_up = [d.name for d in claimed if not left_vals.get(d.name) and not left_reqs.get(d.name)]
    no_growth = [d.name for d in last2 if not grew(decision(d))]
    res = {"rounds_checked": [d.name for d in last2], "lists_used_up": used_up, "no_growth": no_growth,
           "open_disputes": len(open_disputes), "stop": False, "why": ""}
    if len(last2) < 2:
        res["why"] = "fewer than two improvement rounds"
    elif len(used_up) == 2:
        res.update(stop=True, why=f"the modeler found every finder list used up in {used_up[0]} and {used_up[1]}")
    elif len(no_growth) == 2 and not open_disputes:
        res.update(stop=True, why=f"{no_growth[0]} and {no_growth[1]} added no true value, structure/behaviour "
                                  "fact, or requirement, and no dispute is open")
    elif any(left_vals.values()) or any(left_reqs.values()):
        parts = []
        if any(left_vals.values()):
            parts.append("the finders still list " + "; ".join(
                f"{k}: {', '.join(v[:3])}" for k, v in left_vals.items() if v))
        if any(left_reqs.values()):
            parts.append("req_finder still lists open requirements: " + "; ".join(
                f"{k}: {', '.join(v[:3])}" for k, v in left_reqs.items() if v))
        res["why"] = "'Lists used up' was claimed, but " + " and ".join(parts)
    else:
        res["why"] = "the last two rounds still found or added something"
    return res


def _state(stage: str, title: str, blockers: list[str], commands: list[str], **extra) -> dict:
    return {"stage": stage, "title": title, "blockers": blockers, "next": commands, **extra}


def stage_start(proj: Path, wiki: str) -> dict:
    name = re.sub(r"\W+", "_", proj.resolve().name).strip("_").lower() or "model"
    return _state("1", "start: no crate yet", [f"{proj}/crate does not exist"], step="start", commands=[
        f"read {LIFECYCLE} (Stage 1); a modeler doing Stages 1-2 works from {SKILL}/lifecycle/BRIEF_FIRST.md "
        f"(lifecycle/RULES.md goes where it says <RULES>)",
        f"read the wiki's main pages under {wiki} and write {proj}/survey.md",
        "several products sharing parts (versions, variants, missions)? then a product line:",
        f"  {RS} new {name} --product-line --dir {proj}/crate   # and write {proj}/crate/PRODUCT_TABLE.md",
        "one product:",
        f"  {RS} new {name} --dir {proj}/crate",
        f"python3 {T}/next.py {proj} --wiki {wiki}"])


def stage_first(proj: Path, wiki: str, build: bool) -> dict:
    binary = emit_bin(proj / "crate") or "<emit-binary>"
    init = f"python3 {T}/ratchet.py init {proj} --bin {binary} --wiki {wiki}"
    if not build:
        return _state("2", "first model: build the whole model once", ["not checked (--no-build)"],
                      [f"follow {LIFECYCLE} (Stage 2), then: {init}"], step="first", init=init)
    import ratchet as rt  # noqa: PLC0415 (cargo and lint only when asked)
    m = rt.measure(proj, proj / "first", {"bin": binary, "wiki": wiki, "profile": "balanced"})
    blockers = rt.first_model_blockers(m, proj / "crate")
    log = m.get("build_log") or m.get("lint_log") or ""
    if blockers:
        mm = proj / "first/model.sysml"
        return _state("2", "first model: build the whole model once", blockers, [
            f"fix them in {proj}/crate (Stage 2 of {LIFECYCLE}); the checks, on the model this next.py run emitted "
            "(an edit to the crate shows there only after the next next.py run):",
            f"  python3 {T}/truth.py {mm} {wiki}",
            f"  {rt.RSYSDSL} lint --files {mm} --strict --format markdown",
            f"python3 {T}/next.py {proj} --wiki {wiki}"], log=log[-1200:], step="first", init=init)
    return _state("2", "first model: ready to become round 0", [], [
        "check the Stage 2 exit list in LIFECYCLE.md (every product and major part of the wiki is in the skeleton), then "
        "(with --simulate when the model is to be simulated: one round more, that makes it run):",
        init], metrics={"values": m["truth"]["values"], "facts": m["n_facts"]}, step="first_ready", init=init)


def focus(proj: Path) -> Path | None:
    """What the next round is about: what the system does, until a round is kept; then, in a project whose model is to
    be simulated (`"simulate": true` in config.json), making it run, until one more is kept; then the lists alone."""
    kept = sum((decision(r) or {}).get("decision") not in (None, "rejected") for r in rounds(proj) if r.name != "r00")
    cfg = proj / "config.json"
    topics = ["BEHAVIOUR.md"]
    if cfg.exists() and json.loads(cfg.read_text()).get("simulate"):
        topics.append("RUN.md")
    return SKILL / "lifecycle" / topics[kept] if kept < len(topics) else None


def _round_cmds(proj: Path, n: int, cfg: dict) -> list[str]:
    brief = SKILL / "lifecycle/BRIEF_ROUND.md"
    import ratchet as rt  # noqa: PLC0415
    about = focus(proj)
    about = f"{about} (its text)" if about else "nothing"
    return [f"give a modeler {brief} with <RULES>={brief.parent / 'RULES.md'} (its text) <FOCUS>={about} "
            f"<PROJ>={proj} <N>={n} "
            f"<WIKI>={cfg['wiki']} <RSYSDSL>={ROOT} <RSYSDSL_BIN>={RS} <CARGO_TARGET>={rt.cargo_target(proj)} "
            f"<BIN>={cfg['bin']} <K>=8; it writes rounds/r{n:02d}/plan.md and notes.md, and records the finder "
            f"items it decides not to model in {proj}/gap_decisions.jsonl (harvest.py decide)",
            f"python3 {T}/next.py {proj}"]


def stage_round(proj: Path, rdir: Path, cfg: dict) -> dict | None:
    """The next step inside the latest round folder, or None when the round is finished."""
    n = int(rdir.name[1:])
    dec = decision(rdir)
    if dec is None:
        if not (rdir / "notes.md").exists():
            return _state("3", f"improve: round {n}, modeler", [], _round_cmds(proj, n, cfg), step="modeler", round=n)
        return _state("3", f"improve: round {n}, ratchet", [], [f"python3 {T}/ratchet.py round {proj} {n}"],
                      step="ratchet", round=n)
    if dec["decision"] == "rejected":
        return None
    batch, verdicts = rdir / "judge_batch.md", rdir / "judge_verdicts.jsonl"
    if not batch.exists():
        return _state("3", f"improve: round {n}, judge (prepare)", [], [f"python3 {T}/judge.py prepare {proj} {n}"],
                      step="judge_prepare", round=n)
    if not verdicts.exists():
        return _state("3", f"improve: round {n}, judge", [], [
            f"give a second reader (not the modeler) {SKILL}/lifecycle/BRIEF_JUDGE.md with <BATCH>={batch} "
            f"<OUT>={verdicts}", f"python3 {T}/next.py {proj}"], step="judge", round=n, batch=str(batch),
            out=str(verdicts))
    if not (rdir / "judge.json").exists():
        return _state("3", f"improve: round {n}, judge (apply)", [], [f"python3 {T}/judge.py apply {proj} {n}"],
                      step="judge_apply", round=n)
    pend = rv.pending(proj, n)
    if pend:
        return _state("3", f"improve: round {n}, reviewer", [f"{len(pend)} disputes need a ruling"], [
            f"python3 {T}/review.py list {proj}",
            f"per dispute, read its passage: python3 {T}/review.py rule {proj} --id <ID> --ruling overrule|uphold "
            f"--note \"<why>\" --round {n}"], step="reviewer", round=n, disputes=[d.get("id") for d in pend])
    return None


def where(proj: Path, wiki: str | None = None, build: bool = True, no_stop: bool = False) -> dict:
    """The stage and the next step. `no_stop`: never `done`, a new round follows every finished one (to measure where
    growth ends, not to decide it)."""
    cfg_p = proj / "config.json"
    if cfg_p.exists():
        cfg = json.loads(cfg_p.read_text())
    else:
        wiki = wiki or "<WIKI>"
        if not (proj / "crate" / "Cargo.toml").exists():
            return stage_start(proj, wiki)
        return stage_first(proj, wiki, build)
    rs = rounds(proj)
    st = stage_round(proj, rs[-1], cfg)
    if st:
        return st
    rule = stop_rule(proj)
    n = int(rs[-1].name[1:]) + 1
    if rule["stop"] and not no_stop:
        return _state("4", "done: the stop rule holds", [], [
            f"the model is as full as the wiki and the tools allow ({rule['why']})",
            "new pages in the wiki, or a new finder: run another round",
            f"  python3 {T}/next.py {proj}   # after adding rounds/r{n:02d}/"], stop=rule, step="done")
    (proj / "rounds" / f"r{n:02d}").mkdir(parents=True, exist_ok=True)
    return _state("3", f"improve: round {n}, modeler", [], _round_cmds(proj, n, cfg), stop=rule, step="modeler", round=n)


def render(st: dict) -> str:
    out = [f"stage {st['stage']} -- {st['title']}"]
    if st["blockers"]:
        out += ["blocked by:"] + [f"  - {b}" for b in st["blockers"]]
    if st.get("stop") and not st["stop"]["stop"]:
        out.append(f"stop rule: not yet ({st['stop']['why']})")
    out += ["next:"] + [f"  {c}" for c in st["next"]]
    if st.get("log"):
        out += ["log (tail):", st["log"]]
    return "\n".join(out)


def main():
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("proj", type=Path)
    ap.add_argument("--wiki", help="the wiki folder (until `ratchet init` records it)")
    ap.add_argument("--no-build", action="store_true", help="stage 2: do not run cargo and lint")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    st = where(a.proj.resolve(), a.wiki, not a.no_build)
    print(json.dumps(st, indent=1) if a.json else render(st))


if __name__ == "__main__":
    main()
