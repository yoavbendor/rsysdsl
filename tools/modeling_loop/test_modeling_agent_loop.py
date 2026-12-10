"""Unit tests for the modeling loop's v3 helpers (no LLM, no cargo).

Run: `python3 -m pytest tools/modeling_loop` from the rsysdsl repo root (docmem need not be installed).
"""
import importlib.util
import json
import os
import subprocess

import pytest
from pathlib import Path

_SPEC = importlib.util.spec_from_file_location(
    "modeling_agent_loop", Path(__file__).resolve().parent / "modeling_agent_loop.py")
loop = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(loop)
# The prompt embeds docmem's MINI_SKILL.md; these tests check the loop's own text only.
loop._docmem_mini_skill = lambda: "(docmem MINI_SKILL)"


SEEN = {"German submarine U-96 (1940) › Design", "Submarine snorkel › Operational limitations"}
READ = "The boat had a displacement of 769 t when at the surface and 871 t while submerged."


def test_grounding_accepts_exact_path_and_quote():
    code = '/// Source: German submarine U-96 (1940) › Design (line 9): "displacement of 769 t when at the surface"'
    assert loop._grounding_issues(code, SEEN, READ) == []


def test_grounding_flags_path_without_parenthesised_title_and_suggests_it():
    code = '/// Source: German submarine U-96 › Design (line 9): "displacement of 769 t"'
    issues = loop._grounding_issues(code, SEEN, READ)
    assert len(issues) == 1
    assert "German submarine U-96 (1940) › Design" in issues[0]


def test_grounding_flags_paraphrased_quote():
    code = '/// Source: German submarine U-96 (1940) › Design (line 9): "the boat displaced 769 tonnes surfaced"'
    issues = loop._grounding_issues(code, SEEN, READ)
    assert any("Quote not found" in i for i in issues)


def test_grounding_reads_rationale_paths_without_quotes():
    code = '#[sysml::rationale("Source: Submarine snorkel › Operational limitations (line 25): limited to six knots")]'
    assert loop._grounding_issues(code, SEEN, READ) == []


def test_reference_topics(tmp_path):
    ref = tmp_path / ".agents" / "skills" / "rsysdsl-modeling" / "references"
    ref.mkdir(parents=True)
    (ref / "REFERENCE.md").write_text("# T\n\n## skeleton\n\nfirst\n\n## multiplicity\n\nuse mult\n", encoding="utf-8")
    assert loop._rsysdsl_reference(tmp_path, "Multiplicity") == "## multiplicity\n\nuse mult"
    assert loop._rsysdsl_reference(tmp_path, "skeleton") == "## skeleton\n\nfirst"
    assert "Topics: skeleton, multiplicity" in loop._rsysdsl_reference(tmp_path, "nope")


def test_v3_tools_and_prompt():
    names = [t["name"] for t in loop.TOOLS_ANTHROPIC_V3]
    assert names == ["run_docmem", "rsysdsl_reference", "write_files", "edit_file", "finish"]
    prompt = loop._build_system_prompt(Path("/kb"), "s", "goal", "", None)
    assert "Skeleton phase" in prompt and "write_and_test_model" not in prompt


def test_relevant_sections_drop_excluded_and_numberless():
    secs = [
        {"path": "U-boat › Walter turbine", "text": "speed 25 kn", "passages": [{"line": 1, "text": "speed 25 kn"}]},
        {"path": "Type VII submarine › Design", "text": "769 t", "passages": [{"line": 9, "text": "769 t"}]},
        {"path": "Type VII submarine › Legacy", "text": "no numbers", "passages": [{"line": 3, "text": "no numbers"}]},
    ]
    keep = loop._relevant_sections(secs, "Exclude Type II, Walter.")
    assert [s["path"] for s in keep] == ["Type VII submarine › Design"]


def test_unseen_sections_and_batch():
    secs = [
        {"path": "A › x", "text": "a 1", "passages": [{"line": 2, "text": "The boat displaced 769 t at the surface."}]},
        {"path": "A › y", "text": "b 2", "passages": [{"line": 5, "text": "Range was 8,500 nmi at 10 kn."}]},
        {"path": "A › z", "text": "c 3", "passages": [{"line": 7, "text": "Crew of 44 to 52 men."}]},
    ]
    unseen = loop._unseen_sections(secs, {"A › x"}, "... range was 8,500 nmi at 10 kn. ...")
    assert [s["path"] for s in unseen] == ["A › z"]
    shown, text = loop._coverage_batch(secs, max_chars=60)
    assert [s["path"] for s in shown] == ["A › x"]
    assert "(line 2) The boat displaced" in text


