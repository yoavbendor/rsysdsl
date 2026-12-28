"""Unit tests for the modeling loop's v3 helpers (no LLM, no cargo).

Run: `python3 -m pytest tools/modeling_loop` from the rsysdsl repo root (docmem need not be installed).
"""
import argparse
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


def test_reference_gives_the_topic_pages_of_the_guide():
    pages = loop.REPO_ROOT / ".agents" / "skills" / "rsysdsl-modeling" / "topics"
    listed = next(t for t in loop.TOOLS_ANTHROPIC_V3 if t["name"] == "rsysdsl_reference")["description"]
    for page in pages.glob("*.md"):
        text = page.read_text(encoding="utf-8").strip()
        for topic in (page.stem, page.name, f"topics/{page.name}"):
            assert loop._rsysdsl_reference(loop.REPO_ROOT, topic) == text
        assert page.stem in listed


def test_a_product_line_prompt_has_its_page():
    def prompt(**kw):
        return loop._build_system_prompt(Path("/kb"), "s", "goal", "", loop.REPO_ROOT, **kw)
    title = "# Product lines: several products"
    assert title in prompt(product_line=True) and title not in prompt()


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


def test_a_built_rsysdsl_is_used_instead_of_compiling_it_again(tmp_path):
    exe = tmp_path / "rsysdsl"
    exe.write_text("#!/bin/sh\n")
    exe.chmod(0o755)
    assert loop._rsysdsl_cmd(str(exe)) == [str(exe)]
    assert loop._rsysdsl_cmd(str(tmp_path / "none"))[:2] == ["cargo", "run"]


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


# --- product line in layers (`--product-line on`) ---

SAT_ROWS = [
    {"part": "flight computer", "products": {"Sat0": "has", "Sat05": "has", "Sat1": "has"},
     "adapted": {"Sat1": "MCX-N processor instead of STM32"}},
    {"part": "solar module", "products": {"Sat0": 4, "Sat05": 6, "Sat1": "6"}},
    {"part": "battery card", "platform": True, "products": {"Sat0": "has", "Sat05": "unstated", "Sat1": "unstated"}},
    {"part": "reaction wheel", "products": {"Sat0": "lacks", "Sat05": "has", "Sat1": "has"},
     "group": "attitude control"},
    {"part": "star tracker", "products": {"Sat0": "lacks", "Sat05": "has", "Sat1": "has"}},
    {"part": "cloud camera", "products": {"Sat0": "lacks", "Sat05": "has", "Sat1": "has"}, "group": "CFC"},
    {"part": "heater", "products": {"Sat0": "lacks", "Sat05": "has", "Sat1": "has"}},
    {"part": "diode test card", "products": {"Sat0": "lacks", "Sat05": "has", "Sat1": "lacks"}},
    {"part": "camera", "products": {"Sat1": "has"}},
]


def test_plan_product_line_places_core_features_variants_and_extra_counts():
    text, plan = loop._plan_product_line({"core": "SatCore", "products": ["Sat0", "Sat05", "Sat1"], "rows": SAT_ROWS})
    assert plan["core"] == ["flight computer", "solar module", "battery card"]
    # parts with the same set of products form one feature, named from the sources' word
    assert plan["features"]["AttitudeControl"] == {"products": ["Sat05", "Sat1"],
                                                   "parts": ["reaction wheel"]}
    assert plan["features"]["StarTrackerOption"]["parts"] == ["star tracker", "heater"]
    assert plan["features"]["DiodeTestCard"]["products"] == ["Sat05"]
    # parts with no word stay apart from named groups when two named groups have the same products
    # same products but another word in the sources: a feature of its own
    assert plan["features"]["CFC"] == {"products": ["Sat05", "Sat1"], "parts": ["cloud camera"]}
    # a count that differs: the core has the smallest, a feature adds the rest for the larger products
    extra = plan["features"]["ExtraSolarModule"]
    assert extra["products"] == ["Sat05", "Sat1"] and "the core has 4" in extra["parts"][0]
    assert plan["placement"]["solar module"] == "core x4 + feature extra"
    assert plan["variants"] == [{"part": "flight computer", "product": "Sat1",
                                 "how": "MCX-N processor instead of STM32", "variant": "FlightComputerSat1"}]
    # stated for one product, unstated for the others: the model decides (unstated is not absent)
    assert plan["placement"]["camera"] == "review"
    assert "`Sat1`: features(ExtraSolarModule, AttitudeControl, StarTrackerOption, CFC), adapt(flight_computer = FlightComputerSat1)" in text
    assert "`Sat0`: the core only" in text


def test_plan_product_line_unnamed_part_joins_the_one_named_group():
    rows = [{"part": "wheel", "products": {"A": "lacks", "B": "has"}, "group": "attitude kit"},
            {"part": "gyro", "products": {"A": "lacks", "B": "has"}}]
    _, plan = loop._plan_product_line({"core": "C", "products": ["A", "B"], "rows": rows})
    assert plan["features"] == {"AttitudeKit": {"products": ["B"], "parts": ["wheel", "gyro"]}}


def test_plan_product_line_needs_two_products():
    text, plan = loop._plan_product_line({"core": "C", "products": ["Only"], "rows": SAT_ROWS})
    assert "fewer than 2 products" in text and plan["features"] == {}


def test_product_parts_finds_parts_in_a_products_file():
    ok = "#[sysml::product(core = C, features(F))]\n#[derive(Debug, Clone, Copy)]\npub struct P {}\n"
    assert loop._product_parts(ok) == []
    bad = ok.replace("pub struct P {}", "pub struct P {\n    #[sysml::part]\n    /// the camera\n    pub cam: Camera,\n}")
    assert loop._product_parts(bad) == ["cam"]


def test_product_line_tools_prompt_and_rubric():
    class A:
        product_line = "on"
        variant_plan = "on"
    tools = loop._tools(A, anthropic=False)
    names = [t["function"]["name"] for t in tools]
    assert "plan_product_line" in names and "plan_variants" not in names
    edit = next(t for t in tools if t["function"]["name"] == "edit_file")
    assert edit["function"]["parameters"]["properties"]["file"]["enum"] == list(loop.PRODUCT_LINE_FILES)
    write = next(t for t in tools if t["function"]["name"] == "write_files")
    assert "modules.rs, core.rs, features.rs, products.rs" in write["function"]["description"]
    # the default tools are unchanged
    A.product_line = "off"
    edit = next(t for t in loop._tools(A, anthropic=False) if t["function"]["name"] == "edit_file")
    assert edit["function"]["parameters"]["properties"]["file"]["enum"] == list(loop.PACKAGE_FILES)

    sp = loop._build_system_prompt(Path("/kb"), "s", "goal", "", None, variant_plan=True, product_line=True)
    assert "`src/modules.rs`, `src/core.rs`, `src/features.rs`, `src/products.rs`" in sp
    assert "plan_product_line" in sp and "call `plan_variants` once" not in sp
    plain = loop._build_system_prompt(Path("/kb"), "s", "goal", "", None)
    assert "`src/types.rs`, `src/requirements.rs`" in plain and "plan_product_line" not in plain

    rubric = loop._rubric(True)
    assert rubric.index("5. A TBD") < rubric.index("6. Every part all products") < rubric.index("Then call `finish`")
    assert loop._rubric(False) == loop.RUBRIC


def test_coverage_sections_are_labelled_by_layer():
    pytest.importorskip("docmem")  # variant_tag comes from docmem.facts
    _, plan = loop._plan_product_line({"core": "SatCore", "products": ["Sat0", "Sat05", "Sat1"], "rows": SAT_ROWS})
    secs = [{"path": "Sat05 › Launch", "doc_title": "Sat05", "passages": [{"line": 3, "text": "x"}]},
            {"path": "Bus › Reaction wheel", "doc_title": "Bus", "passages": [{"line": 4, "text": "y"}]},
            {"path": "Bus › Power", "doc_title": "Bus", "passages": [{"line": 5, "text": "z"}]}]
    _, text = loop._coverage_batch(secs, 10000, label=lambda s: loop._layer_label(s, plan))
    assert "### Sat05 › Launch  [layer: product Sat05: its features and module variants]" in text
    assert "### Bus › Reaction wheel  [layer: feature AttitudeControl]" in text
    assert "### Bus › Power  [layer: no product named: probably a module or the core]" in text


def test_plan_product_line_absorbs_a_weaker_models_table():
    """Haiku 4.5 on OreSat: categories as group words, values in status cells, `adapted` for every product."""
    rows = [
        {"part": "C3", "products": {"A": "has", "B": "has", "C": "has"}, "group": "core"},
        {"part": "ADCS card", "products": {"A": "has", "B": "has", "C": "has"}, "group": "adcs"},
        {"part": "Reaction wheel", "products": {"A": "lacks", "B": "4", "C": "4"}, "group": "adcs"},
        {"part": "Frame", "products": {"A": "1U", "B": "2U", "C": "2U"}},
        {"part": "Solar processor", "products": {"A": 4, "B": 6, "C": 6},
         "adapted": {"A": "stm32", "B": "stm32", "C": "mcxn"}},
        {"part": "Battery processor", "products": {"A": "has", "B": "has", "C": "has"},
         "adapted": {"A": "stm32", "B": "stm32", "C": "stm32"}},
    ]
    text, plan = loop._plan_product_line({"core": "Core", "products": ["A", "B", "C"], "rows": rows})
    # "1U" / "2U" mean the product has the frame: core, and a note that it differs per product
    assert "Frame" in plan["core"] and any(n.startswith("Frame: differs per product") for n in plan["notes"])
    # "adcs" also labels a core part, so it is a category, not an option's name
    assert "Adcs" not in plan["features"] and plan["features"]["ReactionWheelOption"]["products"] == ["B", "C"]
    # only the processor that differs is a variant; one listed the same everywhere is not
    assert [(v["part"], v["product"]) for v in plan["variants"]] == [("Solar processor", "C")]
    assert "Values in your table that differ per product" in text


# --- friction a weaker model hit (Haiku 4.5, OreSat) ---

def test_norm_file_strips_the_src_folder():
    assert loop._norm_file("src/modules.rs") == "modules.rs"
    assert loop._norm_file("./src/core.rs") == "core.rs"
    assert loop._norm_file("products.rs") == "products.rs"


def test_fuzzy_replace_ignores_indentation_but_needs_one_match():
    cur = "pub mod m {\n    pub struct A {\n        pub x: f64,\n    }\n}\n"
    out = loop._fuzzy_replace(cur, "pub struct A {\npub x: f64,", "pub struct A {\n    pub y: f64,")
    assert out == "pub mod m {\n    pub struct A {\n        pub y: f64,\n    }\n}\n"
    assert loop._fuzzy_replace(cur + cur, "pub x: f64,", "pub y: f64,") is None  # two matches
    assert loop._fuzzy_replace(cur, "pub z: f64,", "x") is None


def test_skeletonize_turns_numeric_values_into_tbds_and_keeps_the_text():
    code = ('#[sysml::attr(default = 525.0 * KM, unit = "m")]\npub orbit: Quantity<f64>,\n'
            '#[sysml::attr(dimensionless, default = 2.0)]\npub size_u: f64,\n'
            '#[sysml::attr(default = Duty::Potable)]\npub duty: Duty,\n'
            '#[sysml::attr(unit = "kg", tbd_value = "skeleton: mass")]\npub mass: Quantity<f64>,\n')
    out, turned = loop._skeletonize(code)
    assert turned == ["525.0 * KM", "2.0"]
    assert '#[sysml::attr(tbd_value = "skeleton: value 525.0 * KM", unit = "m")]' in out
    assert '#[sysml::attr(dimensionless, tbd_value = "skeleton: value 2.0")]' in out
    assert "#[sysml::attr(default = Duty::Potable)]" in out  # an enum stays: the loop lists it instead
    assert '#[sysml::attr(unit = "kg", tbd_value = "skeleton: mass")]' in out


# --- long runs: cost cap and context compaction ---

def test_usage_usd_prices_each_token_kind():
    u = {"input_tokens": 1_000_000, "output_tokens": 1_000_000, "cache_creation_input_tokens": 1_000_000,
         "cache_read_input_tokens": 1_000_000}
    assert loop._usage_usd(u, (1.0, 5.0, 1.25, 0.1)) == 7.35
    assert loop._prompt_tokens(u) == 3_000_000


def test_compact_messages_keeps_the_task_and_the_recent_turns():
    big = "x" * 5000
    msgs = [{"role": "user", "content": "the task " + big}]
    for i in range(12):
        msgs.append({"role": "assistant", "content": [
            {"type": "tool_use", "id": f"t{i}", "name": "write_files", "input": {"files": {"core.rs": big}}}]})
        msgs.append({"role": "user", "content": [{"type": "tool_result", "tool_use_id": f"t{i}", "content": big}]})
    n = loop._compact_messages(msgs, keep_last=4)
    assert msgs[0]["content"].endswith(big)  # the task is kept whole
    assert msgs[1]["content"][0]["input"]["files"] == {"core.rs": "[file content elided]"}
    assert loop._STUB in msgs[2]["content"][0]["content"] and len(msgs[2]["content"][0]["content"]) < 400
    assert msgs[-1]["content"][0]["content"] == big and msgs[-2]["content"][0]["input"]["files"]["core.rs"] == big
    assert n == len(msgs) - 1 - 4  # one block in each compacted turn
    assert loop._compact_messages(msgs, keep_last=4) == 0  # idempotent


