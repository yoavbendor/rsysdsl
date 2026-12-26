"""The ratchet: a round of model improvement is kept only if it makes the model fuller without making it less true.

A project directory holds the live crate, the fact ledger and one folder per round:

    PROJ/config.json        crate, emit binary, wiki, coverage profile
    PROJ/crate/             the model crate the rounds edit
    PROJ/ledger.jsonl       ledger.py's facts, across rounds
    PROJ/rounds/rNN/        model.sysml, src.tar (snapshot; rejected_src.tar for a rejected round), metrics.json,
                            decision.json
    PROJ/disputes.jsonl     facts a judge found wrong (judge.py): the next round must fix them

`ratchet.py round PROJ N` measures the crate as the round left it and compares it with the last accepted round:

  gates (all must hold, else the round is rejected and the crate restored):
    build        `cargo test` passes and the model emits
    lint         `rsysdsl lint --strict` is clean
    truth        no more false values than before (truth.py: a value not on its cited line), and every value the
                 round added or changed is true
    no loss      every active ledger fact is still stated, moved under a new name, or retracted with a reason
  progress (else the round is accepted as `stalled`):
    more true values, more structure or behaviour facts, higher coverage, a false value fixed or a dispute
    resolved

    ratchet.py init PROJ [--crate SRC] --bin BIN --wiki WIKI [--profile balanced]
    ratchet.py round PROJ N [--dry]
    ratchet.py status PROJ
"""

from __future__ import annotations

import argparse
import json
import re
import os
import shutil
import signal
import subprocess
import sys
import tarfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import coverage as cv  # noqa: E402
import ledger as lg  # noqa: E402
import model_index as mi  # noqa: E402
import req_finder as rf  # noqa: E402
import truth as tr  # noqa: E402

RSYSDSL = Path(os.environ.get("RSYSDSL_BIN", Path(__file__).resolve().parents[2] / "target/release/rsysdsl"))
BAD = ("value_not_in_quote", "quote_not_on_line", "no_source", "vision_text")  # vision_text: a figure description


def _run(cmd: list[str], cwd: Path, env: dict | None = None, timeout: int = 1800) -> tuple[int, str]:
    p = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, env=env, timeout=timeout)
    return p.returncode, (p.stdout + p.stderr)[-4000:]


def cargo_target(proj: Path) -> Path:
    """Where the project's crate builds: `CARGO_TARGET_DIR` when it is set (a shared build directory saves the
    ~2 GB of dependencies per project), else `<PROJ>/target`. The briefs give the modeler the same folder."""
    return Path(os.environ.get("CARGO_TARGET_DIR") or proj / "target")


def _cargo(proj: Path, args: list[str]) -> tuple[int, str]:
    env = dict(os.environ, CARGO_TARGET_DIR=str(cargo_target(proj)))
    code, out = _run(["cargo", *args[:1], "-q", "--offline", *args[1:]], proj / "crate", env)
    if code and "--offline" in out:
        code, out = _run(["cargo", *args[:1], "-q", *args[1:]], proj / "crate", env)
    return code, out


def gap_log(proj: Path) -> Path:
    """The project's decided gaps (harvest.py decide --log): what the modeler settled about a finder item, kept
    across rounds so it is not listed again. Created empty, never truncated."""
    p = proj / "gap_decisions.jsonl"
    p.parent.mkdir(parents=True, exist_ok=True)
    p.touch()
    return p


def recheck_gaps(proj: Path, rdir: Path) -> list[str]:
    """Reopen the decided gaps whose reason the kept model no longer supports (harvest.recheck); their ids."""
    import harvest  # noqa: PLC0415
    wiki = config(proj).get("wiki")
    return [r["id"] for r in harvest.recheck(gap_log(proj), rdir / "model.sysml", Path(wiki) if wiki else None)]


def config(proj: Path) -> dict:
    return json.loads((proj / "config.json").read_text())