def test_rank_sections_puts_goal_matches_first():
    secs = [
        {"path": "U-boat › In film", "text": "A 1981 film about a boat.", "passages": []},
        {"path": "Type VII submarine › Snorkel", "text": "The snorkel allowed diesels to run at 6 kn submerged.", "passages": []},
    ]
    ranked = loop._rank_sections(secs, "Model the snorkel and diesels of the Type VII boat")
    assert ranked[0]["path"] == "Type VII submarine › Snorkel"


def test_plan_variants_tool_and_prompt_only_when_on():
    class A:
        variant_plan = "on"
    assert [t["name"] for t in loop._tools(A, anthropic=True)][:2] == ["run_docmem", "plan_variants"]
    A.variant_plan = "off"
    assert "plan_variants" not in [t["name"] for t in loop._tools(A, anthropic=True)]
    assert "plan_variants" in loop._build_system_prompt(Path("/kb"), "s", "goal", "", None, variant_plan=True)
    assert "plan_variants" not in loop._build_system_prompt(Path("/kb"), "s", "goal", "", None)


def test_plan_variants_puts_platform_and_everywhere_parts_on_base():
    text, plan = loop._plan_variants({"base": "PumpPlatform", "variants": ["P20", "P40", "P60"], "rows": [
        {"part": "Controller", "variants": {"P20": "has", "P40": "has", "P60": "has"}},
        {"part": "Seal kit", "platform": True, "variants": {"P20": "has", "P40": "unstated", "P60": "unstated"}},
        {"part": "Heater", "variants": {"P20": "lacks", "P40": "has", "P60": "has"}},
        {"part": "Display", "variants": {"P60": "has"}},
        {"part": "Booster", "variants": {"P20": "lacks", "P60": "has"}},
    ]})
    p = plan["placement"]
    assert p == {"Controller": "base", "Seal kit": "base", "Heater": "intermediate", "Display": "review",
                 "Booster": "variant"}
    assert "On `PumpPlatform`" in text and "Controller, Seal kit" in text
    single, plan1 = loop._plan_variants({"base": "P", "variants": ["P40"], "rows": []})
    assert "No product line" in single and plan1["placement"] == {}


def test_coverage_batch_labels_variant_from_structure():
    pytest.importorskip("docmem")  # variant_tag comes from docmem.facts
    secs = [{"path": "P40 › Ratings", "doc_title": "P40", "passages": [{"line": 3, "text": "40 m3/h"}]},
            {"path": "Shared platform › Seals", "doc_title": "Platform", "passages": [{"line": 5, "text": "2 seals"}]}]
    _, text = loop._coverage_batch(secs, 10000, ["P20", "P40"])
    assert "### P40 › Ratings  [variant: P40]" in text
    assert "### Shared platform › Seals  [variant: not named; may be shared]" in text
    _, plain = loop._coverage_batch(secs, 10000)
    assert "[variant" not in plain


def test_cargo_cache_store_then_restore_keeps_mtimes(tmp_path):
    a, b = tmp_path / "a", tmp_path / "b"
    (a / "target" / "debug" / "deps").mkdir(parents=True)
    f = a / "target" / "debug" / "deps" / "libx.rlib"
    f.write_text("x")
    import os
    os.utime(f, (1_000_000, 1_000_000))
    cache = tmp_path / "cache" / "k"
    assert loop._cargo_cache_restore(cache, b) is False  # nothing cached yet
    assert loop._cargo_cache_store(cache, a) is True
    assert loop._cargo_cache_store(cache, a) is False  # stored once
    b.mkdir()
    assert loop._cargo_cache_restore(cache, b) is True
    g = b / "target" / "debug" / "deps" / "libx.rlib"
    assert g.read_text() == "x" and int(g.stat().st_mtime) == 1_000_000
    assert loop._cargo_cache_restore(cache, b) is False  # never over an existing target
    assert loop._cargo_cache_dir(tmp_path, "off") is None


def test_standard_goal_terms_are_only_the_product():
    goal = loop.GOAL_TEMPLATE.format(product="the P-series pumps (P20, P40)")
    assert loop._goal_terms(goal) == ["p-series", "p20", "p40", "pumps"]


def test_unit_pattern_is_domain_neutral():
    text = "436.5 mhz downlink, 2400 mah pack, 12 v bus, 6 kn, 19 kg, 600 kpa, 3 of the cards, 2 in a row"
    assert loop._UNIT_NUM.findall(text) == ["436.5 mhz", "2400 mah", "12 v", "6 kn", "19 kg", "600 kpa"]