def test_token_count_reads_suffixes_and_none():
    assert loop._token_count("120000") == 120_000 and loop._token_count("120k") == 120_000
    assert loop._token_count("1.5M") == 1_500_000 and loop._token_count("20M") == 20_000_000
    assert loop._token_count("none") == loop._token_count("uncapped") == loop._token_count("0") == 0
    for bad in ("lots", "-5k"):
        with pytest.raises(argparse.ArgumentTypeError):
            loop._token_count(bad)


def test_context_budget_defaults_to_none_and_takes_suffixes():
    ap = argparse.ArgumentParser()
    ap.add_argument("--context-budget", type=loop._token_count, default=0)
    assert ap.parse_args([]).context_budget == 0
    assert ap.parse_args(["--context-budget", "20M"]).context_budget == 20_000_000


def test_too_long_recognizes_the_api_refusal():
    assert loop._too_long('{"error":{"message":"prompt is too long: 215000 tokens > 200000 maximum"}}')
    assert loop._too_long("input length and max_tokens exceed context limit: 199000 + 8192 > 200000")
    assert not loop._too_long("Your credit balance is too low to access the Anthropic API.")


def test_compact_to_fit_keeps_fewer_turns_until_something_shrinks_and_resends_files():
    big = "x" * 5000
    msgs = [{"role": "user", "content": "task"}]
    for i in range(3):
        msgs.append({"role": "assistant", "content": [{"type": "text", "text": "ok"}]})
        msgs.append({"role": "user", "content": [{"type": "tool_result", "tool_use_id": f"t{i}", "content": big}]})
    # keep_last 8 and 4 would leave every turn whole; the fallback to fewer recent turns shrinks something
    n = loop._compact_to_fit(msgs, lambda: "FILES NOW")
    assert n > 0 and msgs[-1]["content"][-1]["text"].endswith("FILES NOW")
    assert loop._compact_to_fit([{"role": "user", "content": "task"}], None) == 0


def test_plan_product_line_reads_rows_sent_as_a_string_and_refuses_broken_ones():
    rows = [{"part": "wheel", "products": {"A": "lacks", "B": "has"}}]
    _, plan = loop._plan_product_line({"core": "C", "products": ["A", "B"], "rows": json.dumps(rows)})
    assert "error" not in plan and plan["features"]["Wheel"]["products"] == ["B"]
    text, plan = loop._plan_product_line({"core": "C", "products": ["A", "B"], "rows": json.dumps(rows) + "}"})
    assert plan["error"].startswith("`rows` must be a list") and text.startswith("ERROR: nothing was planned")
    text, plan = loop._plan_product_line({"core": "C", "products": ["A", "B"], "rows": []})
    assert "no rows" in plan["error"]


# ---------------------------------------------------------------- --kb-mode wiki

def _wiki(tmp_path):
    root = tmp_path / "wiki" / "scope"
    (root / "_index").mkdir(parents=True)
    (root / "Pump.md").write_text(
        "---\ntitle: Pump\n---\n\n> [!info] Source\n> [Open original](x)\n\n# Pump\n\nThe pump is rated 5.5 kW.\n"
        "It runs at 50 Hz.\n\nRelated: [[Motor#Ratings|Motor › Ratings]] (0.81)\n\n## Seals\n\nTwo seals.\n")
    (root / "Motor.md").write_text("# Motor\n\n## Ratings\n\nThe motor gives 6 kW.\n")
    (root / "_index" / "scope topics.md").write_text("# Topics\n\n- [[Pump]] 5 kW\n")
    return root


def test_wiki_read_resolves_link_targets_and_numbers_lines(tmp_path):
    import wiki_kb
    w = wiki_kb.Wiki(_wiki(tmp_path))
    out, rel, lines = w.read("Motor#Ratings")
    assert rel == "Motor.md" and out.splitlines()[1] == "    3| ## Ratings" and "The motor gives 6 kW." in lines
    out, rel, _ = w.read("[[Pump]]", start=10, end=10)
    assert rel == "Pump.md" and "   10| The pump is rated 5.5 kW." in out and "[more:" in out
    assert w.read("Nope")[0].startswith("ERROR") and w.read("../../etc/passwd")[0].startswith("ERROR")
    assert w.list("..").startswith("ERROR") and "Pump.md" in w.list("")


def test_wiki_grep_and_coverage_sections(tmp_path):
    import wiki_kb
    w = wiki_kb.Wiki(_wiki(tmp_path))
    out, hits = w.grep(r"\d+(\.\d+)? kW")
    assert "Pump.md:10: The pump is rated 5.5 kW." in out and ("Motor.md", "The motor gives 6 kW.") in hits
    secs = w.sections()  # index pages and Related lines are not sections
    assert [(s["path"], s["heading"]) for s in secs] == [("Motor.md", "Ratings"), ("Pump.md", "Pump"), ("Pump.md", "Seals")]
    assert secs[1]["passages"] == [{"line": 10, "text": "The pump is rated 5.5 kW. It runs at 50 Hz."}]
    assert w.grep("(")[0].startswith("ERROR")


def test_wiki_grep_same_hits_with_and_without_ripgrep(tmp_path, monkeypatch):
    import shutil
    import wiki_kb
    have_rg = shutil.which("rg") is not None
    w = wiki_kb.Wiki(_wiki(tmp_path))
    patterns = [r"\d+(\.\d+)? kW", "PUMP", r"(?<=rated )5\.5", "no such text"]  # look-behind: rg refuses it
    with_rg = [w.grep(p) for p in patterns]
    monkeypatch.setattr(wiki_kb.shutil, "which", lambda _: None)
    assert [w.grep(p) for p in patterns] == with_rg
    assert "Pump.md:10:" in with_rg[2][0] and with_rg[3][0] == "(no match)"
    if not have_rg:
        import pytest
        pytest.skip("ripgrep not installed: only the Python search was compared")


def test_wiki_mode_tools_and_prompt_drop_docmem():
    import types
    import wiki_kb
    a = types.SimpleNamespace(kb_mode="wiki", product_line="on", variant_plan="off")
    names = [t["name"] for t in loop._tools(a, anthropic=True)]
    assert names[:3] == ["wiki_list", "wiki_read", "wiki_grep"] and "run_docmem" not in names
    assert "plan_product_line" in names and "finish" in names
    text = wiki_kb.prompt_rules(loop.V2_RULES + loop.V3_RULES)
    assert "run_docmem" not in text and "next-fact" not in text and "as docmem print" not in text


PL008_CHECK = """rsysdsl check rc=1
FAIL `rsysdsl check` at stage `lint` (2 issue(s)):

1. [lint warning] `lint` — [PL008] MissionF: products `MissionD` and `MissionF` have the same parts, attribute values and satisfied requirements
   fix: Merge them, or model what tells them apart: a product feature, a module variant, ...
2. [lint warning] `lint` — [PL008] MissionG: products `MissionD` and `MissionG` have the same parts, attribute values and satisfied requirements
"""


def test_skeleton_pl008_only_is_accepted_other_failures_are_not():
    assert loop._only_values_tell_apart(PL008_CHECK) == 2
    mixed = PL008_CHECK + "3. [lint warning] `lint` — [PL004] Profile: empty part\n"
    assert loop._only_values_tell_apart(mixed) == 0
    compile_fail = "rsysdsl check rc=1\nFAIL `rsysdsl check` at stage `rustc` (1 issue(s)):\n\n1. [error] `rustc` — [PL008] x\n"
    assert loop._only_values_tell_apart(compile_fail) == 0
    assert loop._only_values_tell_apart("rsysdsl check rc=0\nPASS") == 0


def test_wiki_sections_carry_line_ranges_and_related_links(tmp_path):
    import wiki_kb
    w = wiki_kb.Wiki(_wiki(tmp_path))
    pump = next(s for s in w.sections() if s["path"] == "Pump.md" and s["heading"] == "Pump")
    assert pump["lines"] == (8, 14) and pump["related"] == [("Motor#Ratings", 0.81)]


def test_related_queue_follows_the_links_of_read_sections_only(tmp_path):
    import wiki_kb
    w = wiki_kb.Wiki(_wiki(tmp_path))
    secs = w.sections()
    assert w.related_queue(secs, {}) == []  # nothing read: nothing to follow
    q = w.related_queue(secs, {"Pump.md": [(10, 10)]})
    assert [(s["path"], s["heading"], s["via"]) for s in q] == [("Motor.md", "Ratings", ("Pump › Pump", 0.81))]
    assert w.related_queue(secs, {"Pump.md": [(10, 10)], "Motor.md": [(1, 5)]}) == []  # target already read


def test_coverage_puts_related_targets_first(tmp_path):
    import wiki_kb
    w = wiki_kb.Wiki(_wiki(tmp_path))
    secs = w.sections()
    seals = next(s for s in secs if s["heading"] == "Seals")
    order = loop._related_first(w, secs, {"Pump.md": [(10, 10)]}, [seals], "")
    assert [(s["path"], s["heading"]) for s in order] == [("Motor.md", "Ratings"), ("Pump.md", "Seals")]
    assert order[0]["via"][1] == 0.81


def _gap_wiki(tmp_path):
    """A product line's wiki: two member pages per product; the J pages share a rover the model lacks."""
    root = tmp_path / "gwiki"
    root.mkdir()
    pages = {
        "Flight 1.md": "# Flight 1\n\nFlight 1 flew the basic lander to the surface and back with the crew of three.\n",
        "Flight 2.md": "# Flight 2\n\nFlight 2 flew the basic lander to the surface and back with the crew of three.\n",
        "Flight 3.md": "# Flight 3\n\nFlight 3 carried the Surface Rover Unit and the lander to the surface for long stays.\n",
        "Flight 4.md": "# Flight 4\n\nFlight 4 carried the Surface Rover Unit and the lander to the surface for long stays.\n",
        "Lander.md": "# Lander\n\nThe lander weighs 15000 kg and stays 34 hours. Its cells give 7.2 V at 5.2 Ah = 37 Wh.\n\n"
                     "Related: [[Flight 3#Flight 3|Flight 3]] (0.91)\n",
        "Parts.md": "# Parts\n\n" + "\n".join(f"Name: part{i}; Kind: {'pump' if i % 2 else 'valve'}; Mass: {i} kg"
                                         for i in range(6)) + "\n",
    }
    for name, text in pages.items():
        (root / name).write_text(text, encoding="utf-8")
    return root


GAP_MODEL = '''package Line {
    part def Lander {
        doc /* The lander. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 15000.0 [kg] {
            doc /* Source: Lander.md (line 3): "The lander weighs 15000 kg" */
        }
    }
    part def Pump {
        doc /* A pump. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute mass : Real default 1.0 [kg] { doc /* Source: Parts.md (line 4): "Kind: pump" */ }
    }
    part def Valve {
        doc /* A valve, used in Parts. */
        @SysmlStdProductLine::PlElement { role = "module"; }
        attribute flow : Real {
            doc /* Not found. */
            @TbdMetadata::TBD { category = "value"; reason = "no valve flow in the wiki; a; b {c}"; }
        }
    }
    part def ShortTrip {
        doc /* Short trips: Flight 1 and 2. */
        @SysmlStdProductLine::PlElement { role = "product"; }
    }
    part def LongTrip {
        doc /* Long trips: Flight 3 and 4. */
        @SysmlStdProductLine::PlElement { role = "product"; }
    }
}
'''


def test_gap_report_parses_roles_values_sources_and_tbds():
    import gap_report
    m = gap_report.parse_model(GAP_MODEL)
    els = m["elements"]
    assert els["Lander"]["role"] == "module" and els["LongTrip"]["role"] == "product"
    assert els["Lander"]["attrs"]["mass"]["value"].startswith("15000.0")
    assert els["Valve"]["attrs"]["flow"]["tbd"] == "no valve flow in the wiki; a; b {c}"
    assert ("Lander.md", 3, "The lander weighs 15000 kg") in m["quotes"]
    terms = gap_report.model_terms(m)
    assert "flight 3" in terms["LongTrip"] and "flight 4" in terms["LongTrip"]  # "Flight 3 and 4"


def test_gap_report_finds_unused_values_contrast_tbds_and_siblings(tmp_path):
    import gap_report
    wiki = _gap_wiki(tmp_path)
    model = tmp_path / "m.sysml"
    model.write_text(GAP_MODEL, encoding="utf-8")
    seen = tmp_path / "seen.txt"  # the modeler read the lander page only
    seen.write_text((wiki / "Lander.md").read_text(encoding="utf-8"), encoding="utf-8")
    gaps = gap_report.report(model, wiki, [seen])
    by = {}
    for g in gaps:
        by.setdefault(g["kind"], []).append(g)
    unused = by["read_unused"][0]  # the cited paragraph's other values
    assert unused["what"].startswith("cited for another value") and "7.2 V" in unused["what"] and "15000" not in unused["what"]
    assert any("`Surface Rover Unit`" in g["what"] and g["element"] == "LongTrip" for g in by["product_contrast"])
    assert any("Valve.flow" in g["what"] for g in by["open_tbd"])
    assert any(g["element"] == "Valve" and "`mass`" in g["what"] for g in by["sibling"])  # 2 of 3 modules have one
    assert all(0 <= g["score"] <= 1 for g in gaps)