def snapshot(proj: Path, rdir: Path, name: str = "src.tar") -> None:
    with tarfile.open(rdir / name, "w") as t:
        for name in ("src", "Cargo.toml", "Cargo.lock", "PRODUCT_TABLE.md"):
            if (proj / "crate" / name).exists():
                t.add(proj / "crate" / name, arcname=name)


def touch_sources(crate: Path) -> None:
    """Give the crate's files the time now, so the next build compiles them. Cargo decides by file times, and a
    crate it has seen under the same package name (the same project restored, or another project with the same
    name in a shared CARGO_TARGET_DIR: cargo gives both the same build identity) counts as built when its files
    are older than that build: it would measure the other source's binary."""
    for f in crate.rglob("*"):
        if f.is_file() and "target" not in f.relative_to(crate).parts:
            os.utime(f)


def restore(proj: Path, rdir: Path) -> None:
    shutil.rmtree(proj / "crate" / "src", ignore_errors=True)
    with tarfile.open(rdir / "src.tar") as t:
        t.extractall(proj / "crate", filter="data")
    touch_sources(proj / "crate")  # extracted files keep their old times: the rejected round's build would stay


def requirement_metrics(model_text: str, patterns=None) -> dict:
    """What the model's requirements cover, counted so that splitting one requirement into a/b/c adds nothing:
    `sources` is the distinct wiki passages (page, line) their Source lines cite, `ids` the distinct source IDs
    (their `<'ID'>` without a trailing letter, and the IDs their docs cite). `count` is kept for the record."""
    reqs = rf.parse_requirements(model_text, patterns)
    sources = {(s["path"].casefold(), s["line"]) for r in reqs for s in r["sources"]}
    ids = {re.sub(r"(?<=\d)[a-z]$", "", r["short_name"]).casefold() for r in reqs if r["short_name"]}
    ids |= {i for r in reqs for i in r["cited_ids"]}
    return {"count": len(reqs), "with_id": sum(1 for r in reqs if r["short_name"]), "sources": len(sources),
            "ids": len(ids), "unconnected": len(rf.unconnected(model_text, reqs))}


def open_requirements(proj: Path, model: Path, cfg: dict) -> int | None:
    """Requirement candidates the wiki still has that are neither modeled nor decided (superseded ones left out)."""
    wiki = cfg.get("wiki")
    if not wiki or not Path(wiki).is_dir():
        return None
    log = proj / "gap_decisions.jsonl"
    res = rf.find(model, Path(wiki), log if log.exists() else None, top=None, patterns=cfg.get("req_id_patterns"))
    return sum(1 for it in res["items"] if not it.get("superseded"))