def test_default_rsysdsl_repo_is_this_checkout():
    assert (loop.REPO_ROOT / "Cargo.toml").exists()
    assert (loop.REPO_ROOT / ".agents" / "skills" / "rsysdsl-modeling" / "MINI_SKILL.md").exists()


def test_resolve_api_token_and_ssl_context(monkeypatch, tmp_path):
    monkeypatch.delenv("DOCMEM_AUTH", raising=False)
    monkeypatch.delenv("DOCMEM_API_KEY", raising=False)
    monkeypatch.delenv("GEMINI_API_KEY", raising=False)
    assert loop._resolve_api_token("explicit-key") == "explicit-key"
    monkeypatch.setenv("DOCMEM_AUTH", "local")
    assert loop._resolve_api_token("explicit-key") == "none"

    monkeypatch.delenv("DOCMEM_CA_BUNDLE", raising=False)
    assert loop._ssl_context() is None
    monkeypatch.setenv("DOCMEM_CA_BUNDLE", str(tmp_path / "missing.pem"))
    with pytest.raises(SystemExit, match="DOCMEM_CA_BUNDLE"):
        loop._ssl_context()


def test_actionable_review_findings_filters_correctly():
    report = {
        "findings": [
            {"id": "F1", "severity": "error", "code": "orphan-requirement"},
            {"id": "F2", "severity": "warning", "code": "duplicate_part_shape"},
            {"id": "F3", "severity": "info", "code": "unperformed_action"},
            {"id": "F4", "severity": "info", "code": "unverified_requirement"},
            {"id": "F5", "severity": "info", "code": "missing_doc"},
        ]
    }
    # info findings never gate finish, not even the cross-view codes
    act = loop._actionable_review_findings(report)
    assert [f["id"] for f in act] == ["F1", "F2"]
    assert loop._actionable_review_findings({"findings": [{"id": "F1", "severity": "info", "code": "missing_doc"}]}) == []


def test_cross_view_info_findings_are_listed_for_information_only():
    report = {"findings": [
        {"id": "F3", "severity": "info", "code": "unperformed_action"},
        {"id": "F4", "severity": "info", "code": "unused_definition"},
        {"id": "F5", "severity": "info", "code": "missing_doc"},
    ]}
    assert loop._actionable_review_findings(report) == []
    assert [f["id"] for f in loop._info_review_findings(report)] == ["F3", "F4"]


def test_finish_review_gate_caps_error_rounds():
    err = [{"id": "F1", "severity": "error", "code": "requirement-evaluation-error"}]
    warn = [{"id": "F2", "severity": "warning", "code": "orphan-requirement"}]
    assert loop._should_block_finish_on_review([], 0) == (False, "")
    # Errors block for at most 4 rounds by default, then finish is allowed
    assert loop._should_block_finish_on_review(err, 0) == (True, "blocking errors 1/4")
    assert loop._should_block_finish_on_review(err, 0, error_tries=3) == (True, "blocking errors 4/4")
    assert loop._should_block_finish_on_review(err, 0, error_tries=4) == (False, "unresolved_review_errors")
    assert loop._should_block_finish_on_review(err, 9, error_tries=5) == (False, "unresolved_review_errors")
    # Non-error findings block up to 2 rounds, then allow finish
    assert loop._should_block_finish_on_review(warn, 0) == (True, "round 1/2")
    assert loop._should_block_finish_on_review(warn, 1) == (True, "round 2/2")
    assert loop._should_block_finish_on_review(warn, 2) == (False, "")


ERR_REPORT = {"findings": [
    {"id": "F1", "severity": "error", "code": "requirement-evaluation-error", "element": "Pump.p20.flow",
     "message": "unit mismatch m3/h vs kg"},
    {"id": "F9", "severity": "info", "code": "unused_definition", "element": "Pump.Spare", "message": "unused"},
]}


def _gate_state(**kw) -> dict:
    st = {"dossier_tries": 0, "error_tries": 0, "reviewed_code_hash": None}
    st.update(kw)
    return st


def test_review_gate_blocks_on_errors_when_markdown_is_empty():
    logs, st = [], _gate_state()
    msg = loop._review_gate_step(lambda: (ERR_REPORT, ""), st, "h1", 4, logs.append)
    assert msg is not None
    assert "requirement-evaluation-error" in msg and "Pump.p20.flow" in msg and "unit mismatch" in msg
    assert "For information (not blocking):" in msg and "unused_definition" in msg
    assert st["dossier_tries"] == 1 and st["error_tries"] == 1 and st["reviewed_code_hash"] is None
    assert any(e.get("status") == "empty_markdown_blocked_from_json" for e in logs)