def test_harvest_lists_a_cited_passages_other_values_and_respects_the_log(tmp_path):
    import harvest
    wiki = _gap_wiki(tmp_path)
    model = tmp_path / "m.sysml"
    model.write_text(GAP_MODEL, encoding="utf-8")
    items = harvest.harvest(model, wiki)
    got = {(it["item"], it["why"]) for it in items}
    assert ("7.2 V", "cited") in got and ("37 Wh", "cited") in got and ("15000 kg", "cited") not in got
    assert ("34 hours", "cited") in got  # same passage as the cited mass
    first = next(it for it in items if it["item"] == "7.2 V")
    assert first["context"].startswith("Its cells give 7.2 V") and first["line"] == 3
    log = tmp_path / "outcomes.jsonl"
    harvest.decide(log, first["id"], "modeled", "Lander", known=first)
    assert all(it["item"] != "7.2 V" for it in harvest.harvest(model, wiki, log=log))
    # since: only what the new model cites for the first time (a fill), with its section's neighbours
    old = tmp_path / "old.sysml"
    old.write_text(GAP_MODEL, encoding="utf-8")
    new = tmp_path / "new.sysml"
    new.write_text(GAP_MODEL.replace('Source: Parts.md (line 4): "Kind: pump"',
                                     'Source: Flight 3.md (line 3): "carried the Surface Rover Unit"'), encoding="utf-8")
    fresh = harvest.harvest(new, wiki, since=old, names=True)
    # the quote is on both long-trip pages, so both passages are newly cited; nothing from the rest of the wiki
    assert fresh and {it["path"] for it in fresh} <= {"Flight 3.md", "Flight 4.md"} and fresh[0]["why"] == "newly cited"


def test_gap_report_drops_decided_items_and_puts_fill_harvest_first(tmp_path):
    import gap_report
    import harvest
    wiki = _gap_wiki(tmp_path)
    model = tmp_path / "m.sysml"
    model.write_text(GAP_MODEL, encoding="utf-8")
    seen = tmp_path / "seen.txt"
    seen.write_text((wiki / "Lander.md").read_text(encoding="utf-8"), encoding="utf-8")
    log = tmp_path / "outcomes.jsonl"
    for it in harvest.harvest(model, wiki):
        if it["path"] == "Lander.md":
            harvest.decide(log, it["id"], "out_of_scope", known=it)
    assert not [g for g in gap_report.report(model, wiki, [seen], log)
                if g["kind"] == "read_unused" and g["evidence"][0]["path"] == "Lander.md"]
    old = tmp_path / "old.sysml"
    old.write_text(GAP_MODEL.replace("The lander weighs 15000 kg", "nothing"), encoding="utf-8")
    gaps = gap_report.report(model, wiki, [seen], since=old)
    assert gaps[0]["kind"] == "harvest" and gaps[0]["evidence"][0]["path"] == "Lander.md"


def test_harvest_since_counts_a_new_quote_on_an_already_cited_passage(tmp_path):
    import harvest
    wiki = _gap_wiki(tmp_path)
    old = tmp_path / "old.sysml"
    old.write_text(GAP_MODEL, encoding="utf-8")
    new = tmp_path / "new.sysml"  # a fill quotes another sentence of the paragraph the model already cited
    new.write_text(GAP_MODEL.replace('attribute mass : Real default 15000.0 [kg] {',
                                     'attribute stay : Real default 34.0 * H {\n doc /* Source: Lander.md (line 3): '
                                     '"stays 34 hours" */ }\n        attribute mass : Real default 15000.0 [kg] {'),
                   encoding="utf-8")
    items = {it["item"] for it in harvest.harvest(new, wiki, since=old)}
    assert {"7.2 V", "37 Wh"} <= items and "34 hours" not in items  # 34 hours is modeled now (`34.0 * H`)


TABLE_MODEL = GAP_MODEL.replace('''        doc /* Short trips: Flight 1 and 2. */''', '''        doc /* Short trips: Flight 1 and 2. */
        attribute launchDate : String { doc /* Source: Trips.md (line 3): "Flight: Flight 1" */ }''')


def _table_wiki(tmp_path):
    wiki = _gap_wiki(tmp_path)
    (wiki / "Trips.md").write_text(
        "# Trips\n\n"
        "Flight: Flight 1; Rocket: Hopper; Crew: Ann, Bo; Launch date: 1 May; Seats: 3\n\n"
        "Flight: Flight 2; Rocket: Hopper; Crew: Cy, Di; Launch date: 9 June; Seats: 3\n\n"
        "Flight: Flight 3; Rocket: Leaper; Crew: Ed, Flo; Launch date: 2 July; Seats: 3\n\n"
        "Flight: Flight 4; Rocket: Leaper; Crew: Gus, Hal; Launch date: 4 Aug; Seats: 3\n\n"
        "| Part | Mass |\n| --- | --- |\n| [[Pump]] | 2 kg |\n| [[Valve]] | 1 kg |\n", encoding="utf-8")
    return wiki


def test_tables_judge_columns_not_cells(tmp_path):
    import gap_report
    import tables
    import wiki_kb
    wiki = _table_wiki(tmp_path)
    c = gap_report.Corpus(wiki_kb.Wiki(wiki), gap_report.parse_model(TABLE_MODEL), gap_report.seen_shingles([]))
    assert tables.parse_row("1; Portrait: x; Name: Ann; Mission: Apollo 11; LM, Eagle") == \
        {"#": "1", "Portrait": "x", "Name": "Ann", "Mission": "Apollo 11; LM, Eagle"}
    flights = tables.table_of(c, "Trips.md", 3)
    assert flights and len(flights["rows"]) == 4 and tables.key_column(flights) == "Flight"
    assert set(tables.row_elements(c, flights).values()) == {"ShortTrip", "LongTrip"}
    cols = {x["item"]: x for x in tables.column_items(c, flights)}
    # Rocket sets the products apart, Seats is the same on all: both asked once; Crew differs per flight and no
    # attribute names it: left out; Launch date differs per flight but ShortTrip.launchDate names it: asked
    assert cols["Rocket"]["class"] == "distinguishing" and "LongTrip = Leaper" in cols["Rocket"]["context"]
    assert cols["Seats"]["class"] == "constant"
    assert "Crew" not in cols and cols["Launch date"]["attribute"] == "ShortTrip.launchDate"
    parts = tables.table_of(c, "Trips.md", 13)
    assert parts and tables.row_elements(c, parts) == {13: "Pump", 14: "Valve"}


def test_harvest_lists_a_cited_tables_columns_once(tmp_path):
    import harvest
    wiki = _table_wiki(tmp_path)
    model = tmp_path / "m.sysml"
    model.write_text(TABLE_MODEL, encoding="utf-8")
    items = [it for it in harvest.harvest(model, wiki) if it["path"] == "Trips.md"]
    # no cells, no Crew; Mass: the parts table gives the pump 2 kg, the model 1 kg
    assert sorted(it["item"] for it in items) == ["Launch date", "Mass", "Rocket", "Seats"]
    log = tmp_path / "outcomes.jsonl"
    rocket = next(it for it in items if it["item"] == "Rocket")
    harvest.decide(log, rocket["id"], "modeled", "LongTrip", known=rocket)
    assert "Rocket" not in {it["item"] for it in harvest.harvest(model, wiki, log=log)}


def test_decide_checks_the_reason_against_the_model_and_wiki(tmp_path):
    import gap_report
    import harvest
    wiki = _gap_wiki(tmp_path)
    m = gap_report.parse_model(GAP_MODEL)
    ok = lambda *a, **k: harvest.check(*a, **k) == ""  # noqa: E731
    assert ok("modeled", "15000 kg", m, wiki, element="Lander.mass")
    assert not ok("modeled", "7.2 V", m, wiki, element="Lander.mass")       # not in the model
    assert not ok("modeled", "7.2 V", m, wiki, element="Lander.voltage")    # no such attribute
    assert not ok("duplicate", "1 kg", m, wiki, element="Valve.flow")       # attribute has no value
    assert ok("duplicate", "1 kg", m, wiki, element="Pump.mass")
    assert ok("not_a_value", "1966", m, wiki, what="date") and not ok("not_a_value", "x", m, wiki, what="mine")
    assert not ok("out_of_scope", "7.2 V", m, wiki, about="the lander battery")   # the model has a lander
    assert ok("out_of_scope", "7.2 V", m, wiki, about="ground station dish")
    assert not ok("contradicted", "15000 kg", m, wiki, source="Lander.md:1")
    (wiki / "Other.md").write_text("# Other\n\nThe lander weighs 14000 kg.\n", encoding="utf-8")
    assert ok("contradicted", "15000 kg", m, wiki, source="Other.md:3")


def test_coverage_asks_the_languages_questions_of_every_element():
    import coverage
    import model_index
    gh = Path(__file__).resolve().parents[2] / "tests/fixtures/haiku_t3/greenhouse_r2.sysml"
    ix = model_index.load(gh)
    mode = ix["elements"]["ClimateMode"]
    assert mode["kind"] == "state" and len(mode["states"]) == 5 and mode["refs"] == [("part", "target", "ClimateController")]
    assert {"from": "normal", "trigger": "SensorDropout", "guard": "", "to": "sensorFault"} in mode["transitions"]
    assert ("airSensor.readingOut", "controller.tempIn", "interface") in ix["elements"]["GreenhouseR2System"]["connects"]
    cov = coverage.coverage(ix)
    states = {r["element"]: r["state"] for r in cov["rows"] if r["question"] == "states"}
    assert states["ClimateController"] == "filled" and states["ElectricHeater"] == "open"
    assert cov["aspect_pct"]["interfaces"] > 0.8 and cov["aspects"]["behaviour"]["filled"] >= 5
    # a model of parts and values only: behaviour, interfaces and requirements are asked and all open
    plain = coverage.coverage(model_index.index(GAP_MODEL))
    assert plain["aspect_pct"]["behaviour"] == 0 and plain["aspect_pct"]["product_line"] is not None
    assert plain["score"] < cov["score"]


TRUTH_MODEL = '''package Line {
    part def Pump {
        attribute mass : Real default 0.9071847 [kg] { doc /* Source: Parts.md (line 3): "The pump weighs 2 lb" */ }
        attribute stages : Integer default 3 { doc /* Source: Parts.md (line 5): "a three-stage pump" */ }
        attribute heads : Integer default 3 { doc /* Source: Parts.md (line 7): "heads A, B and C" */ }
        attribute flow : Real default 9.0 [L/s] { doc /* Source: Parts.md (line 3): "The pump weighs 2 lb" */ }
        attribute power : Real default 40.0 [W] { doc /* Source: Parts.md (line 1): "draws 40 W" */ }
        attribute duty : Real default 5.0 [h] { doc /* Source: Parts.md (line 7): "runs 6 h a day" */ }
        attribute guess : Real default 5.0 [h];
    }
}
'''


def test_truth_check_reads_each_value_on_its_cited_line(tmp_path):
    import truth
    wiki = tmp_path / "wiki"
    wiki.mkdir()
    (wiki / "Parts.md").write_text("# Parts\n\nThe pump weighs 2 lb and is a [three-stage](x) pump.\n\n"
                                   "Ours is a three-stage pump.\n\nIt has heads A, B and C.\n\nIt draws 40 W.\n",
                                   encoding="utf-8")
    m = tmp_path / "m.sysml"
    m.write_text(TRUTH_MODEL, encoding="utf-8")
    st = {r["subject"].split(".")[1]: r["status"] for r in truth.check(m, wiki)["rows"]}
    assert st == {"mass": "verified",          # 2 lb = 0.907 kg
                  "stages": "verified",        # "three"
                  "heads": "derived_count",    # A, B and C
                  "flow": "value_not_in_quote",
                  "power": "quote_moved",      # the page changed: the quote is on line 9 now
                  "duty": "quote_not_on_line",
                  "guess": "no_source"}


def test_ledger_reports_new_lost_changed_and_renamed_facts(tmp_path):
    import ledger
    import model_index
    led = tmp_path / "ledger.jsonl"
    m = tmp_path / "m.sysml"
    m.write_text(GAP_MODEL, encoding="utf-8")
    d = ledger.update(led, m, 0)
    assert d["new"] and not d["lost"]
    n0 = len(ledger.read(led))
    # rename Pump -> FeedPump (same value and source), change the lander's mass, drop the valve's TBD
    m.write_text(GAP_MODEL.replace("part def Pump", "part def FeedPump").replace("15000.0 [kg]", "14000.0 [kg]")
                 .replace('@TbdMetadata::TBD { category = "value"; reason = "no valve flow in the wiki; a; b {c}"; }',
                          ""), encoding="utf-8")
    d = ledger.diff(ledger.read(led), ledger.facts(model_index.load(m)))
    assert [(o["subject"], f["subject"]) for o, f in d["renamed"]] == [("Pump.mass", "FeedPump.mass")]
    assert [f["value"] for _, f in d["changed"]] == ["14000.0 [kg]"]
    assert [r["subject"] for r in d["lost"]] == ["Valve.flow"]
    ledger.retract(led, "tbd|Valve.flow|", "the flow is stated after all")
    assert ledger.read(led)["tbd|Valve.flow|"]["status"] == "retracted" and len(ledger.read(led)) == n0


def test_a_port_fact_cites_the_ports_own_source():
    import ledger as lg
    import model_index as mi
    text = """package P {
    part def Board {
        doc /* A board. */
        port rf : ~RfPort {
            doc /* Source: page.md (line 7): "UHF radio" */
        }
        port can : CanPort;
    }
    port def RfPort;
    port def CanPort;
}
"""
    ports = {f["object"]: f["sources"] for f in lg.facts(mi.index(text)) if f["relation"] == "has_port"}
    assert ports["RfPort"] == [{"path": "page.md", "line": 7, "quote": "UHF radio"}]
    assert ports["CanPort"] == []