def measure(proj: Path, rdir: Path, cfg: dict | None = None) -> dict:
    """Build, emit, lint, and measure the crate as it is now. Writes rdir/model.sysml and metrics.json."""
    cfg = cfg or config(proj)
    rdir.mkdir(parents=True, exist_ok=True)
    m: dict = {"gates": {}}
    touch_sources(proj / "crate")  # build this source, whatever was built last under its package name
    code, out = _cargo(proj, ["test"])
    m["gates"]["build"] = code == 0
    model = rdir / "model.sysml"
    if code == 0:
        code, out2 = _cargo(proj, ["run", "--bin", cfg["bin"], "--", "-o", str(model), "--omit-std"])
        m["gates"]["build"] = code == 0 and model.exists()
        out += out2
    if not m["gates"]["build"]:
        m["build_log"] = out
        return m
    code, out = _run([str(RSYSDSL), "lint", "--files", str(model), "--strict", "--format", "markdown"], proj)
    m["gates"]["lint"] = code == 0
    if code:
        m["lint_log"] = out[-1500:]
    ix = mi.load(model)
    t = tr.check(model, Path(cfg["wiki"]))
    m["truth"] = {k: t[k] for k in ("values", "verified", "truth", "by_status")}
    m["truth"]["misplaced_quotes"] = t["quotes"]["misplaced"]
    m["truth_rows"] = {r["key"]: r["status"] for r in t["rows"]}
    c = cv.coverage(ix, cfg.get("profile", "balanced"))
    m["coverage"] = {"score": c["score"], "aspect_pct": c["aspect_pct"], "kinds": c["kinds"]}
    fs = lg.facts(ix)
    by: dict[str, int] = {}
    for f in fs:
        by[f["relation"]] = by.get(f["relation"], 0) + 1
    m["facts"] = by
    m["n_facts"] = len(fs)
    m["requirements"] = requirement_metrics(model.read_text(encoding="utf-8"), (cfg or {}).get("req_id_patterns"))
    m["requirements"]["open"] = open_requirements(proj, model, cfg)
    src = rf.crate_source(proj / "crate")
    m["requirements"]["numeric_tbd"] = len(rf.numeric_tbds(src))
    lgs = rf.logic_summary(src)
    m["logic"] = {k: lgs[k] for k in ("statements", "rules", "facts", "relations")} | {
        "unchecked": len(lgs["unchecked"]), "checked": lgs["statements"] - len(lgs["unchecked"])}
    if lgs["unchecked"]:  # constraints req_finder can propose for them: none means no shared relation to check yet
        pr = rf.propose_constraints(src)
        m["logic"]["proposals"] = len(pr["single_valued"]) + len(pr["merge"])
    (rdir / "metrics.json").write_text(json.dumps(m, indent=1))
    return m


def last_accepted(proj: Path, before: int) -> Path | None:
    for k in range(before - 1, -1, -1):
        d = proj / "rounds" / f"r{k:02d}"
        dec = d / "decision.json"
        if dec.exists() and json.loads(dec.read_text())["decision"] in ("accepted", "stalled", "baseline"):
            return d
    return None


def _bad(m: dict) -> int:
    return sum(v for k, v in m.get("truth", {}).get("by_status", {}).items() if k in BAD)


def _disputes(proj: Path) -> dict[str, dict]:
    p = proj / "disputes.jsonl"
    out = {}
    if p.exists():
        for line in p.read_text().splitlines():
            if line.strip():
                r = json.loads(line)
                out[r["key"]] = r
    return out