def test_review_gate_survives_a_review_that_cannot_run():
    # Fix rounds already spent on findings do not use up the retries of a review that fails.
    logs, st = [], _gate_state(dossier_tries=2)

    def boom():
        raise RuntimeError("rsysdsl review failed (bin=rsysdsl, rc=2): no json here")

    msg = loop._review_gate_step(boom, st, "h1", 4, logs.append)
    assert msg is not None and "could not run" in msg and "no json here" in msg
    assert st["review_fail_tries"] == 1 and st["reviewed_code_hash"] is None
    assert loop._review_gate_step(boom, st, "h1", 4, logs.append) is not None  # second try still blocks
    assert st["review_fail_tries"] == 2
    assert loop._review_gate_step(boom, st, "h1", 4, logs.append) is None  # then finish goes through
    assert any(e.get("tool") == "rsysdsl_review" and "no json here" in e.get("error", "") for e in logs)


def test_review_gate_caps_error_rounds_and_logs_unresolved_findings():
    logs, st = [], _gate_state()
    for i in range(4):
        assert loop._review_gate_step(lambda: (ERR_REPORT, "md"), st, f"h{i}", 4, logs.append) is not None
    assert st["error_tries"] == 4
    assert loop._review_gate_step(lambda: (ERR_REPORT, "md"), st, "h-final", 4, logs.append) is None
    assert st["reviewed_code_hash"] == "h-final"
    unresolved = [e for e in logs if e.get("status") == "unresolved_review_errors"]
    assert unresolved and unresolved[0]["findings"][0]["code"] == "requirement-evaluation-error"


def test_review_gate_records_hash_and_residual_text_when_not_blocking():
    warn = {"findings": [{"id": "W1", "severity": "warning", "code": "orphan-requirement",
                          "element": "Pump.R1", "message": "no satisfy"}]}
    logs, st = [], _gate_state(dossier_tries=2)  # warning rounds used up
    assert loop._review_gate_step(lambda: (warn, "md"), st, "h-clean", 4, logs.append) is None
    assert st["reviewed_code_hash"] == "h-clean"
    residual = [e for e in logs if e.get("status") == "residual"]
    assert residual and residual[0]["findings"] == [
        {"code": "orphan-requirement", "severity": "warning", "element": "Pump.R1"}]


def test_review_dossier_always_reemits_the_sysml(tmp_path, monkeypatch):
    crate = tmp_path / "crate"
    (crate / "target").mkdir(parents=True)
    out = crate / "target" / "m.sysml"
    out.write_text("stale", encoding="utf-8")
    calls = []

    def fake_run(cmd, **kw):
        calls.append(cmd)
        if "--bin" in cmd:  # the emit step
            Path(cmd[cmd.index("-o") + 1]).write_text("fresh", encoding="utf-8")
            return subprocess.CompletedProcess(cmd, 0, "", "")
        return subprocess.CompletedProcess(cmd, 0, json.dumps({"findings": [], "summary": {"verdict": "PASS"}}), "")

    monkeypatch.setattr(loop.subprocess, "run", fake_run)
    report, md = loop._run_review_dossier(crate, "m", tmp_path, "rsysdsl", {}, [].append)
    assert any("--bin" in c for c in calls)  # emitted again although the file already existed
    assert out.read_text(encoding="utf-8") == "fresh" and md == "" and report["findings"] == []


def test_rsysdsl_bin_is_pinned_not_chosen_by_mtime(tmp_path):
    repo = tmp_path / "repo"
    rel, dbg = repo / "target" / "release" / "rsysdsl", repo / "target" / "debug" / "rsysdsl"
    rel.parent.mkdir(parents=True)
    dbg.parent.mkdir(parents=True)
    for f in (rel, dbg):
        f.write_text("bin", encoding="utf-8")
        f.chmod(0o755)
    os.utime(rel, (1_000_000, 1_000_000))
    os.utime(dbg, (2_000_000, 2_000_000))  # debug is the newer file
    assert loop._rsysdsl_bin(repo, env={}) == str(rel)
    assert loop._rsysdsl_bin(repo, env={"RSYSDSL_BIN": str(dbg)}) == str(dbg)
    assert loop._rsysdsl_bin(repo, str(dbg), env={"RSYSDSL_BIN": str(rel)}) == str(dbg)
    empty = tmp_path / "empty"
    empty.mkdir()
    assert loop._rsysdsl_bin(empty, env={}) == "rsysdsl"
    with pytest.raises(SystemExit, match="not found"):
        loop._rsysdsl_bin(repo, str(tmp_path / "nope"), env={})