def test_part_finder_lists_what_a_passage_says_an_element_has(tmp_path):
    import part_finder
    wiki = tmp_path / "wiki"
    wiki.mkdir()
    (wiki / "Rover.md").write_text(
        "# Rover\n\nThe drill unit has a carbide bit, a torque sensor and a dust shield.\n\n"
        "Our team has many friends.\n", encoding="utf-8")
    m = tmp_path / "m.sysml"
    m.write_text('''package P {
    part def DrillUnit {
        doc /* Source: Rover.md (line 3): "The drill unit" */
        part sensor : TorqueSensor;
    }
    part def TorqueSensor;
}
''', encoding="utf-8")
    hits = part_finder.find(m, wiki)
    assert len(hits) == 1 and hits[0]["line"] == 3
    assert hits[0]["new"] == ["a carbide bit", "a dust shield"]  # the torque sensor is modeled; the team is not about an element


def test_named_value_finds_spec_lines_under_a_heading_that_names_an_element(tmp_path):
    import gap_report
    wiki = tmp_path / "wiki"
    wiki.mkdir()
    (wiki / "Pump.md").write_text(
        "# Pump\n\n## Booster pump\n\nMass: 2 lb\n\nThrust: 300 lbf\n\n## Team\n\nThe team met 4 h a day.\n", encoding="utf-8")
    m = tmp_path / "m.sysml"
    m.write_text('''package P {
    part def BoosterPump {
        attribute mass : Real default 0.90718474 [kg] { doc /* Source: Other.md (line 1): "2 lb" */ }
    }
}
''', encoding="utf-8")
    model = gap_report.parse_model(m.read_text())
    c = gap_report.Corpus(gap_report.wiki_kb.Wiki(wiki), model, set())
    hits = {g["evidence"][0]["line"]: g["quantities"] for g in gap_report.named_value(c)}
    assert hits == {7: ["300 lbf"]}  # 2 lb is modeled (in kg); the team section names no element


def test_review_lists_redisputed_and_stale_disputes_and_records_a_ruling(tmp_path):
    import review
    (tmp_path / "rounds" / "r04").mkdir(parents=True)
    rows = [{"id": "a", "key": "k1", "round": 1, "status": "fixed", "fixed_round": 2},
            {"id": "a", "key": "k1", "round": 3, "status": "open"},   # disputed again after its fix
            {"id": "b", "key": "k2", "round": 1, "status": "open"},   # open three rounds
            {"id": "c", "key": "k3", "round": 4, "status": "open"}]   # new: the modeler's turn first
    review.write(tmp_path, rows)
    assert {r["id"]: r["why"][0].split(":")[0] for r in review.pending(tmp_path)} == {"a": "redisputed", "b": "stale"}
    review.rule(tmp_path, "a", "overrule", "a fair reading", 4)
    review.rule(tmp_path, "b", "uphold", "the judge is right", 4)
    st = {(r["id"], r["status"], r.get("review")) for r in review.read(tmp_path)}
    assert ("a", "overruled", "overrule") in st and ("b", "open", "uphold") in st
    assert review.pending(tmp_path) == []


def _next():
    import sys
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import next as nx
    return nx


def _round(proj, n, decision=None, progress=(), notes=None, judged=True):
    d = proj / "rounds" / f"r{n:02d}"
    d.mkdir(parents=True, exist_ok=True)
    if notes is not None:
        (d / "notes.md").write_text(notes)
    if decision:
        (d / "decision.json").write_text(json.dumps({"round": n, "decision": decision, "progress": list(progress)}))
    if judged:
        for f in ("judge_batch.md", "judge_verdicts.jsonl", "judge.json"):
            (d / f).write_text("{}")
    return d


def test_next_walks_the_stages_and_the_round_steps(tmp_path):
    nx = _next()
    proj = tmp_path / "p"
    assert nx.where(proj, "W")["stage"] == "1"
    (proj / "crate").mkdir(parents=True)
    (proj / "crate" / "Cargo.toml").write_text('[package]\nname="x"\n[[bin]]\nname = "emit-x"\npath = "src/bin/emit.rs"\n')
    st = nx.where(proj, "W", build=False)
    assert st["stage"] == "2" and "--bin emit-x --wiki W" in st["next"][0]
    (proj / "config.json").write_text(json.dumps({"wiki": "W", "bin": "emit-x"}))
    _round(proj, 0, "baseline")
    st = nx.where(proj)
    assert st["title"] == "improve: round 1, modeler" and "BRIEF_ROUND.md" in st["next"][0]
    d = _round(proj, 1, notes="# notes", judged=False)
    assert nx.where(proj)["next"][0].endswith("ratchet.py round " + str(proj) + " 1")
    (d / "decision.json").write_text(json.dumps({"decision": "accepted", "progress": ["true values 1 -> 2"]}))
    assert "judge.py prepare" in nx.where(proj)["next"][0]
    (d / "judge_batch.md").write_text("x")
    assert "BRIEF_JUDGE.md" in nx.where(proj)["next"][0]
    (d / "judge_verdicts.jsonl").write_text("")
    assert "judge.py apply" in nx.where(proj)["next"][0]
    (d / "judge.json").write_text("{}")
    (proj / "disputes.jsonl").write_text(json.dumps({"id": "a", "key": "k", "round": 1, "status": "fixed",
                                                     "fixed_round": 1}) + "\n"
                                         + json.dumps({"id": "a", "key": "k", "round": 1, "status": "open"}) + "\n")
    st = nx.where(proj)
    assert st["title"] == "improve: round 1, reviewer" and "review.py list" in st["next"][0]


def test_next_stop_rule(tmp_path):
    nx = _next()
    proj = tmp_path / "p"
    (proj / "crate").mkdir(parents=True)
    (proj / "config.json").write_text(json.dumps({"wiki": "W", "bin": "emit-x"}))
    _round(proj, 0, "baseline")
    _round(proj, 1, "accepted", ["true values 1 -> 2"], "Lists used up: no")
    _round(proj, 2, "accepted", ["coverage 40% -> 41%"], "Lists used up: no")
    assert nx.where(proj)["title"] == "improve: round 3, modeler"  # r1 grew the model
    _round(proj, 3, "stalled", [], "Lists used up: no")
    st = nx.where(proj)
    assert st["stage"] == "4" and "added no true value" in st["stop"]["why"]
    (proj / "disputes.jsonl").write_text(json.dumps({"id": "a", "key": "k", "round": 3, "status": "open"}) + "\n")
    assert nx.where(proj)["stage"] == "3"  # an open dispute keeps the loop going
    (proj / "disputes.jsonl").write_text(json.dumps({"id": "a", "key": "k", "round": 3, "status": "fixed"}) + "\n")
    _round(proj, 4, "accepted", ["true values 2 -> 3"], "notes\nLists used up: yes\n")
    _round(proj, 5, "accepted", ["true values 3 -> 4"], "Lists used up: yes")
    st = nx.where(proj)
    assert st["stage"] == "4" and "used up in r04 and r05" in st["stop"]["why"]


def test_judge_passage_shows_the_table_header_of_a_cited_row(tmp_path):
    import sys
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import judge
    rows = ["# Variants", "", "| | A-1 | A-2 |", "|---|---|---|", "| Seats | 100 | 120 |", "| Span | 28 m | 29 m |",
            "| Mass | 50 t | 55 t |", "| Range | 2 km | 3 km |", "", "Prose after."]
    (tmp_path / "P.md").write_text("\n".join(rows) + "\n")
    out = judge.passage(tmp_path, {"path": "P.md", "line": 7})
    assert "    3| " in out and "A-2" in out and "55 t" in out  # header row 3 shown though the window is 5-9
    prose = judge.passage(tmp_path, {"path": "P.md", "line": 10})
    assert "    3| " not in prose


def test_restore_makes_cargo_rebuild(tmp_path):
    import sys, tarfile, time
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import ratchet
    crate = tmp_path / "crate" / "src"
    crate.mkdir(parents=True)
    (crate / "lib.rs").write_text("// r0\n")
    r0 = tmp_path / "rounds" / "r00"
    r0.mkdir(parents=True)
    ratchet.snapshot(tmp_path, r0)
    old = time.time() - 3600
    with tarfile.open(r0 / "src.tar") as t:  # the archived member keeps the old mtime
        assert t.getmember("src/lib.rs").mtime <= time.time()
    (crate / "lib.rs").write_text("// r1, rejected\n")
    os.utime(crate / "lib.rs", (old, old))
    ratchet.restore(tmp_path, r0)
    lib = tmp_path / "crate" / "src" / "lib.rs"
    assert lib.read_text() == "// r0\n" and lib.stat().st_mtime > time.time() - 60


# --- review remarks: unit-aware truth check -----------------------------------------------------------------

def _truth():
    import sys
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import truth
    return truth


@pytest.mark.parametrize("value,quote", [
    ("298.15 [K]", "an operating temperature of 25 °C"),
    ("233.15 [K]", "rated down to -40 °C"),
    ("250000.0 [Pa]", "a tank pressure of 2.5 bar"),
    ("16777216.0", "16 MiB of flash"),
    ("0.005 [s]", "a 5 ms control loop"),
    ("50.0 [Hz]", "spins at 3000 rpm"),
    ("0.0033 [A]", "draws 3.3 mA"),
    ("120000.0 [N]", "27,000 lbf of thrust"),  # 27000 lbf = 120102 N
    ("0.0254 [m]", "a 1 in gap"),
])
def test_truth_accepts_unit_conversions(value, quote):
    t = _truth()
    assert t.value_in_quote(value, quote), (value, quote)


@pytest.mark.parametrize("value,quote", [
    ("40.0 [K]", "rated down to -40 °C"),            # sign and offset lost
    ("-40.0", "rated to 40 °C"),                     # a sign the quote does not state... as a temperature
    ("328.08 [m]", "a dry mass of 100 kg"),          # ft factor applied to a mass
    ("3600.0 [kg]", "a burn of 1 h"),                # time factor applied to a mass
    ("101325.0 [m]", "a hull of 1 m"),               # atm factor applied to a length
    ("2.5 [Pa]", "a tank pressure of 2.5 bar"),      # the number as written, in the wrong unit
])
def test_truth_rejects_wrong_dimension_or_sign(value, quote):
    t = _truth()
    assert not t.value_in_quote(value, quote), (value, quote)


def test_truth_keeps_plain_numbers_and_unknown_units():
    t = _truth()
    assert t.value_in_quote("3", "three engines")
    assert t.value_in_quote("650.0 [CustomUnitMetadata::ft3]", "| Cargo | 650 ft3 |")
    assert t.value_in_quote("18.4 [m^3]", "| Cargo | 650 ft3 |")                 # 650 ft3 = 18.41 m3
    assert t.value_in_quote("5556.5 [kg]", "a mass of 12,250 lb")
    assert t.value_in_quote("17.81 [m]", "a length of 58 ft 5 in")              # the sum of two stated parts
    assert t.value_in_quote("121430.0 [N]", "91.63-121.43 kN")                   # the upper end of a range


# --- review remarks: finders ----------------------------------------------------------------------------------

def _corpus(tmp_path, pages: dict, model_text: str):
    import gap_report
    wiki = tmp_path / "wiki"
    wiki.mkdir(exist_ok=True)
    for name, text in pages.items():
        (wiki / name).write_text(text, encoding="utf-8")
    model = gap_report.parse_model(model_text)
    return gap_report, gap_report.Corpus(gap_report.wiki_kb.Wiki(wiki), model, set())


@pytest.mark.parametrize("text,found", [
    ("a 5 ms loop", "5 ms"), ("rated to -40 °C", "-40 °C"), ("at 2.5 bar", "2.5 bar"), ("16 MiB of flash", "16 MiB"),
    ("draws 3.3 mA", "3.3 mA"), ("a 12 mm bolt", "12 mm"), ("at 3000 rpm", "3000 rpm"), ("a 50 Ω load", "50 Ω"),
    ("120 dBm", "120 dBm"), ("1 Gbps link", "1 Gbps"), ("25 Nm of torque", "25 Nm"), ("9 kPa", "9 kPa"),
])
def test_quantity_finds_engineering_units(text, found):
    import gap_report
    assert found in [x.strip() for x in gap_report.QUANTITY.findall(text)], text


def test_named_value_does_not_count_a_number_held_in_another_dimension(tmp_path):
    gr, c = _corpus(tmp_path, {"Pump.md": "# Pump\n\n## Booster pump\n\nPressure: 4.5359237 bar\n"}, '''package P {
    part def BoosterPump {
        attribute mass : Real default 4.5359237 [kg] { doc /* Source: Other.md (line 1): "10 lb" */ }
    }
}
''')
    hits = [q for g in gr.named_value(c) for q in g["quantities"]]
    assert hits == ["4.5359237 bar"]  # a mass of the same number does not hold a pressure


def test_pipe_table_values_of_unread_pages_are_listed(tmp_path):
    gr, c = _corpus(tmp_path, {"Pumps.md": "# Pumps\n\n## Specifications\n\n| | Booster pump | Main pump |\n|---|---|---|\n"
                               "| Mass | 12 kg | 40 kg |\n| Flow | 3 kg/s | 9 kg/s |\n| Vendor | Acme | Acme |\n"},
                    '''package P {
    part def BoosterPump {
        attribute mass : Real default 12.0 [kg] { doc /* Source: Other.md (line 1): "12 kg" */ }
    }
    part def MainPump {
        doc /* The main pump. */
    }
}
''')
    gaps = [g for g in gr.pipe_table_values(c)]
    got = {(g["element"], q) for g in gaps for q in g["quantities"]}
    assert ("BoosterPump", "3 kg/s") in got and ("MainPump", "40 kg") in got and ("MainPump", "9 kg/s") in got
    assert not any(q == "12 kg" for _, q in got)  # already modeled
    assert all(g["evidence"][0]["path"] == "Pumps.md" for g in gaps)
    assert "pipe_table" in gr.VALUE_KINDS