def decide(proj: Path, n: int, dry: bool = False) -> dict:
    rdir = proj / "rounds" / f"r{n:02d}"
    prev_dir = last_accepted(proj, n)
    prev = json.loads((prev_dir / "metrics.json").read_text())
    m = measure(proj, rdir)
    dec = {"round": n, "against": prev_dir.name, "reasons": [], "progress": []}
    if not m["gates"].get("build"):
        dec["reasons"].append("build or emit failed")
    elif not m["gates"].get("lint"):
        dec["reasons"].append("lint --strict not clean")
    if m["gates"].get("build"):
        led_path = proj / "ledger.jsonl"
        d = lg.diff(lg.read(led_path), lg.facts(mi.load(rdir / "model.sysml")))
        rows = m["truth_rows"]
        touched = [f["key"] for f in d["new"] if f["relation"] == "has_value"] + [f["key"] for _, f in d["changed"]]
        false_new = [k for k in touched if rows.get(k) in BAD]
        if false_new:
            dec["reasons"].append(f"{len(false_new)} added or changed values their cited line does not support (not on it, or a figure description): "
                                  + ", ".join(k.split("|")[1] for k in false_new[:6]))
        if _bad(m) > _bad(prev):
            dec["reasons"].append(f"false values rose from {_bad(prev)} to {_bad(m)}")
        mq, pq = m["truth"]["misplaced_quotes"], prev.get("truth", {}).get("misplaced_quotes", 10 ** 6)
        if mq > pq:
            dec["reasons"].append(f"Source quotes not on their cited line rose from {pq} to {mq}")
        po, mo = prev.get("requirements", {}).get("open"), m.get("requirements", {}).get("open")
        if po and mo is not None and mo >= po:
            dec["reasons"].append(
                f"no requirements batch: {mo} requirement candidates are still open (were {po}). Every round takes "
                "the next batch of the requirements plan in survey.md: model its requirements or decide them with "
                "harvest.py decide (req_finder.py --section <batch> lists them)")
        # statements a constraint reaches must grow while some are unreached; counting the checked ones (not the
        # unreached) keeps a new logic statement from costing the round
        pl, ml = prev.get("logic", {}), m.get("logic", {})
        pc = pl.get("checked", pl.get("statements", 0) - pl.get("unchecked", 0)) if pl else None
        mc = ml.get("checked", ml.get("statements", 0) - ml.get("unchecked", 0)) if ml else None
        # a round that writes stated numeric bounds has deepened the requirements on another axis: it is not held to
        # the logic count as well (one focused round, not every axis at once)
        bounds_written = (prev.get("requirements", {}).get("numeric_tbd") or 0) > \
            (m.get("requirements", {}).get("numeric_tbd") or 0)
        # the rule binds only while req_finder can propose a constraint for the unreached statements: with no two on
        # a shared relation, demanding one invites a made-up rule (and holding every round stops the run)
        proposable = ml.get("proposals", 1)
        if pl and ml and pl.get("unchecked") and mc <= pc and not bounds_written and proposable:
            # before the first constraint exists, the round is kept but does not count as growth (stalled);
            # once the model has one, a round that adds none is rejected
            (dec["reasons"] if pc else dec.setdefault("holds", [])).append(
                f"logic statements a constraint reaches: {mc} (were {pc}), with {ml.get('unchecked')} still reached by "
                "none, so nothing can contradict them. Every round raises the first number: put statements on a few "
                "shared relations and add the constraints the sections imply (#[sysml::logic_rule] concluding "
                "`false`: one value per part, exclusive modes or actions, no order both ways). New logic statements "
                "cost nothing. req_finder.py --crate <crate> lists the unreached ones")
        # a requirement whose own passage states a bound is not TBD: the count may not rise, and while some are left
        # a round that writes none of them is kept but is not growth
        pn, mn = prev.get("requirements", {}).get("numeric_tbd"), m.get("requirements", {}).get("numeric_tbd")
        if pn is not None and mn is not None and (mn > pn or (pn and mn == pn)):
            (dec["reasons"] if mn > pn else dec.setdefault("holds", [])).append(
                f"requirements marked TBD whose own passage states a bound: {mn} (were {pn}). Drop the "
                "#[sysml::tbd] and write the bound with #[sysml::require_constraint] (limit / measured attributes, "
                "the Source quote holding the value); req_finder.py --crate <crate> lists them with a ready struct")
        pu, mu = prev.get("requirements", {}).get("unconnected", 0), m.get("requirements", {}).get("unconnected", 0)
        if mu > pu:
            loose = [r["name"] for r in rf.unconnected((rdir / "model.sysml").read_text(encoding="utf-8"))]
            dec["reasons"].append(
                f"requirements that touch no part of the model rose from {pu} to {mu} ({', '.join(loose[:5])}): "
                "give each the part it is about, an abstract #[sysml::part] stub with #[sysml::tbd] when nothing "
                "more is known yet, and satisfy the requirement on it")
        lost = [r for r in d["lost"]]
        changed_true = [(o, f) for o, f in d["changed"] if prev.get("truth_rows", {}).get(o["key"]) in tr.GOOD
                        and rows.get(f["key"]) not in tr.GOOD]
        if lost:
            dec["reasons"].append(f"{len(lost)} facts lost without a retraction: "
                                  + ", ".join(f"{r['relation']} {r['subject']} {r['object']}".strip() for r in lost[:6]))
        if changed_true:
            dec["reasons"].append(f"{len(changed_true)} true values replaced by unverified ones")
        if d["filled"]:
            dec["progress"].append(f"{len(d['filled'])} TBDs filled: " + ", ".join(o["subject"] for o, _ in d["filled"][:6]))
        dec["ledger"] = {"new": len(d["new"]) - len(d["renamed"]), "changed": len(d["changed"]), "filled": len(d["filled"]),
                         "renamed": len(d["renamed"]), "lost": len(lost), "revived": len(d["revived"])}
        # facts stated again after a retraction: not a reason to hold the round, but the judge rules on them again
        dec["revived"] = [{"key": f["key"], "retracted_round": o.get("round"), "reason": o.get("reason", "")}
                          for o, f in d["revived"]]
        disputes = _disputes(proj)
        open_disputes = [k for k, r in disputes.items() if r.get("status", "open") == "open"]
        cur = {f["key"]: f for f in lg.facts(mi.load(rdir / "model.sysml"))}
        fixed = [k for k in open_disputes if k not in cur or any(o["key"] == k for o, _ in d["changed"])
                 or _cited(cur[k], rdir) != disputes[k].get("sources", _cited(cur[k], rdir))
                 or _block(prev_dir, cur[k]["subject"]) != _block(rdir, cur[k]["subject"])]
        dec["fixed_disputes"] = fixed
        dec["disputes"] = {"open_before": len(open_disputes), "resolved": len(fixed)}
        # progress
        pv, mv = prev.get("truth", {}).get("verified", 0), m["truth"]["verified"]
        if mv > pv:
            dec["progress"].append(f"true values {pv} -> {mv}")
        struct = lambda x: sum(v for k, v in x.get("facts", {}).items() if k not in ("has_value", "tbd"))  # noqa: E731
        if struct(m) > struct(prev):
            dec["progress"].append(f"structure and behaviour facts {struct(prev)} -> {struct(m)}")
        # requirements progress is new source material covered, not more requirement defs: a split adds nothing
        rq, prq = m.get("requirements", {}), prev.get("requirements", {})
        if rq.get("sources", 0) > prq.get("sources", 0):
            dec["progress"].append(f"requirements: cited passages {prq.get('sources', 0)} -> {rq['sources']}")
        elif rq.get("ids", 0) > prq.get("ids", 0):
            dec["progress"].append(f"requirements: source IDs {prq.get('ids', 0)} -> {rq['ids']}")
        if (po_ := prq.get("open")) is not None and rq.get("open") is not None and rq["open"] < po_:
            dec["progress"].append(f"requirements open {po_} -> {rq['open']}")
        lq, plq = m.get("logic", {}), prev.get("logic", {})
        if plq and lq:
            pcq = plq.get("checked", plq.get("statements", 0) - plq.get("unchecked", 0))
            mcq = lq.get("checked", lq.get("statements", 0) - lq.get("unchecked", 0))
            if mcq > pcq:
                dec["progress"].append(f"logic statements a constraint reaches {pcq} -> {mcq}")
        if prq.get("numeric_tbd") is not None and rq.get("numeric_tbd", 0) < prq["numeric_tbd"]:
            dec["progress"].append(f"requirements with a stated bound still TBD {prq['numeric_tbd']} -> {rq['numeric_tbd']}")
        if rq.get("unconnected", 0) < prq.get("unconnected", 0):
            dec["progress"].append(f"requirements touching no part {prq['unconnected']} -> {rq.get('unconnected', 0)}")
        if m["coverage"]["score"] > prev["coverage"]["score"]:
            dec["progress"].append(f"coverage {prev['coverage']['score']:.0%} -> {m['coverage']['score']:.0%}")
        if _bad(m) < _bad(prev):
            dec["progress"].append(f"false values {_bad(prev)} -> {_bad(m)}")
        if mq < pq:
            dec["progress"].append(f"misplaced Source quotes {pq} -> {mq}")
        if fixed:
            dec["progress"].append(f"{len(fixed)} disputes resolved")
    dec["decision"] = "rejected" if dec["reasons"] else (
        "accepted" if dec["progress"] and not dec.get("holds") else "stalled")
    dec["metrics"] = {"truth": m.get("truth", {}).get("truth"), "verified": m.get("truth", {}).get("verified"),
                      "bad": _bad(m) if m["gates"].get("build") else None, "facts": m.get("n_facts"),
                      "coverage": m.get("coverage", {}).get("score"),
                      "requirements": m.get("requirements", {}).get("count", 0)}
    if not dry:
        if dec["decision"] == "rejected":
            snapshot(proj, rdir, "rejected_src.tar")  # the round's work, kept to inspect or salvage
            restore(proj, prev_dir)
        else:
            snapshot(proj, rdir)
            lg.update(proj / "ledger.jsonl", rdir / "model.sysml", n)
            if dec.get("fixed_disputes"):
                _resolve(proj, dec["fixed_disputes"], n)
            dec["reopened_gap_decisions"] = recheck_gaps(proj, rdir)
        (rdir / "decision.json").write_text(json.dumps(dec, indent=1))
    return dec


