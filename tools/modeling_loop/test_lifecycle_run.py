"""lifecycle_run.py with a fake agent: a script that plays modeler, judge and reviewer from the prompt it gets.

The deterministic tools (ratchet, judge prepare / apply) are faked too where they would need cargo; next.py is real
from round 0 on, so the driver follows the real state machine and the real stop rule.
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lifecycle_run as lr  # noqa: E402

HERE = Path(__file__).resolve().parent

# The fake agent: reads the prompt on stdin and writes what each role writes. FAKE_MODE (in the prompt's project
# folder, file fake_mode) can make it do nothing, to test the driver's stop on a step that never progresses.
FAKE_AGENT = r'''
import json, os, re, sys
from pathlib import Path
prompt = sys.stdin.read()
proj = Path.cwd()
mode = (proj / "fake_mode").read_text().strip() if (proj / "fake_mode").exists() else "work"
if mode == "idle":
    print("did nothing"); sys.exit(0)
if prompt.startswith("# Brief: one improvement round"):
    rdir = re.search(r"Write `([^`]+)/plan\.md`", prompt).group(1)
    Path(rdir).mkdir(parents=True, exist_ok=True)
    Path(rdir, "plan.md").write_text("1. nothing left\n")
    Path(rdir, "notes.md").write_text("Checked every list.\nLists used up: no\n")
    print("modeler done")
elif prompt.startswith("# Brief: one model-led round"):
    rdir = re.search(r"Write `([^`]+)/notes\.md`", prompt).group(1)
    Path(rdir).mkdir(parents=True, exist_ok=True)
    Path(rdir, "notes.md").write_text("1. model-led: nothing\nNext: more\n")
    print("modeler done")
elif prompt.startswith("# Brief: judge"):
    batch = re.search(r"verdict file it names\.", prompt) and None
    out = re.search(r"to `(/[^`]+judge_verdicts\.jsonl)`", prompt).group(1)
    Path(out).write_text(json.dumps({"id": "f1", "verdict": "supported", "note": "ok"}) + "\n")
    print("judge done")
elif prompt.startswith("You are the reviewer"):
    print("reviewer done")
else:
    print("unknown prompt"); sys.exit(1)
'''


def fake_agent(tmp: Path) -> str:
    p = tmp / "fake_agent.py"
    p.write_text(FAKE_AGENT)
    return f"{sys.executable} {p}"


class FakeTools(lr.Run):
    """The ratchet and the judge tools without cargo: they write the files the real ones write."""

    def run_tool(self, argv):
        tool, what = Path(argv[1]).name, argv[2]
        if tool == "review.py":
            return 0, "1 disputes for the reviewer\n[d1] fake dispute\n"
        n = int(argv[4])
        rdir = self.proj / "rounds" / f"r{n:02d}"
        if tool == "ratchet.py":
            (rdir / "decision.json").write_text(json.dumps({"decision": "stalled", "progress": []}))
        elif what == "prepare":
            (rdir / "judge_batch.md").write_text("## [f1] fact\n")
        elif what == "apply":
            (rdir / "judge.json").write_text(json.dumps({"verdicts": 1}))
        return 0, f"{tool} {what} ok"


def round0(tmp: Path) -> Path:
    proj, wiki = tmp / "proj", tmp / "wiki"
    wiki.mkdir()
    (wiki / "Spec.md").write_text("# Spec\n\nNothing here.\n")
    r0 = proj / "rounds" / "r00"
    r0.mkdir(parents=True)
    (r0 / "decision.json").write_text(json.dumps({"decision": "accepted", "progress": []}))
    for f in ("judge_batch.md", "judge_verdicts.jsonl", "judge.json"):  # round 0 judged
        (r0 / f).write_text("{}\n")
    (proj / "config.json").write_text(json.dumps({"wiki": str(wiki), "bin": "emit-x", "profile": "balanced"}))
    return proj


def steps(proj: Path) -> list[tuple]:
    return [(r["step"], r["round"]) for r in map(json.loads, (proj / "run/log.jsonl").read_text().splitlines())]


def test_the_driver_runs_rounds_until_the_stop_rule_holds(tmp_path):
    proj = round0(tmp_path)
    run = FakeTools(proj, None, fake_agent(tmp_path))
    assert run.go() == 0
    one = ["modeler", "ratchet", "judge_prepare", "judge", "judge_apply"]
    assert steps(proj) == [(s, 1) for s in one] + [(s, 2) for s in one]
    assert run.where()["step"] == "done"


def test_the_prompts_are_the_briefs_filled_for_the_round(tmp_path):
    proj = round0(tmp_path)
    FakeTools(proj, None, fake_agent(tmp_path)).go()
    modeler = (proj / "run/001-modeler-r01.prompt.md").read_text()
    assert modeler.startswith("# Brief: one improvement round")
    assert f"{proj}/rounds/r01/plan.md" in modeler and "gap_decisions.jsonl" in modeler
    assert not re.search(r"<(PROJ|N|WIKI|RSYSDSL|RSYSDSL_BIN|CARGO_TARGET|BIN|K|RULES|FOCUS)>", modeler)
    assert "**This round is about what the system does.**" in modeler  # BEHAVIOUR.md, until a round is kept
    assert "**This round is about what" not in (proj / "run/006-modeler-r02.prompt.md").read_text()
    # The modeler is given the binary and the build folder the tools use, not fixed paths.
    assert f"{lr.nx.RS} lint" in modeler and "target/release/rsysdsl" not in modeler.replace(lr.nx.RS, "")
    assert f"CARGO_TARGET_DIR={lr.rt.cargo_target(proj)} cargo test" in modeler
    assert "**Requirements and the model: read this before anything else.**" in modeler  # RULES.md
    judge = (proj / "run/004-judge-r01.prompt.md").read_text()
    assert f"{proj}/rounds/r01/judge_batch.md" in judge and "<BATCH>" not in judge and "<OUT>" not in judge
    assert str(tmp_path / "wiki") not in judge  # the judge sees only the batch


def test_the_round_about_behaviour_is_repeated_until_one_is_kept(tmp_path):
    proj = round0(tmp_path)
    assert lr.nx.focus(proj).name == "BEHAVIOUR.md"
    assert "BEHAVIOUR.md (its text)" in lr.nx.where(proj)["next"][0]
    for n, how, focused in ((1, "rejected", True), (2, "stalled", False)):
        d = proj / "rounds" / f"r{n:02d}"
        d.mkdir(exist_ok=True)
        assert lr.nx.focus(proj)  # the round itself, before it is decided
        (d / "decision.json").write_text(json.dumps({"decision": how, "progress": []}))
        assert bool(lr.nx.focus(proj)) is focused, how


def test_a_model_to_be_simulated_gets_one_round_that_makes_it_run(tmp_path):
    proj = round0(tmp_path)
    cfg = proj / "config.json"
    cfg.write_text(json.dumps(json.loads(cfg.read_text()) | {"simulate": True}))
    for n, how, after in ((1, "accepted", "RUN.md"), (2, "rejected", "RUN.md"), (3, "stalled", None)):
        d = proj / "rounds" / f"r{n:02d}"
        d.mkdir(exist_ok=True)
        (d / "decision.json").write_text(json.dumps({"decision": how, "progress": []}))
        about = lr.nx.focus(proj)
        assert (about.name if about else None) == after, how
        assert about is None or about.exists()


def test_simulate_is_passed_on_to_the_ratchet(tmp_path):
    for on in (True, False):
        run, calls = lr.Run(tmp_path, None, "true", simulate=on), []
        run.tool = lambda step, n, cmd: calls.append(cmd)
        run.stuck = lambda st: None
        run.step({"step": "first_ready", "round": None, "init": "python3 ratchet.py init proj"})
        assert ("--simulate" in calls[0]) is on


def test_the_build_folder_follows_cargo_target_dir(tmp_path, monkeypatch):
    proj = tmp_path / "proj"
    monkeypatch.delenv("CARGO_TARGET_DIR", raising=False)
    assert lr.rt.cargo_target(proj) == proj / "target"
    monkeypatch.setenv("CARGO_TARGET_DIR", str(tmp_path / "shared"))
    assert lr.rt.cargo_target(proj) == tmp_path / "shared"
    first = FakeTools(proj, str(tmp_path / "wiki"), fake_agent(tmp_path)).fill("BRIEF_FIRST.md", PROJ=proj)
    assert f"CARGO_TARGET_DIR={tmp_path / 'shared'}" in first and "<CARGO_TARGET>" not in first


def test_the_judge_gets_its_own_command(tmp_path):
    proj = round0(tmp_path)
    FakeTools(proj, None, fake_agent(tmp_path), judge_cmd=fake_agent(tmp_path) + " --as-judge").go()
    rows = [json.loads(x) for x in (proj / "run/log.jsonl").read_text().splitlines()]
    assert {r["cmd"].endswith("--as-judge") for r in rows if r["step"] == "judge"} == {True}
    assert not any(r["cmd"].endswith("--as-judge") for r in rows if r["step"] == "modeler")


def test_a_step_that_never_progresses_stops_the_run(tmp_path):
    proj = round0(tmp_path)
    (proj / "fake_mode").write_text("idle")
    assert FakeTools(proj, None, fake_agent(tmp_path)).go() == 3
    assert steps(proj) == [("modeler", 1), ("modeler", 1)]


def test_a_stopped_run_resumes_where_the_project_is(tmp_path):
    proj = round0(tmp_path)
    (proj / "fake_mode").write_text("idle")
    FakeTools(proj, None, fake_agent(tmp_path)).go()
    (proj / "fake_mode").write_text("work")
    assert FakeTools(proj, None, fake_agent(tmp_path)).go() == 0
    assert steps(proj)[2:4] == [("modeler", 1), ("ratchet", 1)]


def test_max_rounds_ends_the_run(tmp_path):
    proj = round0(tmp_path)
    assert FakeTools(proj, None, fake_agent(tmp_path), max_rounds=1).go() == 0
    assert {r for _, r in steps(proj)} == {1}


def test_no_stop_runs_past_the_stop_rule_with_the_model_led_brief(tmp_path):
    proj = round0(tmp_path)
    run = FakeTools(proj, None, fake_agent(tmp_path), max_rounds=4, brief="BRIEF_VIBE.md", no_stop=True)
    assert run.go() == 0
    # every fake round stalls: the stop rule would end the run after two (the test above); --no-stop runs all four
    assert {r for _, r in steps(proj)} == {1, 2, 3, 4}
    prompt = run.round_prompt(5)
    assert "model-led" in prompt.lower() and "never stop" in prompt and "<RULES>" not in prompt
    assert "rounds/r05/notes.md" in prompt and "<PROJ>" not in prompt and "<CARGO_TARGET>" not in prompt


def scripted(states):
    it = iter(states)
    return lambda: next(it)


def test_a_human_reviewer_pauses_the_run(tmp_path, capsys):
    proj = round0(tmp_path)
    run = FakeTools(proj, None, fake_agent(tmp_path), review="human")
    run.where = scripted([lr.nx._state("3", "improve: round 1, reviewer", ["1 disputes need a ruling"],
                                       ["python3 review.py list"], step="reviewer", round=1)])
    assert run.go() == 4
    assert "waiting for a human reviewer" in capsys.readouterr().out


def test_an_agent_reviewer_gets_the_disputes_and_the_rule_command(tmp_path):
    proj = round0(tmp_path)
    run = FakeTools(proj, None, fake_agent(tmp_path))
    st = lr.nx._state("3", "improve: round 1, reviewer", [], [], step="reviewer", round=1)
    run.where = scripted([st, lr.nx._state("4", "done", [], [], step="done")])
    assert run.go() == 0
    prompt = (proj / "run/001-reviewer-r01.prompt.md").read_text()
    assert "[d1] fake dispute" in prompt and f"review.py rule {proj} --id <ID> --ruling uphold|overrule" in prompt


def test_the_first_model_gets_the_blockers_and_stops_after_its_attempts(tmp_path):
    proj = tmp_path / "proj"
    (proj / "crate").mkdir(parents=True)
    run = FakeTools(proj, str(tmp_path / "wiki"), fake_agent(tmp_path), max_first_attempts=2)
    blocked = lr.nx._state("2", "first model", ["3 values not on their cited line"], [], step="first",
                           init="python3 ratchet.py init", log="error[E0425]: cannot find value")
    run.where = lambda: blocked
    assert run.go() == 2
    first, second = (proj / "run/001-first.prompt.md").read_text(), (proj / "run/002-first.prompt.md").read_text()
    assert first.startswith("# Brief: the first model") and "attempt" not in first
    assert "3 values not on their cited line" in second and "E0425" in second
    assert not (proj / "run/003-first.prompt.md").exists()


def test_round_zero_runs_the_init_command_next_prints(tmp_path):
    proj = tmp_path / "proj"
    proj.mkdir()
    seen = []
    run = FakeTools(proj, str(tmp_path / "wiki"), fake_agent(tmp_path))
    run.run_tool = lambda argv: (seen.append(argv), (0, "ok"))[1]
    run.where = scripted([lr.nx._state("2", "ready", [], [], step="first_ready",
                                       init=f"python3 /t/ratchet.py init {proj} --bin emit-x --wiki /w"),
                          lr.nx._state("4", "done", [], [], step="done")])
    assert run.go() == 0
    assert seen == [["python3", "/t/ratchet.py", "init", str(proj), "--bin", "emit-x", "--wiki", "/w"]]


def test_every_state_next_prints_names_a_step_the_driver_knows(tmp_path):
    proj = round0(tmp_path)
    st = lr.nx.where(proj)
    assert st["step"] == "modeler" and st["round"] == 1
    src = (HERE / "next.py").read_text()
    named = set(re.findall(r'step="(\w+)"', src))
    assert named == set(lr.TOOL_STEPS + lr.AGENT_STEPS + ("done",))


def test_the_cli_needs_an_agent_command(tmp_path):
    p = subprocess.run([sys.executable, str(HERE / "lifecycle_run.py"), str(tmp_path / "p")], capture_output=True,
                       text=True, env={"PATH": "/usr/bin:/bin"})
    assert p.returncode == 5 and "AGENT_CMD" in p.stdout


def test_the_cli_runs_a_project_with_a_fake_agent_command(tmp_path):
    """The real CLI and real tools from round 0, as far as they go without cargo: the modeler writes its notes,
    and the real ratchet then needs the crate; the record shows each call."""
    proj = round0(tmp_path)
    p = subprocess.run([sys.executable, str(HERE / "lifecycle_run.py"), str(proj), "--agent-cmd",
                        fake_agent(tmp_path), "--max-rounds", "1"], capture_output=True, text=True, timeout=120)
    assert steps(proj)[:2] == [("modeler", 1), ("ratchet", 1)], p.stdout + p.stderr
    assert (proj / "rounds/r01/notes.md").exists()


def test_parse_model_ignores_satisfy_binding_attributes():
    """`satisfy requirement : R { attribute :>> actualPower = nominalPower; }` is a requirement binding,
    not an attribute of the enclosing `part def`, so `truth.py` must not flag it as `no_source`."""
    import gap_report as gr

    sysml = """
    package Demo {
        part def PumpController {
            attribute nominalPower : Real = 45.0 [W] {
                doc /* Source: Spec.md (line 1): "nominal power 45 W" */
            }
            satisfy requirement : DemoReqs::PowerReq {
                attribute :>> actualPower = nominalPower;
                attribute :>> totalMass {
                    @SysmlStdBudget::BudgetTotal { role = "mass"; }
                }
            }
        }
    }
    """
    parsed = gr.parse_model(sysml)
    ctrl = parsed["elements"]["PumpController"]
    assert list(ctrl["attrs"].keys()) == ["nominalPower"], ctrl["attrs"]
    assert ctrl["role"] == "", ctrl["role"]


def test_parse_model_reads_the_values_of_an_action():
    """A value on an action is checked against its source like one on a part; a plain parameter is no value."""
    import gap_report as gr

    sysml = """
    package Demo {
        action def Extract {
            in time : Real default 25.0 [s] {
                doc /* Source: Spec.md (line 2): "takes 25 seconds" */
            }
            in cups : Integer[2] = 3;
            in dose : Real {
                @SysmlStdTbd::TBD { reason = "not in the source"; }
            }
            in water : Water;
            out done : Boolean;
        }
        calc def total {
            in a : Real = 1.0;
        }
    }
    """
    attrs = gr.parse_model(sysml)["elements"]["Extract"]["attrs"]
    assert {k: v["value"] for k, v in attrs.items()} == {"time": "25.0 [s]", "cups": "3", "dose": ""}
    assert "takes 25 seconds" in attrs["time"]["doc"] and attrs["dose"]["tbd"]


def test_stop_rule_blocks_lists_used_up_when_req_finder_has_open_items(tmp_path):
    proj = round0(tmp_path)
    for n, prog in ((1, ["true values 1 -> 2"]), (2, ["true values 2 -> 3"])):
        rd = proj / "rounds" / f"r{n:02d}"
        rd.mkdir(parents=True, exist_ok=True)
        (rd / "decision.json").write_text(json.dumps({"decision": "accepted", "progress": prog}))
        (rd / "notes.md").write_text("Checked values.\nLists used up: yes\n")

    open_req = [{"id": "NVWK-10054", "key": "NVWK-10054", "path": "Current.md", "line": 5, "superseded": False}]
    rule = lr.nx.stop_rule(proj, value_gaps=lambda d: [], req_gaps=lambda d: open_req)
    assert rule["stop"] is False
    assert "NVWK-10054" in rule["why"]

    # Addressing NVWK-10054 (case-insensitive) in notes.md allows stop_rule to hold
    for n in (1, 2):
        (proj / "rounds" / f"r{n:02d}" / "notes.md").write_text(
            "Addressed nvwk-10054.\nLists used up: yes\n"
        )
    rule_addressed = lr.nx.stop_rule(proj, value_gaps=lambda d: [], req_gaps=lambda d: open_req)
    assert rule_addressed["stop"] is True

    # Or when req_gaps returns []
    for n in (1, 2):
        (proj / "rounds" / f"r{n:02d}" / "notes.md").write_text("Lists used up: yes\n")
    rule_empty = lr.nx.stop_rule(proj, value_gaps=lambda d: [], req_gaps=lambda d: [])
    assert rule_empty["stop"] is True


def test_grew_accepts_requirement_only_round():
    assert lr.nx.grew({"decision": "accepted", "progress": ["requirements (+3)"]}) is True
    assert lr.nx.grew({"decision": "stalled", "progress": ["requirements (+3)"]}) is False


def test_ratchet_decide_accepts_requirement_only_round(tmp_path, monkeypatch):
    import ratchet

    proj = round0(tmp_path)
    r0 = proj / "rounds" / "r00"
    r1 = proj / "rounds" / "r01"
    r1.mkdir(parents=True)
    m0 = "package P {\n    part def Controller {\n        doc /* Controller. */\n    }\n}\n"
    m1 = (
        "package P {\n"
        "    part def Controller {\n        doc /* Controller. */\n        satisfy requirement : PowerReg;\n    }\n"
        "    requirement def <'NVWK-10054'> PowerReg {\n"
        "        doc /* Source: Spec.md (line 1): \"shall regulate\" */\n"
        "    }\n"
        "}\n"
    )
    (r0 / "model.sysml").write_text(m0)
    (r1 / "model.sysml").write_text(m1)
    (r0 / "metrics.json").write_text(json.dumps({
        "gates": {"build": True, "lint": True},
        "truth": {"values": 0, "verified": 0, "truth": 1.0, "by_status": {}, "misplaced_quotes": 0},
        "truth_rows": {},
        "coverage": {"score": 0.5, "aspect_pct": {}, "kinds": {}},
        "facts": {},
        "n_facts": 0,
        "requirements": ratchet.requirement_metrics(m0),
    }))
    fake_m1 = {
        "gates": {"build": True, "lint": True},
        "truth": {"values": 0, "verified": 0, "truth": 1.0, "by_status": {}, "misplaced_quotes": 0},
        "truth_rows": {},
        "coverage": {"score": 0.5, "aspect_pct": {}, "kinds": {}},
        "facts": {},
        "n_facts": 0,
        "requirements": ratchet.requirement_metrics(m1),
    }
    monkeypatch.setattr(ratchet, "measure", lambda p, rd, cfg=None: fake_m1)
    dec = ratchet.decide(proj, 1, dry=True)
    assert dec["decision"] == "accepted"
    assert "requirements: cited passages 0 -> 1" in dec["progress"]
    assert lr.nx.grew(dec) is True


def test_ratchet_rejects_a_requirement_that_touches_no_part(tmp_path, monkeypatch):
    import ratchet  # noqa: PLC0415
    proj = round0(tmp_path)
    r0, r1 = proj / "rounds" / "r00", proj / "rounds" / "r01"
    r1.mkdir(parents=True)
    m0 = "package P {\n    part def Controller {\n        doc /* Controller. */\n    }\n}\n"
    m1 = m0.replace("}\n}\n", "}\n    requirement def <'R-12'> Isolate {\n"
                    "        doc /* Source: Spec.md (line 3): \"shall isolate\" */\n    }\n}\n")
    (r0 / "model.sysml").write_text(m0)
    (r1 / "model.sysml").write_text(m1)
    base = {"gates": {"build": True, "lint": True},
            "truth": {"values": 0, "verified": 0, "truth": 1.0, "by_status": {}, "misplaced_quotes": 0},
            "truth_rows": {}, "coverage": {"score": 0.5, "aspect_pct": {}, "kinds": {}}, "facts": {}, "n_facts": 0}
    (r0 / "metrics.json").write_text(json.dumps({**base, "requirements": ratchet.requirement_metrics(m0)}))
    monkeypatch.setattr(ratchet, "measure",
                        lambda p, rd, cfg=None: {**base, "requirements": ratchet.requirement_metrics(m1)})
    dec = ratchet.decide(proj, 1, dry=True)
    assert dec["decision"] == "rejected"
    assert any("touch no part" in r and "Isolate" in r for r in dec["reasons"])
    # the same requirement on an abstract stub part is accepted
    m1b = m1.replace("doc /* Controller. */", "doc /* Controller. */\n    }\n    part def Isolator {\n"
                     "        doc /* TBD: not described yet. */\n        satisfy requirement : Isolate;")
    (r1 / "model.sysml").write_text(m1b)
    monkeypatch.setattr(ratchet, "measure",
                        lambda p, rd, cfg=None: {**base, "requirements": ratchet.requirement_metrics(m1b)})
    assert ratchet.decide(proj, 1, dry=True)["decision"] == "accepted"


def test_ratchet_rejects_a_round_without_a_batch_or_with_unrelated_logic(tmp_path, monkeypatch):
    import ratchet  # noqa: PLC0415
    proj = round0(tmp_path)
    r0, r1 = proj / "rounds" / "r00", proj / "rounds" / "r01"
    r1.mkdir(parents=True)
    m0 = "package P {\n    part def Controller {\n        doc /* Controller. */\n    }\n}\n"
    (r0 / "model.sysml").write_text(m0)
    (r1 / "model.sysml").write_text(m0.replace("Controller. */", "Controller. Source: X.md (line 2) */"))
    base = {"gates": {"build": True, "lint": True},
            "truth": {"values": 0, "verified": 0, "truth": 1.0, "by_status": {}, "misplaced_quotes": 0},
            "truth_rows": {}, "coverage": {"score": 0.5, "aspect_pct": {}, "kinds": {}},
            "facts": {"part_of": 1}, "n_facts": 1}
    req = ratchet.requirement_metrics(m0)
    (r0 / "metrics.json").write_text(json.dumps({**base, "requirements": {**req, "open": 40},
                                                 "logic": {"statements": 3, "rules": 1, "facts": 0, "unchecked": 1}}))

    def run(open_now, statements, unchecked_now, facts=2):
        cur = {**base, "facts": {"part_of": facts}, "n_facts": facts, "requirements": {**req, "open": open_now},
               "logic": {"statements": statements, "rules": 1, "facts": 0, "unchecked": unchecked_now}}
        monkeypatch.setattr(ratchet, "measure", lambda p, rd, cfg=None: cur)
        return ratchet.decide(proj, 1, dry=True)

    # before: 3 statements, 1 unreached (2 checked)
    # more structure, but the requirements batch was skipped: rejected
    dec = run(40, 3, 0)
    assert dec["decision"] == "rejected" and any("no requirements batch" in r for r in dec["reasons"])
    # the batch taken, but no more statements reached by a constraint: rejected
    dec = run(25, 3, 1)
    assert dec["decision"] == "rejected" and any("a constraint reaches: 2" in r for r in dec["reasons"])
    # before the first constraint exists, a round adding none is kept but stalled (not growth), not rejected
    (r0 / "metrics.json").write_text(json.dumps({**base, "requirements": {**req, "open": 40},
                                                 "logic": {"statements": 3, "rules": 0, "facts": 0, "unchecked": 3}}))
    dec = run(25, 4, 4)
    assert dec["decision"] == "stalled" and not dec["reasons"] and dec["holds"]
    # ... unless no constraint can be proposed for them: then the logic rule does not hold the round either
    cur = {**base, "facts": {"part_of": 2}, "n_facts": 2, "requirements": {**req, "open": 25},
           "logic": {"statements": 1, "rules": 0, "facts": 0, "unchecked": 1, "proposals": 0}}
    monkeypatch.setattr(ratchet, "measure", lambda p, rd, cfg=None: cur)
    dec = ratchet.decide(proj, 1, dry=True)
    assert dec["decision"] == "accepted" and not dec.get("holds"), dec
    (r0 / "metrics.json").write_text(json.dumps({**base, "requirements": {**req, "open": 40},
                                                 "logic": {"statements": 3, "rules": 1, "facts": 0, "unchecked": 1}}))
    # no constraint can be proposed for the unreached ones (no shared relation): the logic rule does not bind
    cur_logic = {"statements": 3, "rules": 1, "facts": 0, "unchecked": 1, "proposals": 0}
    cur = {**base, "facts": {"part_of": 2}, "n_facts": 2, "requirements": {**req, "open": 25}, "logic": cur_logic}
    monkeypatch.setattr(ratchet, "measure", lambda p, rd, cfg=None: cur)
    dec = ratchet.decide(proj, 1, dry=True)
    assert dec["decision"] == "accepted" and not dec["reasons"] and not dec.get("holds"), dec
    # new unreached statements alone do not cost the round when the checked ones grow
    dec = run(25, 10, 6)
    assert dec["decision"] == "accepted", dec["reasons"]
    assert "requirements open 40 -> 25" in dec["progress"]
    assert "logic statements a constraint reaches 2 -> 4" in dec["progress"]


def test_ratchet_insists_on_writing_stated_bounds(tmp_path, monkeypatch):
    import ratchet  # noqa: PLC0415
    proj = round0(tmp_path)
    r0, r1 = proj / "rounds" / "r00", proj / "rounds" / "r01"
    r1.mkdir(parents=True)
    m0 = "package P {\n    part def Controller {\n        doc /* Controller. */\n    }\n}\n"
    (r0 / "model.sysml").write_text(m0)
    (r1 / "model.sysml").write_text(m0)
    base = {"gates": {"build": True, "lint": True},
            "truth": {"values": 0, "verified": 0, "truth": 1.0, "by_status": {}, "misplaced_quotes": 0},
            "truth_rows": {}, "coverage": {"score": 0.5, "aspect_pct": {}, "kinds": {}},
            "facts": {"part_of": 1}, "n_facts": 1}
    req = ratchet.requirement_metrics(m0)
    (r0 / "metrics.json").write_text(json.dumps({**base, "requirements": {**req, "numeric_tbd": 5}}))

    def run(n, facts=2):
        cur = {**base, "facts": {"part_of": facts}, "n_facts": facts, "requirements": {**req, "numeric_tbd": n}}
        monkeypatch.setattr(ratchet, "measure", lambda p, rd, cfg=None: cur)
        return ratchet.decide(proj, 1, dry=True)

    dec = run(6)  # a new TBD on a stated bound: rejected
    assert dec["decision"] == "rejected" and any("states a bound: 6 (were 5)" in r for r in dec["reasons"])
    dec = run(5)  # none written: kept, but not growth
    assert dec["decision"] == "stalled" and dec["holds"] and not dec["reasons"]
    dec = run(2)
    assert dec["decision"] == "accepted" and "requirements with a stated bound still TBD 5 -> 2" in dec["progress"]
    # writing bounds is requirement progress: the round is not also held to the logic count
    logic = {"statements": 3, "rules": 1, "facts": 0, "unchecked": 1}
    (r0 / "metrics.json").write_text(json.dumps({**base, "requirements": {**req, "numeric_tbd": 5}, "logic": logic}))
    cur = {**base, "facts": {"part_of": 2}, "n_facts": 2, "requirements": {**req, "numeric_tbd": 2}, "logic": logic}
    monkeypatch.setattr(ratchet, "measure", lambda p, rd, cfg=None: cur)
    assert ratchet.decide(proj, 1, dry=True)["decision"] == "accepted"
    cur["requirements"] = {**req, "numeric_tbd": 5}
    dec = ratchet.decide(proj, 1, dry=True)
    assert dec["decision"] == "rejected" and any("a constraint reaches" in r for r in dec["reasons"])


def test_requirement_metrics_split_adds_nothing():
    import ratchet  # noqa: PLC0415
    one = (
        "package P {\n"
        "    requirement def <'SRS015'> Range {\n"
        "        doc /* Source: Spec.md (line 4): \"shall fly 100 km\" */\n"
        "    }\n"
        "}\n"
    )
    split = (
        "package P {\n"
        "    requirement def <'SRS015a'> RangeA {\n"
        "        doc /* Source: Spec.md (line 4): \"shall fly\" */\n"
        "    }\n"
        "    requirement def <'SRS015b'> RangeB {\n"
        "        doc /* Source: Spec.md (line 4): \"100 km\" */\n"
        "    }\n"
        "}\n"
    )
    a, b = ratchet.requirement_metrics(one), ratchet.requirement_metrics(split)
    assert b["count"] == 2 and a["count"] == 1
    assert (a["sources"], a["ids"]) == (b["sources"], b["ids"]) == (1, 1)


def test_finder_reqs_and_unaddressed_reqs_integration(tmp_path):
    proj = round0(tmp_path)
    wiki = tmp_path / "wiki"
    (wiki / "Current.md").write_text(
        "# Requirements\n\n"
        "NVWK-10054: The controller shall regulate bus voltage at 24 V.\n\n"
        "The safety supervisor is responsible for isolating faulty power rails.\n"
    )
    (wiki / "Archive").mkdir()
    (wiki / "Archive" / "Old.md").write_text(
        "# Old\n\nNVWK-00001: The legacy unit shall draw 10 W.\n"
    )
    r1 = proj / "rounds" / "r01"
    r1.mkdir(parents=True)
    (r1 / "model.sysml").write_text("package P {\n    part def Controller {\n        doc /* C. */\n    }\n}\n")
    reqs = lr.nx.finder_reqs(r1)
    assert [r["key"] for r in reqs] == ["NVWK-10054", "Current.md:5"]
    # Superseded archive item is excluded
    assert all(not r.get("superseded") for r in reqs)

    (r1 / "notes.md").write_text("Addressed NVWK-10054.\n")
    left = lr.nx.unaddressed_reqs(r1, reqs)
    assert left == ["Current.md (line 5)"]

    (r1 / "plan.md").write_text("1. Model safety supervisor from Current.md (line 5)\n")
    assert lr.nx.unaddressed_reqs(r1, reqs) == []


def test_round_lists_runs_every_finder_of_step_one_into_one_file(tmp_path, monkeypatch, capsys):
    import ratchet  # noqa: PLC0415
    import round_lists  # noqa: PLC0415
    proj = round0(tmp_path)
    wiki = tmp_path / "wiki"
    (wiki / "Spec.md").write_text("# Spec\n\nThe pump mass is 12 kg.\n\nThe pump shall deliver 40 L/min.\n")
    (proj / "crate" / "src").mkdir(parents=True)
    (proj / "disputes.jsonl").write_text(json.dumps({"id": "d1", "statement": "Pump contains Valve",
                                                     "status": "open"}) + "\n"
                                         + json.dumps({"id": "d2", "status": "resolved"}) + "\n")
    model = ("package P {\n    part def Pump {\n        doc /* The pump. Source: Spec.md (line 3) */\n"
             "        attribute mass : Real default 13.0 [kg] {\n"
             "            doc /* Source: Spec.md (line 3): \"The pump mass is 12 kg\" */\n        }\n    }\n}\n")
    calls = []

    def fake_cargo(p, args):
        calls.append(args)
        Path(args[args.index("-o") + 1]).write_text(model)
        return 0, ""
    monkeypatch.setattr(ratchet, "_cargo", fake_cargo)
    found = {"findings": [{"code": "skipped_steps", "element": "Cycle.filling", "message": "On `Flood` the run ..."},
                          {"code": "dead_end_state", "element": "Cycle.finished", "message": "no way out"}]}
    lint = tmp_path / "rsysdsl"
    lint.write_text(f"#!/bin/sh\ncat <<'END'\n{json.dumps(found)}\nEND\nexit 1\n")
    lint.chmod(0o755)
    monkeypatch.setattr(ratchet, "RSYSDSL", lint)
    round_lists.main([str(proj), "1"])
    assert calls and calls[0][:3] == ["run", "--bin", "emit-x"]
    text = (proj / "rounds/r01/lists.md").read_text()
    lines = text.splitlines()
    out = capsys.readouterr().out
    titles = ["open disputes (1)", "skipped steps (1)", "coverage", "truth", "behaviour_finder", "gap_report:", "gap_report --values",
              "req_finder", "part_finder"]
    for t in titles:  # every section is there, and the printed line number is its heading
        n = int(next(ln for ln in out.splitlines() if t in ln).split("line ")[1].split(":")[0])
        assert lines[n - 1].startswith("## ") and t in lines[n - 1], (t, lines[n - 1])
    assert "Cycle.filling: On `Flood`" in text and "no way out" not in text
    assert "Pump contains Valve" in text and "d2" not in text  # only the open dispute
    assert "13" in text.split("## truth")[1].split("## ")[0]  # truth flags the value its quote lacks
    assert "shall deliver" in text.split("## req_finder")[1]  # the requirement candidate is listed


def test_a_usage_limit_waits_for_the_reset_and_does_not_count_as_a_try(tmp_path):
    import datetime as dt  # noqa: PLC0415
    run = lr.Run(round0(tmp_path), None, "agent")
    outs = iter([(1, "You've hit your 5-hour limit · resets 2:50pm (UTC)"), (0, "modeled")])
    run.call_agent = lambda cmd, prompt: next(outs)
    slept = []
    run.sleep = slept.append
    run.now = lambda: dt.datetime(2026, 12, 19, 13, 57, tzinfo=dt.timezone.utc)
    assert run.agent("modeler", 1, "prompt") == 0
    assert slept == [53 * 60 + 120]  # to 14:50, and two minutes' margin
    assert [r["rc"] for r in run.log()] == [0]  # only the real call is recorded


def test_limit_wait_reads_the_reset_time():
    import datetime as dt  # noqa: PLC0415
    at = dt.datetime(2026, 12, 19, 23, 30, tzinfo=dt.timezone.utc)
    assert lr.limit_wait("You've hit your limit · resets 1am (UTC)", at) == 90 * 60 + 120  # past midnight
    assert lr.limit_wait("You've hit your limit", at) == 15 * 60  # no time given: try again in a while
    assert lr.limit_wait("modeled 8 items; the 5-hour limit on X", at) is None


RUNNING = """package P {
    item def Pressed;
    part def Oven;
    state def Mode {
        entry; then off;
        state off;
        state filling;
        state hot;
        transition first off accept payload : Pressed if payload.latched do action fill : Fill {
            inout oven = target;
            in wanted = payload.wanted;
        } then filling;
        transition first filling accept when target.level >= target.wanted if target.ok then hot;
        transition first hot accept after target.time [s] do action count : Count {
            inout oven = target;
        } then filling {
            @TBD { reason = "how often"; }
        }
        transition first hot accept Pressed then off;
        transition first filling then off;
    }
}
"""


def test_the_facts_of_a_model_that_runs_include_its_timed_transitions_and_those_with_an_effect():
    """The round that makes a model run replaces events by timers and gives transitions an effect: the ratchet must
    still see them, or it rejects the round because facts are gone."""
    import ledger
    import model_index
    ts = [f for f in ledger.facts(model_index.index(RUNNING)) if f["relation"] == "transition"]
    assert [(f["object"], f["trigger"], f["guard"]) for f in ts] == [
        ("off->filling", "Pressed", "payload.latched"),
        ("filling->hot", "when target.level >= target.wanted", "target.ok"),
        ("hot->filling", "after target.time [s]", ""),
        ("hot->off", "Pressed", ""),
        ("filling->off", "", ""),
    ]