def test_conflict_finder_lists_another_page_stating_another_value(tmp_path):
    gr, c = _corpus(tmp_path, {
        "Spec.md": "# Spec\n\nThe booster pump has a mass of 12 kg.\n",
        "Thermal ICD.md": "# Thermal ICD\n\nBooster pump mass: 14 kg, dissipation 45 W.\n",
        "Other.md": "# Other\n\nThe main pump has a mass of 14 kg.\n"}, '''package P {
    part def BoosterPump {
        attribute mass : Real default 12.0 [kg] { doc /* Source: Spec.md (line 3): "a mass of 12 kg" */ }
    }
}
''')
    cs = gr.conflicts(c)
    assert len(cs) == 1, cs
    g = cs[0]
    assert g["kind"] == "conflict" and g["element"] == "BoosterPump" and "mass" in g["what"]
    assert g["evidence"][0]["path"] == "Thermal ICD.md" and "14 kg" in g["what"] and "Spec.md" in g["what"]


def test_model_terms_keep_two_letter_acronyms(tmp_path):
    import gap_report
    model = gap_report.parse_model('''package P {
    part def RfAmplifier {
        doc /* The radio frequency (RF) amplifier. */
    }
    part def HvBus {
        doc /* The bus. */
    }
    part def Io {
        doc /* In and out. */
    }
}
''')
    terms = gap_report.model_terms(model)
    assert "rf" in terms["RfAmplifier"] and "hv bus" in terms["HvBus"]
    assert "rf" not in terms.get("Io", []) and terms.get("Io") == []  # one short word alone names nothing


def test_conflict_finder_ignores_other_elements_far_values_and_rounding(tmp_path):
    gr, c = _corpus(tmp_path, {
        "Spec.md": "# Spec\n\nThe booster pump has a mass of 12.2 kg.\n",
        "A.md": "# A\n\nThe booster pump and the main pump differ: the main pump mass is 40 kg.\n",
        "B.md": "# B\n\nThe booster pump mass grew over the years, and a new hall of 900 kg cranes was built.\n",
        "C.md": "# C\n\nThe booster pump has a mass of about 12 kg.\n"}, '''package P {
    part def BoosterPump {
        attribute mass : Real default 12.2 [kg] { doc /* Source: Spec.md (line 3): "a mass of 12.2 kg" */ }
    }
    part def MainPump {
        doc /* The main pump. */
    }
}
''')
    assert gr.conflicts(c) == []


def test_pipe_table_keeps_a_duration_whole(tmp_path):
    gr, c = _corpus(tmp_path, {"Flights.md": "# Flights\n\n| Flight | Duration |\n|---|---|\n| Booster pump test | 04 h, 36 m, 24 s |\n"},
                    '''package P {
    part def BoosterPump {
        doc /* The booster pump. */
    }
}
''')
    assert [g["quantities"] for g in gr.pipe_table_values(c)] == [["04 h, 36 m, 24 s"]]


# --- review remarks: judge coverage and wide rows -----------------------------------------------------------

def _judge_proj(tmp_path, values: int):
    import ledger
    wiki = tmp_path / "wiki"
    wiki.mkdir(exist_ok=True)
    (wiki / "P.md").write_text("# P\n\n" + "".join(f"Pump {k} has a mass of {k + 10} kg.\n" for k in range(8)))
    proj = tmp_path / "proj"
    (proj / "rounds").mkdir(parents=True, exist_ok=True)
    (proj / "config.json").write_text(json.dumps({"wiki": str(wiki), "bin": "x"}))
    attrs = "".join(f'        attribute mass{k} : Real default {k + 10}.0 [kg] {{ doc /* Source: P.md (line {k + 3}): '
                    f'"Pump {k} has a mass of {k + 10} kg" */ }}\n' for k in range(values))
    return proj, ledger, f"package Q {{\n    part def Pump {{\n        doc /* The pump. */\n{attrs}    }}\n}}\n"


def test_judge_drains_facts_no_earlier_batch_judged(tmp_path):
    import judge
    proj, ledger, m0 = _judge_proj(tmp_path, 5)
    r0 = proj / "rounds" / "r00"
    r0.mkdir()
    (r0 / "model.sysml").write_text(m0)
    ledger.update(proj / "ledger.jsonl", r0 / "model.sysml", 0)
    b0 = judge.prepare(proj, 0, sample=3)
    assert len(b0) == 3
    _, _, m1 = _judge_proj(tmp_path, 6)
    r1 = proj / "rounds" / "r01"
    r1.mkdir()
    (r1 / "model.sysml").write_text(m1)
    ledger.update(proj / "ledger.jsonl", r1 / "model.sysml", 1)
    b1 = judge.prepare(proj, 1, sample=3)
    keys0 = {b["key"] for b in b0}
    keys1 = [b["key"] for b in b1]
    assert "Pump.mass5|" in keys1[0]                   # this round's new fact first
    assert len(keys1) == 3 and not keys0 & set(keys1)    # then the backlog: round-0 facts no batch judged
    b2 = judge.prepare(proj, 1, sample=20)
    judged = keys0 | {b["key"] for b in b2}
    assert len(judged) == 6                               # every fact judged once across the two batches
    assert "backlog" in (r1 / "judge_batch.md").read_text()


def test_a_retracted_fact_added_back_is_recorded_and_judged_again(tmp_path):
    import judge
    import model_index
    proj, ledger, m3 = _judge_proj(tmp_path, 3)
    led = proj / "ledger.jsonl"
    for n, text in ((0, m3), (1, _judge_proj(tmp_path, 2)[2]), (2, m3)):  # mass2 in, out (retracted), back
        rd = proj / "rounds" / f"r{n:02d}"
        rd.mkdir()
        (rd / "model.sysml").write_text(text)
        if n == 1:
            ledger.retract(led, "has_value|Pump.mass2|", "the passage is about another pump", 1)
        if n == 2:
            d = ledger.diff(ledger.read(led), ledger.facts(model_index.load(rd / "model.sysml")))
            assert [(o["status"], f["key"]) for o, f in d["revived"]] == [("retracted", "has_value|Pump.mass2|")]
        ledger.update(led, rd / "model.sysml", n)
    r = ledger.read(led)["has_value|Pump.mass2|"]
    assert (r["status"], r["round"], r["revived_from"]) == ("active", 2, 1)
    assert r["retract_reason"] == "the passage is about another pump"
    batch = judge.prepare(proj, 2, sample=1)
    assert batch[0]["key"] == "has_value|Pump.mass2|"
    assert "retracted in round 1: the passage is about another pump" in batch[0]["statement"]


def test_judge_passage_pairs_a_wide_rows_cells_with_their_headers(tmp_path):
    import judge
    head = "| Variant | " + " | ".join(f"V{k}" for k in range(20)) + " |"
    row = "| Mass | " + " | ".join(f"{1000 + k * 37},500 lb ({k * 11 + 500} kg) extra words here" for k in range(20)) + " |"
    (tmp_path / "W.md").write_text(f"# W\n\n## Specs\n\n{head}\n|---|\n{row}\n")
    out = judge.passage(tmp_path, {"path": "W.md", "line": 7})
    assert "V18: 1666,500 lb (698 kg)" in out  # the 18th column, past any 400-character cut, with its header


def test_wiki_grep_shows_the_match_in_a_long_line(tmp_path):
    import wiki_kb
    (tmp_path / "L.md").write_text("# L\n\n" + "x " * 400 + "the needle value 42 kg" + " y" * 100 + "\n")
    out, _ = wiki_kb.Wiki(tmp_path).grep("needle")
    assert "needle value 42 kg" in out


# --- review remarks: a re-exported wiki moves lines -----------------------------------------------------------

def test_rebase_moves_line_numbers_of_unchanged_quotes_and_reports_gone_ones(tmp_path):
    import rebase
    wiki = tmp_path / "wiki"
    wiki.mkdir()
    crate = tmp_path / "crate" / "src"
    crate.mkdir(parents=True)
    (crate / "lib.rs").write_text(
        '/// Source: P.md (line 3): "a mass of 12 kg"\n'
        '/// Source: P.md (line 5): "a flow of 3 kg/s"\n'
        '#[sysml::rationale("Source: P.md (line 7): \\"a thrust of 9 kN\\"")]\n'
        '/// Source: Q.md (line 2): "unchanged"\n')
    # the re-export added two lines at the top of P.md and dropped the flow sentence
    (wiki / "P.md").write_text("# P\nRelated: [[X]]\n\nnew line\nThe pump has a mass of 12 kg.\n\n\n"
                               "x\nThe engine has a thrust of 9 kN.\n")
    (wiki / "Q.md").write_text("# Q\nunchanged\n")
    res = rebase.rebase(tmp_path / "crate", wiki, write=True)
    text = (crate / "lib.rs").read_text()
    assert '(line 5): "a mass of 12 kg"' in text and '(line 9): \\"a thrust of 9 kN' in text
    assert '(line 2): "unchanged"' in text
    assert res["moved"] == 2 and [g["quote"] for g in res["gone"]] == ["a flow of 3 kg/s"]


def test_stop_rule_checks_a_lists_used_up_claim_against_the_value_finders(tmp_path):
    nx = _next()
    proj = tmp_path / "p"
    (proj / "crate").mkdir(parents=True)
    (proj / "config.json").write_text(json.dumps({"wiki": "W", "bin": "emit-x"}))
    _round(proj, 0, "baseline")
    _round(proj, 1, "accepted", ["true values 1 -> 2"], "Skipped: Pump.md (line 7): not stated\nLists used up: yes")
    _round(proj, 2, "accepted", ["true values 2 -> 3"], "Lists used up: yes")
    left = [{"kind": "named_value", "score": 0.9, "evidence": [{"path": "Pump.md", "line": 7}]},
            {"kind": "pipe_table", "score": 0.8, "evidence": [{"path": "Spec.md", "line": 12}]}]
    rule = nx.stop_rule(proj, value_gaps=lambda d: left)
    assert not rule["stop"] and "Spec.md (line 12)" in rule["why"]  # r02 never addressed it
    rule = nx.stop_rule(proj, value_gaps=lambda d: left[:1] if d.name == "r01" else [])
    assert rule["stop"]


# --- the corporate-shaped wiki: docmem's vault of tools/corporate_corpus.py (docmem), copied as a fixture -------

CORPORATE = Path(__file__).resolve().parent / "fixtures" / "corporate_wiki"
CORPORATE_MODEL = '''package CoolantSkid {
    part def PumpController {
        doc /* The pump controller commands the coolant pump speed over the control bus. */
        attribute power : Real default 45.0 [W] {
            doc /* Source: Engineering - System Specification.md (line 45): "The pump controller power is 45 W at 24 V" */
        }
    }
    part def PressureSensor {
        doc /* The pressure sensor measures outlet pressure. */
    }
    part def CoolantPump {
        doc /* The coolant pump. */
    }
}
'''


def _corporate():
    import gap_report
    return gap_report, gap_report.Corpus(gap_report.wiki_kb.Wiki(CORPORATE), gap_report.parse_model(CORPORATE_MODEL),
                                         set())


def test_corporate_conflict_finds_the_thermal_icd():
    gr, c = _corporate()
    paths = {g["evidence"][0]["path"] for g in gr.conflicts(c)}
    assert any(p.startswith("Thermal ICD") for p in paths), paths  # either copy of the document


def test_corporate_conflict_skips_superseded_and_draft_revisions():
    gr, c = _corporate()
    paths = {g["evidence"][0]["path"] for g in gr.conflicts(c)}
    assert not {"Archive - System Specification.md", "Drafts - System Specification.md"} & paths


def test_corporate_conflict_lists_one_document_once():
    gr, c = _corporate()
    assert sum(g["evidence"][0]["path"].startswith("Thermal ICD") for g in gr.conflicts(c)) == 1


@pytest.mark.parametrize("value,quote", [
    ("253.15 [K]", "Operating temperature: -20 °C to 50 °C"), ("323.15 [K]", "-20 °C to 50 °C"),
    ("400000.0 [Pa]", "at least 120 L/min at 4 bar"), ("0.002 [m^3/s]", "deliver at least 120 L/min"),
    ("500000.0 [bit/s]", "| CAN | 500 kbps |"), ("0.2 [s]", "within 200 ms"), ("2.5 [A]", "| 2.5 A |"),
])
def test_corporate_units_match_across_scales(value, quote):
    import truth
    assert truth.value_in_quote(value, quote)


def test_corporate_variant_table_names_the_variant_column():
    gr, c = _corporate()
    whats = [g["what"] for g in gr.pipe_table_values(c) if g["evidence"][0]["path"].startswith("Engineering")]
    assert any("SKID-B0" in w and "3.0 kW" in w for w in whats), whats
    assert any("SKID-B1" in w and "4.0 kW" in w for w in whats), whats


def test_corporate_icd_rows_go_to_the_element_a_cell_names():
    """An ICD row (`| PumpSpeedCmd | Pump controller | Coolant pump | CAN | 500 kbps |`) names its elements in cells,
    not in the row label or the header."""
    gr, c = _corporate()
    got = [g for g in gr.pipe_table_values(c) if g["evidence"][0]["path"] == "SKID-B1-ICD.md"]
    assert any(g["element"] == "PumpController" and "1 Mbps" in g["quantities"] and "Rate" in g["what"] for g in got), got