def _cited(f: dict, rdir: Path) -> list[dict]:
    """What a fact cites: its own sources, or (a structure fact) the Source lines of the elements it names --
    as judge.py shows them."""
    els = {} if f.get("sources") else mi.load(rdir / "model.sysml")["elements"]
    return [{"path": s["path"], "line": s["line"]} for s in lg.cited(f, els)[:2]]


def _block(rdir: Path, subject: str) -> str:
    """The emitted definition of a fact's subject element, as text: a fix that rewords its doc or changes a port's
    direction leaves the fact's key alone but changes this."""
    name = subject.split(".")[0]
    text = (rdir / "model.sysml").read_text(encoding="utf-8") if (rdir / "model.sysml").exists() else ""
    m = re.search(rf"\bdef\s+(?:<'[^']*'>\s*)?{re.escape(name)}\b[^{{;]*\{{", text)
    if not m:
        return ""
    depth, i = 1, m.end()
    while depth and i < len(text):
        depth += {"{": 1, "}": -1}.get(text[i], 0)
        i += 1
    return text[m.start():i]


def _resolve(proj: Path, fixed: list[str], n: int) -> None:
    """Fixed disputes (the fact changed its value or sources, or is gone) are marked `fixed`; judge.py re-checks
    the ones still stated in the next batch."""
    p = proj / "disputes.jsonl"
    recs = [json.loads(x) for x in p.read_text().splitlines() if x.strip()]
    for r in recs:
        if r.get("status", "open") == "open" and r["key"] in fixed:
            r["status"], r["fixed_round"] = "fixed", n
    p.write_text("".join(json.dumps(r) + "\n" for r in recs))