@pytest.mark.parametrize("text", ["Kennedy, LC-37B", "H-1b x8", "pad 39B-2"])
def test_quantity_skips_identifiers_with_a_dash(text):
    import gap_report
    assert gap_report.QUANTITY.findall(text) == [], text


def test_quantity_keeps_the_upper_end_of_a_range():
    import gap_report
    assert [q.strip() for q in gap_report.QUANTITY.findall("a 4-20 mA loop")] == ["20 mA"]


def test_cell_named_elements_are_read_from_interface_tables_only(tmp_path):
    gr, c = _corpus(tmp_path, {"Missions.md": "# Missions\n\n## Flights\n\n| Year | Vehicle | Payload |\n|---|---|---|\n"
                               "| 1966 | Booster pump | 340 kg |\n"}, '''package P {
    part def BoosterPump {
        doc /* The booster pump. */
    }
}
''')
    assert gr.pipe_table_values(c) == []


# --- review of the corporate fixture: four bugs ----------------------------------------------------------------

def test_corporate_bom_rows_reach_the_part_a_description_names():
    """docmem's worksheet tables start with a `Row` number column, and a BOM names its part in a description cell
    that also carries a rating ("Pump controller, 24 V")."""
    gr, c = _corporate()
    got = [g for g in gr.pipe_table_values(c) if g["evidence"][0]["path"] == "BOM-Skid BOM.md"]
    assert any(g["element"] == "PumpController" and "1.8 kg" in g["quantities"] and "Mass" in g["what"] for g in got), got
    assert any(g["element"] == "CoolantPump" and "38 kg" in g["quantities"] for g in got), got
    assert not any(g["element"] == "PumpController" and "38 kg" in g["quantities"] for g in got)


def test_a_value_held_by_one_part_is_still_listed_for_another(tmp_path):
    gr, c = _corpus(tmp_path, {"Power.md": "# Power\n\n## Sensor\n\nThe pressure sensor is supplied with 24 V.\n"},
                    '''package P {
    part def PumpController {
        attribute supply : Real default 24.0 [V] { doc /* Source: Other.md (line 1): "24 V" */ }
    }
    part def PressureSensor {
        doc /* The pressure sensor. */
    }
}
''')
    got = {(g["element"], q) for g in gr.named_value(c) for q in g["quantities"]}
    assert ("PressureSensor", "24 V") in got, got


def test_each_table_of_a_section_keeps_its_own_header(tmp_path):
    gr, c = _corpus(tmp_path, {"P.md": "# P\n\n## Specs\n\n| | Booster pump |\n|---|---|\n| Mass | 12 kg |\n\nTiming:\n\n"
                                       "| Signal | Period |\n|---|---|\n| Booster pump | 5 ms |\n"},
                    "package P {\n    part def BoosterPump {\n        doc /* x */\n    }\n}\n")
    whats = [g["what"] for g in gr.pipe_table_values(c)]
    assert any("5 ms" in w and "column 'Period'" in w for w in whats), whats
    assert not any("'Signal'" in w and "column 'Booster pump'" in w for w in whats), whats


def test_rebase_dispute_of_a_structural_fact_does_not_crash(tmp_path):
    import rebase
    proj = tmp_path / "proj"
    rd = proj / "rounds" / "r01"
    rd.mkdir(parents=True)
    (rd / "model.sysml").write_text('''package P {
    part def Skid {
        part pump : Pump { doc /* Source: Spec.md (line 3): "the skid holds one pump" */ }
    }
    part def Pump {
        doc /* The pump. */
    }
}
''', encoding="utf-8")
    n = rebase.open_disputes(proj, [{"path": "Spec.md", "quote": "the skid holds one pump"}], 1)
    rows = [json.loads(x) for x in (proj / "disputes.jsonl").read_text().splitlines()]
    assert n == len(rows) >= 1 and all(r["verdict"] == "source_changed" for r in rows)
    assert "Pump" in rows[0]["statement"]


VISION_PAGE = ("# Pump\n\n## Overview\n\nThe booster pump is rated 4 kW.\n\n## AI-generated description: Figure 2\n\n"
               "> [!warning] AI-generated description: not from the source. A model described a figure; check the figure "
               "before citing anything below.\n\nThe figure shows the booster pump at 7 kW.\n")


def test_ai_generated_sections_are_marked_and_not_verified(tmp_path):
    import truth
    import wiki_kb
    wiki = tmp_path / "wiki"
    wiki.mkdir()
    (wiki / "Pump.md").write_text(VISION_PAGE, encoding="utf-8")
    secs = {s["heading"]: s for s in wiki_kb.Wiki(wiki).sections()}
    assert secs["AI-generated description: Figure 2"].get("vision") and not secs["Overview"].get("vision")
    fig = {"value": "7000.0 [W]", "sources": [{"path": "Pump.md", "line": 11, "quote": "the booster pump at 7 kW"}]}
    txt = {"value": "4000.0 [W]", "sources": [{"path": "Pump.md", "line": 5, "quote": "The booster pump is rated 4 kW"}]}
    assert truth.check_fact(fig, wiki)["status"] == "vision_text"
    assert truth.check_fact(txt, wiki)["status"] == "verified"
    gr, c = _corpus(tmp_path, {"Pump.md": VISION_PAGE}, "package P {\n    part def BoosterPump {\n        doc /* x */\n    }\n}\n")
    vis = [g for g in gr.named_value(c) if "7 kW" in g["quantities"]]
    assert vis and all("AI-generated" in g["what"] for g in vis), vis


def test_corporate_wiki_sections_read_revision_status_and_copies():
    import wiki_kb
    secs = wiki_kb.Wiki(CORPORATE).sections()
    status = {s["path"]: s.get("revision") for s in secs}
    assert status["Archive-ICD.md"] == "superseded" and status["Drafts - System Specification.md"] == "draft"
    assert status["SKID-B0-ICD.md"] is None and status["Engineering - System Specification.md"] is None
    same = {s["path"]: s.get("same_as") for s in secs}
    assert same["Thermal ICD.md"] == ["Thermal ICD (2).md"] and same["Thermal ICD (2).md"] == ["Thermal ICD.md"]


def test_corporate_old_revision_values_rank_below_current_ones():
    gr, c = _corporate()
    items = gr.pipe_table_values(c)
    old = [g for g in items if g["evidence"][0]["path"] == "Archive-ICD.md"]
    cur = [g for g in items if g["evidence"][0]["path"] == "SKID-B0-ICD.md"]
    assert old and cur and all("superseded revision" in g["what"] for g in old)
    assert max(g["score"] for g in old) < min(g["score"] for g in cur)


def test_ratchet_counts_a_value_backed_only_by_a_figure_description_as_false():
    """truth.py's `vision_text`: the value is not in the source's text, so the ratchet treats it as false."""
    import ratchet
    assert ratchet._bad({"truth": {"by_status": {"vision_text": 2, "verified": 5}}}) == 2


# --- decided gaps: one file per project, kept across rounds ---------------------------------------------------

DECIDE_MODEL = '''package P {
    part def PumpController {
        doc /* The pump controller. */
        attribute power : Real default 45.0 [W] {
            doc /* Source: Spec.md (line 3): "The pump controller power is 45 W" */
        }
    }
}
'''
DECIDE_PAGES = {"Spec.md": "# Spec\n\nThe pump controller power is 45 W.\n\n"
                           "The pump controller was released on 12 May with 3 boards.\n",
                "Log.md": "# Log\n\n| | Pump controller |\n|---|---|\n| Weight | 1.8 kg |\n"}


def _decide_proj(tmp_path):
    import ratchet
    wiki = tmp_path / "wiki"
    wiki.mkdir()
    for k, v in DECIDE_PAGES.items():
        (wiki / k).write_text(v, encoding="utf-8")
    proj = tmp_path / "proj"
    rd = proj / "rounds" / "r01"
    rd.mkdir(parents=True)
    (rd / "model.sysml").write_text(DECIDE_MODEL, encoding="utf-8")
    (proj / "config.json").write_text(json.dumps({"wiki": str(wiki), "bin": "emit-p"}), encoding="utf-8")
    return proj, wiki, rd, ratchet.gap_log(proj)


def test_gap_log_is_one_file_in_the_project(tmp_path):
    import ratchet
    p = ratchet.gap_log(tmp_path)
    assert p == tmp_path / "gap_decisions.jsonl" and p.exists() and p.read_text() == ""
    p.write_text('{"id": "x", "decision": "not_a_value"}\n')
    assert ratchet.gap_log(tmp_path).read_text() != ""  # never truncated


def test_decide_takes_page_line_and_item_as_the_finders_print_them(tmp_path):
    import subprocess
    proj, wiki, rd, log = _decide_proj(tmp_path)
    T = Path(__file__).resolve().parent
    run = subprocess.run(["python3", str(T / "harvest.py"), "decide", "--log", str(log), "--model",
                          str(rd / "model.sysml"), "--path", "Log.md", "--line", "5", "--item", "1.8 kg",
                          "--decision", "out_of_scope", "--about", "a spare board in the store"],
                         capture_output=True, text=True)
    assert run.returncode == 0, run.stderr
    import harvest
    assert harvest.item_id("Log.md", 5, "1.8 kg") in harvest.read_log(log)


def test_decided_value_gaps_leave_every_finder_list(tmp_path):
    import gap_report as gr
    import harvest
    proj, wiki, rd, log = _decide_proj(tmp_path)
    before = [g for g in gr.report(rd / "model.sysml", wiki, [], log) if g["kind"] in ("pipe_table", "named_value")]
    assert any("1.8 kg" in g["quantities"] for g in before), before
    harvest.decide(log, harvest.item_id("Log.md", 5, "1.8 kg"), "out_of_scope", about="a spare board",
                   known={"item": "1.8 kg", "path": "Log.md", "line": 5})
    after = [g for g in gr.report(rd / "model.sysml", wiki, [], log) if g["kind"] in ("pipe_table", "named_value")]
    assert not any("1.8 kg" in g["quantities"] for g in after), after


def test_stop_rule_counts_a_decided_gap_as_addressed(tmp_path):
    import harvest
    import next as nx
    proj, wiki, rd, log = _decide_proj(tmp_path)
    (rd / "notes.md").write_text("Nothing left.\nLists used up: yes\n")
    assert any("Log.md" in u for u in nx.unaddressed(rd, nx.finder_values(rd)))
    harvest.decide(log, harvest.item_id("Log.md", 5, "1.8 kg"), "out_of_scope", about="a spare board",
                   known={"item": "1.8 kg", "path": "Log.md", "line": 5})
    assert not any("Log.md" in u for u in nx.unaddressed(rd, nx.finder_values(rd)))


def test_a_decision_that_no_longer_holds_is_reopened(tmp_path):
    import gap_report as gr
    import harvest
    proj, wiki, rd, log = _decide_proj(tmp_path)
    harvest.decide(log, harvest.item_id("Spec.md", 3, "45 W"), "modeled", element="PumpController.power",
                   known={"item": "45 W", "path": "Spec.md", "line": 3})
    harvest.decide(log, harvest.item_id("Spec.md", 5, "3 boards"), "not_a_value", what="count",
                   known={"item": "3 boards", "path": "Spec.md", "line": 5})
    assert harvest.recheck(log, rd / "model.sysml", wiki) == []
    gone = rd / "gone.sysml"
    gone.write_text(DECIDE_MODEL.replace("attribute power", "attribute rating"), encoding="utf-8")
    reopened = harvest.recheck(log, gone, wiki)
    assert [r["id"] for r in reopened] == [harvest.item_id("Spec.md", 3, "45 W")]
    decided = harvest.read_log(log)
    assert harvest.item_id("Spec.md", 3, "45 W") not in decided  # open again
    assert harvest.item_id("Spec.md", 5, "3 boards") in decided
    assert harvest.recheck(log, gone, wiki) == []  # reopened once


def test_ratchet_rechecks_decided_gaps_against_the_kept_model(tmp_path):
    import harvest
    import ratchet
    proj, wiki, rd, log = _decide_proj(tmp_path)
    harvest.decide(log, harvest.item_id("Spec.md", 3, "45 W"), "modeled", element="PumpController.power",
                   known={"item": "45 W", "path": "Spec.md", "line": 3})
    assert ratchet.recheck_gaps(proj, rd) == []
    (rd / "model.sysml").write_text(DECIDE_MODEL.replace("attribute power", "attribute rating"), encoding="utf-8")
    assert ratchet.recheck_gaps(proj, rd) == [harvest.item_id("Spec.md", 3, "45 W")]


def test_a_tbd_that_gets_its_value_is_filled_not_lost(tmp_path):
    import ledger
    import model_index
    led = tmp_path / "ledger.jsonl"
    m = tmp_path / "m.sysml"
    m.write_text(GAP_MODEL, encoding="utf-8")
    ledger.update(led, m, 0)
    filled = GAP_MODEL.replace(
        '''        attribute flow : Real {
            doc /* Not found. */
            @TbdMetadata::TBD { category = "value"; reason = "no valve flow in the wiki; a; b {c}"; }
        }''', '''        attribute flow : Real default 3.0 [L/s] { doc /* Source: Parts.md (line 4): "3 L/s" */ }''')
    assert filled != GAP_MODEL
    m.write_text(filled, encoding="utf-8")
    d = ledger.diff(ledger.read(led), ledger.facts(model_index.load(m)))
    assert not d["lost"]
    assert [(o["subject"], f["subject"]) for o, f in d["filled"]] == [("Valve.flow", "Valve.flow")]
    ledger.update(led, m, 1)
    assert ledger.read(led)["tbd|Valve.flow|"]["status"] == "filled"
    m.write_text(filled.replace("default 3.0 [L/s]", "default 4.0 [L/s]"), encoding="utf-8")
    assert not ledger.diff(ledger.read(led), ledger.facts(model_index.load(m)))["lost"]  # stays filled


def test_a_requirement_tbd_replaced_by_its_bound_is_filled_not_lost():
    import ledger
    led = {"tbd|Ftpp3_1_16|": {"key": "tbd|Ftpp3_1_16|", "relation": "tbd", "subject": "Ftpp3_1_16", "object": "",
                               "value": "prose", "status": "active"},
           "tbd|Other|": {"key": "tbd|Other|", "relation": "tbd", "subject": "Other", "object": "",
                          "value": "prose", "status": "active"}}
    now = [{"key": "has_value|Ftpp3_1_16.limit|", "relation": "has_value", "subject": "Ftpp3_1_16.limit",
            "object": "", "value": "0.06 [s]", "sources": []}]
    d = ledger.diff(led, now)
    assert [(o["subject"], f["subject"]) for o, f in d["filled"]] == [("Ftpp3_1_16", "Ftpp3_1_16.limit")]
    assert [r["subject"] for r in d["lost"]] == ["Other"]  # a TBD dropped with no value is still lost


# --- what the first lifecycle_run with a small model hit ---

SCOPE_MODEL = '''package P {
    part def BatteryCard {
        doc /* The battery card. */
        attribute capacity : Real {
            doc /* Not stated. */
            @TbdMetadata::TBD { category = "value"; reason = "the wiki gives no capacity"; }
        }
    }
    part def Backplane {
        doc /* The backplane. */
    }
}
'''


def test_out_of_scope_is_refused_for_an_element_name_not_for_a_generic_word():
    import harvest
    import model_index
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        m = Path(d) / "m.sysml"
        m.write_text(SCOPE_MODEL, encoding="utf-8")
        model = harvest.load_model(m) if hasattr(harvest, "load_model") else model_index.load(m)
    chk = lambda about: harvest.check("out_of_scope", "AR9271", model, None, about=about)  # noqa: E731
    assert chk("the radio card's wifi chip part number") == ""       # "card" alone names nothing
    assert chk("the camera card processor") == ""
    assert chk("the battery card charger") != ""                      # names BatteryCard
    assert chk("a backplane connector") != ""                         # names Backplane


def test_a_value_the_wiki_does_not_state_is_decided_as_a_tbd():
    import harvest
    import model_index
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        m = Path(d) / "m.sysml"
        m.write_text(SCOPE_MODEL, encoding="utf-8")
        model = model_index.load(m)
    assert harvest.check("tbd", "capacity", model, None, element="BatteryCard.capacity") == ""
    assert harvest.check("tbd", "capacity", model, None, element="BatteryCard.mass") != ""
    filled = SCOPE_MODEL.replace('''attribute capacity : Real {
            doc /* Not stated. */
            @TbdMetadata::TBD { category = "value"; reason = "the wiki gives no capacity"; }
        }''', 'attribute capacity : Real default 5.2;')
    with tempfile.TemporaryDirectory() as d:
        m = Path(d) / "m.sysml"
        m.write_text(filled, encoding="utf-8")
        assert harvest.check("tbd", "capacity", model_index.load(m), None, element="BatteryCard.capacity") != ""


def test_truth_reads_version_labels_word_numbers_with_units_and_line_ranges(tmp_path):
    import ledger
    import truth
    assert truth.value_in_quote("13", "compliant to the [Developer Specification](https://x.org) v13 and later")
    assert truth.value_in_quote("2", "Version 2 of the board")
    assert truth.value_in_quote("14 [day]", "built for two week missions")
    assert truth.value_in_quote("2", "built for two week missions")
    assert not truth.value_in_quote("3", "built for two week missions")
    assert not truth.value_in_quote("13", "the card v12 and v14")
    src = ledger._sources('Source: Spec.md (lines 3-5): "the third line"')
    assert src == [{"path": "Spec.md", "line": 3, "quote": "the third line", "to": 5}]
    (tmp_path / "Spec.md").write_text("a\nb\nfirst line\nsecond line\nthe third line\n", encoding="utf-8")
    assert truth.find_quote(tmp_path, dict(src[0]))[0] == "on_line"
    assert truth.find_quote(tmp_path, {"path": "Spec.md", "line": 3, "quote": "the third line"})[0] == "quote_near_line"


def test_a_decided_table_column_leaves_the_list_by_the_item_gap_report_prints(tmp_path):
    import gap_report as gr
    import harvest
    log = tmp_path / "gap_decisions.jsonl"
    g = {"kind": "table_value", "score": 2, "element": "", "item": "opd_always_on", "what": "column opd_always_on",
         "evidence": [{"path": "cards.csv.md", "line": 5}]}
    assert gr.drop_decided([dict(g)], log) == [g]
    harvest.decide(log, harvest.item_id("cards.csv.md", 5, "opd_always_on"), "out_of_scope",
                   about="a power-switch flag", known={"item": "opd_always_on", "path": "cards.csv.md", "line": 5})
    assert gr.drop_decided([dict(g)], log) == []
    g2 = dict(g, evidence=[{"path": "other.csv.md", "line": 9}])
    assert gr.drop_decided([g2], log) == []  # a column decided once is decided wherever it appears


def test_the_judge_sees_the_cited_row_whole_and_json_rows_as_cells(tmp_path):
    import judge
    cells = [{"column": k, "value": f"value{k}", "header": f"h{k}"} for k in range(1, 12)]
    row = json.dumps({"row": 18, "cells": cells})
    (tmp_path / "t.md").write_text("# Rows\n\n" + row + "\n\n" + row + "\n", encoding="utf-8")
    text = judge.passage(tmp_path, {"path": "t.md", "line": 3})
    assert "row 18 -- h1: value1;" in text and "h11: value11" in text
    long = "x " * 400 + "the value 42 W"
    (tmp_path / "p.md").write_text(f"# P\n\n{long}\n", encoding="utf-8")
    assert "42 W" in judge.passage(tmp_path, {"path": "p.md", "line": 3})


def test_value_number_reads_numbers_not_names_with_digits():
    import truth  # noqa: PLC0415
    assert truth.value_number("5556.5 [kg]") == 5556.5
    assert truth.value_number("37.0 * WH") == 37.0
    assert truth.value_number(" 3") == 3.0
    # an enum or a name that holds digits is text: `stm32` is not the number 32
    for text in ("ProcessorKind::stm32", "Kind::v2", "\"mk2 radio\"", "B"):
        assert truth.value_number(text) is None, text


def test_a_tbd_decision_may_name_a_whole_element():
    import gap_report as gr  # noqa: PLC0415
    import harvest  # noqa: PLC0415
    m = gr.parse_model("""package P {
    abstract part def Deployer {
        doc /* The deployer. */
        @TbdMetadata::TBD {
            category = "element";
            reason = "not described";
        }
    }
    part def Radio {
        doc /* A radio. */
    }
}
""")
    assert harvest.check("tbd", "the deployer", m, None, element="Deployer") == ""
    assert "no #[sysml::tbd]" in harvest.check("tbd", "a radio", m, None, element="Radio")
    assert "neither" in harvest.check("tbd", "x", m, None, element="Nothing")


def test_a_value_with_a_custom_unit_marker_is_not_an_open_tbd(tmp_path):
    import gap_report as gr  # noqa: PLC0415
    wiki = tmp_path / "wiki"
    wiki.mkdir()
    (wiki / "Spec.md").write_text("# Spec\n\nThe pack holds 2.6 Ah.\n\nThe card mass is 40 g.\n")
    model = tmp_path / "m.sysml"
    model.write_text("""package P {
    part def Pack {
        doc /* The pack. */
        attribute capacity : Real default 2.6 [CustomUnitMetadata::Ah] {
            doc /* Source: Spec.md (line 3): "2.6 Ah" */
            @TbdMetadata::TBD {
                category = "custom_unit";
                reason = "ampere hour, not an SI base unit";
            }
        }
        attribute mass : Real {
            @TbdMetadata::TBD {
                reason = "not stated";
            }
        }
    }
}
""")
    c = gr.Corpus(gr.wiki_kb.Wiki(wiki), gr.parse_model(model.read_text()), set())
    whats = [g["what"] for g in gr.open_tbds(c)]
    assert not any("capacity" in w for w in whats), whats
    assert any("Pack.mass" in w for w in whats), whats


def test_truth_reads_an_enum_value_named_by_a_quoted_label(tmp_path):
    t = _truth()
    (tmp_path / "Radio.md").write_text("# Radio\n\nan 802.11b-from-space system\n")
    src = {"path": "Radio.md", "line": 3, "quote": "an 802.11b-from-space system"}
    assert t.check_fact({"value": "WifiStandard::'802.11b'", "sources": [src]}, tmp_path)["status"] == "verified_text"
    assert t.check_fact({"value": "WifiStandard::'802.11n'", "sources": [src]}, tmp_path)["status"] == \
        "value_not_in_quote"


def test_truth_reads_a_sign_before_an_axis_as_plus_or_minus(tmp_path):
    t = _truth()
    (tmp_path / "Bus.md").write_text("# Bus\n\nlocated on the inner wall of the -X side, a non-mission card\n"
                                    "\nthe antenna on the +Z face\n")
    wall = {"path": "Bus.md", "line": 3, "quote": "located on the inner wall of the -X side"}
    face = {"path": "Bus.md", "line": 5, "quote": "the antenna on the +Z face"}
    assert t.check_fact({"value": "BackplaneLocation::InnerWallMinusX", "sources": [wall]}, tmp_path)["status"] == \
        "verified_text"
    assert t.check_fact({"value": "MountingFace::PlusZ", "sources": [face]}, tmp_path)["status"] == "verified_text"
    assert t.check_fact({"value": "MountingFace::MinusZ", "sources": [face]}, tmp_path)["status"] == \
        "value_not_in_quote"
    card = {"path": "Bus.md", "line": 3, "quote": "a non-mission card"}
    assert t.check_fact({"value": "CardRole::NonMinusMission", "sources": [card]}, tmp_path)["status"] == \
        "value_not_in_quote"


def test_a_decision_may_name_a_state_of_a_state_machine():
    import gap_report as gr  # noqa: PLC0415
    import harvest  # noqa: PLC0415
    m = gr.parse_model("""package P {
    part def Sat {
        doc /* A satellite. */
    }
    state def CommsMode {
        doc /* Its beacon. */
        ref part target : Sat;
        entry;
        then beaconing;
        state beaconing;
        state quiet {
            doc /* It goes quiet. No exit: the wiki does not say what ends it (TBD). */
        }
        transition first beaconing accept RadioSilence then quiet;
    }
}
""")
    assert harvest.check("duplicate", "beaconing", m, None, element="CommsMode.beaconing") == ""
    assert harvest.check("tbd", "what ends quiet", m, None, element="CommsMode.quiet") == ""
    assert "nothing open" in harvest.check("tbd", "x", m, None, element="CommsMode.beaconing")
    assert "StateMachine.state" in harvest.check("duplicate", "x", m, None, element="CommsMode.sleeping")


DECIDED_MODEL = """package P {
    part def Board {
        doc /* The wheel board. */
        perform action control : ControlMotor;
    }
    part def Kit {
        doc /* The kit. */
    }
    action def ControlMotor {
        doc /* The board controls its motor. */
    }
    action def ReceiveWifi {
        doc /* WiFi from space. */
    }
}
"""


def test_coverage_does_not_list_a_question_already_decided_tbd(tmp_path):
    import coverage as cv
    import model_index as mi
    decisions = [
        {"id": "a", "decision": "tbd", "element": "Board", "item": "inputs and outputs of ControlMotor"},
        {"id": "b", "decision": "tbd", "element": "Kit", "item": "which part receives WiFi (ReceiveWifi)"},
        {"id": "c", "decision": "tbd", "element": "Kit", "item": "what it is connected to"},
        {"id": "c", "decision": "reopened", "item": "what it is connected to"},
        # neither decides anything about Kit: "stated" is not "states", and a note is commentary
        {"id": "d", "decision": "tbd", "element": "Antenna", "item": "only one page places it; Kit is not stated"},
        {"id": "e", "decision": "tbd", "element": "Kit", "item": "its mass", "note": "r18 retracted the link"},
    ]
    ix = mi.index(DECIDED_MODEL)
    before, after = cv.coverage(ix), cv.coverage(ix, decisions=decisions)
    assert after["score"] == before["score"]  # the score is the model's: a decision only stops the listing
    decided = {(r["element"], r["question"]) for r in after["rows"] if r.get("decided")}
    assert decided == {("ControlMotor", "action_io"), ("ReceiveWifi", "performer")}
    md = cv.markdown(after, 50)
    assert "ControlMotor (action): What are its inputs" not in md
    assert "ReceiveWifi (action): Who performs it?" not in md
    assert "ReceiveWifi (action): What are its inputs" in md   # decided about its performer only
    assert "Kit (part): What is it connected to?" in md        # reopened
    assert "2 open questions already decided TBD" in md


# --- the Anthropic loop against a stand-in server ---

THINK = {"type": "thinking", "thinking": "", "signature": "sig"}


def _use(i, name="run_docmem", **args):
    return {"type": "tool_use", "id": i, "name": name, "input": args}