def placeholders(crate: Path) -> int:
    """Lines of the `rsysdsl new` scaffold still in the crate (its placeholder docs and TBD reasons)."""
    return sum(len(re.findall(r"\b[Pp]laceholder\b", f.read_text(encoding="utf-8")))
               for f in (crate / "src").rglob("*.rs"))


def first_model_blockers(m: dict, crate: Path | None = None) -> list[str]:
    """What keeps a first model from becoming round 0: the gates every later round must also pass, and no
    scaffold placeholder left."""
    out = []
    if crate is not None and placeholders(crate):
        out.append(f"{placeholders(crate)} scaffold placeholders left in {crate}/src (replace or delete them)")
    if not m["gates"].get("build"):
        return out + ["cargo test or emit fails (build_log in the metrics)"]
    if not m["gates"].get("lint"):
        out.append("rsysdsl lint --strict is not clean")
    if _bad(m):
        out.append(f"{_bad(m)} values are not supported by their cited line (truth.py lists them)")
    if m["truth"].get("misplaced_quotes"):
        out.append(f"{m['truth']['misplaced_quotes']} Source quotes are not on their cited line")
    if not m["truth"].get("values"):
        out.append("the model states no sourced values yet")
    return out


def init(proj: Path, crate: Path | None, binary: str, wiki: Path, profile: str, simulate: bool = False) -> dict:
    """Make the crate round 0. With no --crate, the crate already in PROJ/crate is used in place."""
    proj.mkdir(parents=True, exist_ok=True)
    if crate is not None and crate.resolve() != (proj / "crate").resolve():
        if (proj / "crate").exists():
            raise SystemExit(f"{proj}/crate exists")
        shutil.copytree(crate, proj / "crate", ignore=shutil.ignore_patterns("target", "*.sysml"))
    elif not (proj / "crate" / "Cargo.toml").exists():
        raise SystemExit(f"no crate in {proj}/crate: pass --crate or scaffold one there")
    cfg = {"crate_from": str(crate or proj / "crate"), "bin": binary, "wiki": str(wiki), "profile": profile,
           "simulate": simulate}
    rdir = proj / "rounds" / "r00"
    m = measure(proj, rdir, cfg)
    if not m["gates"].get("build"):
        raise SystemExit("baseline does not build:\n" + m.get("build_log", ""))
    blockers = first_model_blockers(m, proj / "crate")
    if blockers:
        raise SystemExit("not a first model yet:\n  " + "\n  ".join(blockers) + "\n" + m.get("lint_log", ""))
    (proj / "config.json").write_text(json.dumps(cfg, indent=1))
    gap_log(proj)
    snapshot(proj, rdir)
    lg.update(proj / "ledger.jsonl", rdir / "model.sysml", 0)
    dec = {"round": 0, "decision": "baseline", "metrics": {"truth": m["truth"]["truth"], "verified": m["truth"]["verified"],
           "bad": _bad(m), "facts": m["n_facts"], "coverage": m["coverage"]["score"],
           "requirements": m["requirements"]["count"]}, "lint": m["gates"]["lint"]}
    (rdir / "decision.json").write_text(json.dumps(dec, indent=1))
    return dec