@pytest.fixture
def api(monkeypatch):
    """Plays back (content, stop_reason[, usage]) or (http status, message); keeps the request bodies."""
    import threading
    from http.server import BaseHTTPRequestHandler, HTTPServer

    state = {"bodies": [], "replies": []}

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            state["bodies"].append(json.loads(self.rfile.read(int(self.headers["content-length"]))))
            reply = state["replies"].pop(0)
            if isinstance(reply[0], int):
                code, out = reply[0], {"error": {"message": reply[1]}}
            elif self.path.endswith("/chat/completions"):
                out = {"choices": [{"message": reply[0], "finish_reason": reply[1]}], "usage": reply[2] if len(reply) > 2 else {}}
                code = 200
            else:
                usage = reply[2] if len(reply) > 2 else {"input_tokens": 10, "output_tokens": 5}
                code, out = 200, {"content": reply[0], "stop_reason": reply[1], "usage": usage}
            raw = json.dumps(out).encode()
            self.send_response(code)
            self.send_header("content-length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def log_message(self, *a):
            pass

    server = HTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    monkeypatch.setattr(loop.time, "sleep", lambda s: None)
    state["base"] = f"http://127.0.0.1:{server.server_port}"
    yield state
    server.shutdown()


def _run_api(api, replies, result="ok", **kw):
    api["replies"] = list(replies)
    args = argparse.Namespace(**{"api_key": "k", "api_base": api["base"], "model": "claude-haiku-5-5", "provider": "anthropic",
                                 "max_tokens": 1000, "max_steps": 20, "review_model": None, "effort": None, **kw})
    events, calls = [], []

    def tool(name, a):
        calls.append(name)
        return name == "finish", result

    loop._run_anthropic_loop(args, "system", "task", tool, events.append)
    return args, events, calls


def test_the_conversation_only_grows_and_new_models_get_no_temperature(api):
    _run_api(api, [([THINK, _use("a")], "tool_use"), ([THINK, _use("b")], "tool_use"), ([_use("c", "finish")], "tool_use")],
             effort="high")
    first, second, third = api["bodies"]
    assert "temperature" not in first and first["output_config"] == {"effort": "high"}
    assert third["messages"][:3] == second["messages"] and third["messages"][1]["content"][0] == THINK
    _run_api(api, [([_use("c", "finish")], "tool_use")], model="claude-haiku-4-5")
    assert api["bodies"][-1]["temperature"] == 0 and "output_config" not in api["bodies"][-1]


def test_compaction_drops_all_thinking_and_then_waits(api):
    """Thinking is valid only while everything before it is unchanged, so an edited history goes without it."""
    turns = [([THINK, _use(str(i))], "tool_use", {"input_tokens": 9000, "output_tokens": 5}) for i in range(14)]
    _, events, _ = _run_api(api, [*turns, ([_use("z", "finish")], "tool_use")], result="x" * 3000, context_budget=5000)
    at = [e["step"] for e in events if e.get("event") == "compacted"]
    assert len(at) >= 2 and all(b - a >= loop.COMPACT_EVERY for a, b in zip(at, at[1:]))
    after = api["bodies"][at[0]]["messages"]  # the request after the compaction
    assert "thinking" not in json.dumps(after) and loop._STUB in json.dumps(after)
    assert all(m["content"] for m in after)
    assert "thinking" in json.dumps(api["bodies"][at[0] + 1]["messages"])  # reasoning from then on is kept


def test_a_turn_of_only_thinking_is_not_left_empty():
    msgs = [{"role": "user", "content": "t"}, {"role": "assistant", "content": [dict(THINK)]}]
    loop._drop_thinking(msgs)
    assert [b["type"] for b in msgs[1]["content"]] == ["text"]


def test_the_cost_cap_uses_the_models_own_prices(api):
    use = {"input_tokens": 50_000, "output_tokens": 10_000}
    args, _, _ = _run_api(api, [([_use("a")], "tool_use", use), ([_use("b", "finish")], "tool_use", use)], max_usd=0.05)
    assert args._usd == pytest.approx(0.02)  # 2 x (0.005 + 0.005); at the prices of the model before, the cap cut it after one step
    assert loop._prices("claude-haiku-5-5", None, 150_000)[0] == 0.5  # long prompts cost more
    assert loop._prices("claude-haiku-5-5", "3,15,3.75,0.3", 150_000) == (3, 15, 3.75, 0.3)
    assert loop._prices("some-model", None, 1) is None
    with pytest.raises(SystemExit, match="--prices"):
        _run_api(api, [], model="some-model", max_usd=1)


def test_a_refusal_ends_the_run_and_runs_nothing(api):
    _, events, calls = _run_api(api, [([_use("a")], "refusal")])
    assert calls == [] and events[-1]["event"] == "refusal"


def test_the_model_is_told_before_its_steps_run_out(api):
    _, events, _ = _run_api(api, [([_use(str(i))], "tool_use") for i in range(5)], max_steps=5)
    told = [i for i, b in enumerate(api["bodies"]) if "steps left" in json.dumps(b["messages"][-1])]
    assert told == [2] and events[-1]["event"] == "max_steps"


def test_server_errors_are_retried_and_bad_requests_are_not(api):
    _, _, calls = _run_api(api, [(500, "oops"), (529, "overloaded"), ([_use("a", "finish")], "tool_use")])
    assert calls == ["finish"]
    with pytest.raises(Exception, match="400"):
        _run_api(api, [(400, "credit balance is too low")])


def test_the_review_call_leaves_room_for_thinking(api):
    api["replies"] = [([THINK, {"type": "text", "text": "fine"}], "end_turn")]
    args = argparse.Namespace(api_key="k", api_base=api["base"], model="claude-haiku-5-5", provider="anthropic", review_model=None)
    assert loop._one_shot(args, "s", "u")[0] == "fine" and api["bodies"][-1]["max_tokens"] == 64000
    args.provider = "openai"
    assert loop._max_tokens(args) == 32768


def test_claude_over_the_openai_route_is_warned_about():
    assert "--provider anthropic" in loop._route_warning("openai", "claude-haiku-5-5")
    assert loop._route_warning("anthropic", "claude-haiku-5-5") is None and loop._route_warning("openai", "gemma4:e2b") is None


# --- the OpenAI loop against the same stand-in server ---

def _call(name="run_docmem", arguments='{"args": ["find", "x"]}', i="c1"):
    return {"role": "assistant", "content": None, "tool_calls": [
        {"id": i, "type": "function", "function": {"name": name, "arguments": arguments}}]}


OA_FINISH = (_call("finish", '{"summary": "ok"}'), "tool_calls")


def _run_openai(api, replies, result="ok", **kw):
    api["replies"] = list(replies)
    args = argparse.Namespace(**{"api_key": "k", "api_base": api["base"], "model": "local", "provider": "openai", "max_tokens": 1000,
                                 "max_steps": 20, "review_model": None, "reasoning_effort": None, **kw})
    events, calls = [], []

    def tool(name, a):
        calls.append((name, a))
        return name == "finish", result

    loop._run_openai_loop(args, "system", "task", tool, events.append)
    return args, events, calls


def test_openai_text_without_a_call_is_reminded_twice(api):
    text = ({"role": "assistant", "content": "I am done.", "tool_calls": []}, "stop")
    _, _, calls = _run_openai(api, [text, text, OA_FINISH])
    assert [c[0] for c in calls] == ["finish"]
    sent = api["bodies"][-1]["messages"]
    assert sent[-1] == {"role": "user", "content": loop._NUDGE} and "tool_calls" not in sent[2]
    _, events, calls = _run_openai(api, [text, text, text])
    assert calls == [] and events[-1]["event"] == "no_tool_call"


def test_openai_bad_arguments_are_explained_and_never_sent_back(api):
    """A server that parses the arguments of earlier calls would refuse every later request."""
    _, events, calls = _run_openai(api, [
        (_call(arguments='{"args": ["find"'), "tool_calls"), (_call(arguments="[1]"), "tool_calls"),
        (_call("no_such_tool", "{}"), "tool_calls"), (_call("write_files", '{"files": "x"}'), "tool_calls"), OA_FINISH])
    assert [c[0] for c in calls] == ["finish"] and sum(e.get("event") == "bad_tool_call" for e in events) == 4
    sent = api["bodies"][-1]["messages"]
    told = [m["content"] for m in sent if m["role"] == "tool"]
    for text, want in zip(told, ("not valid JSON", "must be a JSON object", "there is no tool", "`files` of `write_files`"), strict=True):
        assert want in text
    for m in sent:
        for tc in m.get("tool_calls") or []:
            json.loads(tc["function"]["arguments"])


def test_openai_arguments_sent_as_text_or_object_are_repaired(api):
    _, _, calls = _run_openai(api, [
        (_call("write_files", json.dumps({"files": json.dumps({"core.rs": "code"})})), "tool_calls"),
        (_call(arguments='{"args": "find battery"}'), "tool_calls"), (_call(arguments={"args": ["find"]}), "tool_calls"), OA_FINISH])
    assert [a for _, a in calls[:3]] == [{"files": {"core.rs": "code"}}, {"args": ["find battery"]}, {"args": ["find"]}]
    assert all(isinstance(tc["function"]["arguments"], str) for m in api["bodies"][-1]["messages"] for tc in m.get("tool_calls") or [])


def test_openai_a_cut_reply_runs_nothing(api):
    _, _, calls = _run_openai(api, [(_call("write_files", '{"files": {"core.rs": "half'), "length"), (_call(), "length"),
                                    ({"role": "assistant", "content": "thinking..."}, "length"), OA_FINISH])
    assert [c[0] for c in calls] == ["finish"]
    sent = api["bodies"][-1]["messages"]
    assert "cut off" in sent[3]["content"] and "cut off" in sent[5]["content"] and "before any tool call" in sent[-1]["content"]


def test_openai_a_full_window_is_compacted_and_the_files_sent_again(api):
    big = json.dumps({"files": {"core.rs": "y" * 5000}})
    turns = [(_call("write_files", big, f"c{i}"), "tool_calls") for i in range(6)]
    for refusal in ("This model's maximum context length is 8192 tokens. However, you requested 9000 tokens",
                    "the request exceeds the available context size, try increasing it"):
        _, events, _ = _run_openai(api, [*turns, (400, refusal), OA_FINISH], result="x" * 3000, _current_files=lambda: "FILES NOW")
        sent = api["bodies"][-1]["messages"]
        assert [e["reason"] for e in events if e.get("event") == "compacted"] == ["context_window"]
        assert loop._STUB in sent[3]["content"] and sent[-1]["content"].endswith("FILES NOW")
        assert [m["content"] for m in sent[:2]] == ["system", "task"]
        assert json.loads(sent[2]["tool_calls"][0]["function"]["arguments"])["files"] == {"core.rs": "[file content elided]"}
    _run_openai(api, [(_call(), "tool_calls"), (400, "maximum context length"), OA_FINISH], result="x" * 9000)
    assert len(api["bodies"][-1]["messages"][-1]["content"]) < 400  # the newest result was the one too many
    with pytest.raises(loop._ApiError):  # nothing to shorten: say so, do not try for ever
        _run_openai(api, [(400, "maximum context length is 10 tokens")])


def test_openai_a_reply_cut_by_the_window_makes_room(api):
    """Seen with llama.cpp: a full window ends the reply with "length", long before max_tokens."""
    for written, room in ((40, True), (1000, False)):
        _, events, _ = _run_openai(api, [*[(_call(i=f"c{i}"), "tool_calls") for i in range(3)], (
            {"role": "assistant", "content": "I wi"}, "length", {"prompt_tokens": 7000, "completion_tokens": written}), OA_FINISH], result="x" * 3000)
        assert any(e.get("reason") == "reply_cut" for e in events) is room
        assert (loop._STUB in json.dumps(api["bodies"][-1])) is room


def test_openai_budget_steps_and_cost(api):
    use = {"prompt_tokens": 9000, "completion_tokens": 1000, "prompt_tokens_details": {"cached_tokens": 8000}}
    _, events, _ = _run_openai(api, [(_call(), "tool_calls", use)] * 14 + [OA_FINISH], result="x" * 3000, context_budget=5000)
    at = [e["step"] for e in events if e.get("event") == "compacted"]
    assert len(at) >= 2 and all(b - a >= loop.COMPACT_EVERY for a, b in zip(at, at[1:]))
    api["bodies"].clear()
    args, events, _ = _run_openai(api, [(_call(), "tool_calls")] * 5, max_steps=5)
    assert [i for i, b in enumerate(api["bodies"]) if "steps left" in b["messages"][-1]["content"]] == [2]
    assert events[-1]["event"] == "max_steps" and args._step == 5
    args, events, _ = _run_openai(api, [(_call(), "tool_calls", use)] * 2, max_usd=0.008, prices="1,5,0,0.1")
    assert args._usd == pytest.approx(2 * 0.0068) and events[-1]["event"] == "max_usd"
    with pytest.raises(SystemExit, match="--prices"):
        _run_openai(api, [], max_usd=1)


def test_openai_ids_are_filled_in_filters_stop_and_errors_are_retried(api):
    two = _call(i="")
    two["tool_calls"].append({"function": {"name": "run_docmem", "arguments": ""}})
    _, _, calls = _run_openai(api, [(500, "oops"), (two, "tool_calls"), OA_FINISH])
    sent = api["bodies"][-1]["messages"]
    ids = [tc["id"] for tc in sent[2]["tool_calls"]]
    assert len(set(ids)) == 2 and all(ids) and [m["tool_call_id"] for m in sent[3:]] == ids and len(calls) == 3
    _, events, calls = _run_openai(api, [(_call(), "content_filter")])
    assert calls == [] and events[-1]["event"] == "refusal"