def status(proj: Path) -> list[dict]:
    out = []
    for d in sorted((proj / "rounds").glob("r*")):
        if (d / "decision.json").exists():
            out.append(json.loads((d / "decision.json").read_text()))
    return out


def main():
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    i = sub.add_parser("init")
    i.add_argument("proj", type=Path)
    i.add_argument("--crate", type=Path, help="copy this crate in; default: PROJ/crate in place")
    i.add_argument("--bin", required=True)
    i.add_argument("--wiki", type=Path, required=True)
    i.add_argument("--profile", default="balanced", choices=sorted(cv.PROFILES))
    i.add_argument("--simulate", action="store_true",
                   help="the model is to be simulated: after the round about what the system does, one that makes it run")
    r = sub.add_parser("round")
    r.add_argument("proj", type=Path)
    r.add_argument("n", type=int)
    r.add_argument("--dry", action="store_true")
    s = sub.add_parser("status")
    s.add_argument("proj", type=Path)
    a = ap.parse_args()
    if a.cmd == "init":
        print(json.dumps(init(a.proj, a.crate, a.bin, a.wiki, a.profile, a.simulate), indent=1))
    elif a.cmd == "round":
        print(json.dumps(decide(a.proj, a.n, a.dry), indent=1))
    else:
        for d in status(a.proj):
            mt = d.get("metrics", {})
            print(f"r{d['round']:02d} {d['decision']:<9} truth {mt.get('truth')} true {mt.get('verified')} "
                  f"false {mt.get('bad')} facts {mt.get('facts')} coverage {mt.get('coverage')}  "
                  + "; ".join(d.get("reasons", []) or d.get("progress", [])))


if __name__ == "__main__":
    main()
