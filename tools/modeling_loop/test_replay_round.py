"""The lifecycle end to end with the real tools: next.py, ratchet.py (cargo test, emit, rsysdsl lint, truth,
coverage, ledger), judge.py and review.py, over a small fixture wiki and crate. Only the agent is replayed
(fixtures/replay/agent.py): four recorded rounds that take every path a round can take.

    r00  ratchet init: the first model, 2 true values
    r01  2 more true values and a part: accepted; the judge disputes the battery voltage
    r02  a value its cited line does not state: rejected, the crate restored to r01
    r03  a true value; the dispute is still open after two rounds: the reviewer upholds it
    r04  the disputed fact restated: accepted as `1 disputes resolved`

It needs cargo and an rsysdsl binary ($RSYSDSL_BIN, else target/release or target/debug). Without them it skips,
unless $RSYSDSL_REPLAY_REQUIRED is set (CI sets it), where a missing tool is a failure.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lifecycle_run as lr  # noqa: E402

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
FIX = HERE / "fixtures" / "replay"


def rsysdsl_bin() -> Path | None:
    for p in (os.environ.get("RSYSDSL_BIN"), ROOT / "target/release/rsysdsl", ROOT / "target/debug/rsysdsl"):
        if p and Path(p).is_file():
            return Path(p)
    return None


def need_tools() -> Path:
    rs = rsysdsl_bin()
    missing = [n for n, ok in (("cargo", shutil.which("cargo")), ("an rsysdsl binary", rs)) if not ok]
    if missing:
        why = f"the replay test needs {' and '.join(missing)}"
        if os.environ.get("RSYSDSL_REPLAY_REQUIRED"):
            pytest.fail(why)
        pytest.skip(why)
    return rs


class Recorded(lr.Run):
    """The real driver; it also keeps the crate as each ratchet step left it, to check the restore."""

    after_ratchet: dict[int, str]

    def tool(self, step, rnd, argv):
        rc = super().tool(step, rnd, argv)
        if step == "ratchet":
            self.after_ratchet[rnd] = (self.proj / "crate/src/lib.rs").read_text()
        return rc


def fixture_crate(proj: Path, lib: Path | None = None) -> Path:
    """The fixture crate in PROJ/crate (copied with its files' times), its src/lib.rs from `lib` if given."""
    shutil.copytree(FIX / "crate", proj / "crate", ignore=shutil.ignore_patterns("Cargo.toml.in"))
    (proj / "crate/Cargo.toml").write_text((FIX / "crate/Cargo.toml.in").read_text().replace("@RSYSDSL@", str(ROOT)))
    if lib is not None:
        shutil.copy2(lib, proj / "crate/src/lib.rs")
    return proj / "crate"


@pytest.fixture(scope="module")
def tools_env():
    """cargo and rsysdsl as the tools find them; the workspace's own build folder, where the fixture's
    dependencies (the workspace crates) are already built."""
    rs = need_tools()
    old = dict(os.environ)
    os.environ.update(RSYSDSL_BIN=str(rs), CARGO_TARGET_DIR=os.environ.get("CARGO_TARGET_DIR", str(ROOT / "target")))
    yield
    os.environ.clear()
    os.environ.update(old)


def ratchet_init(proj: Path) -> subprocess.CompletedProcess:
    return subprocess.run([sys.executable, str(HERE / "ratchet.py"), "init", str(proj), "--bin", "emit-kestrel-buoy",
                           "--wiki", str(FIX / "wiki")], text=True, capture_output=True)


@pytest.fixture(scope="module")
def replayed(tools_env, tmp_path_factory):
    proj = tmp_path_factory.mktemp("replay") / "proj"
    fixture_crate(proj)
    init = ratchet_init(proj)
    assert init.returncode == 0, init.stdout + init.stderr
    run = Recorded(proj, None, f"{sys.executable} {FIX / 'agent.py'}", max_rounds=4, timeout=600)
    run.after_ratchet = {}
    return proj, run, run.go()


def test_two_projects_with_one_crate_name_in_one_build_folder_each_measure_their_own(tools_env, tmp_path):
    """Cargo gives both crates one build identity; the second one's files are older than the first one's build.
    The ratchet must still build and measure the second crate, not reuse the first one's binary."""
    newer, older = tmp_path / "newer", tmp_path / "older"
    fixture_crate(newer, FIX / "rounds/r02.rs")  # the anemometer at 20 s: a false value, its own model
    crate = fixture_crate(older)                 # round 0: no anemometer
    for f in crate.rglob("*"):
        os.utime(f, (1_000_000_000, 1_000_000_000))  # 2001: older than any build
    assert "not a first model yet" in ratchet_init(newer).stderr  # built and measured r02's crate
    init = ratchet_init(older)
    assert init.returncode == 0, init.stdout + init.stderr
    assert "Anemometer" not in (older / "rounds/r00/model.sysml").read_text()


def decision(proj: Path, n: int) -> dict:
    return json.loads((proj / "rounds" / f"r{n:02d}" / "decision.json").read_text())


def test_the_run_takes_every_step_in_order_and_stops_at_max_rounds(replayed):
    proj, run, rc = replayed
    assert rc == 0
    judged = ["judge_prepare", "judge", "judge_apply"]
    assert [(r["step"], r["round"]) for r in run.log()] == (
        [(s, 0) for s in judged]
        + [(s, 1) for s in ["modeler", "ratchet", *judged]]
        + [("modeler", 2), ("ratchet", 2)]
        + [(s, 3) for s in ["modeler", "ratchet", *judged, "reviewer"]]
        + [(s, 4) for s in ["modeler", "ratchet", *judged]])
    assert all(r["rc"] == 0 for r in run.log()), [r for r in run.log() if r["rc"]]


def test_the_ratchet_keeps_true_growth_and_rejects_a_false_value(replayed):
    proj, run, _ = replayed
    assert [decision(proj, n)["decision"] for n in range(5)] == ["baseline", "accepted", "rejected", "accepted",
                                                                  "accepted"]
    assert decision(proj, 0)["metrics"]["verified"] == 2
    assert decision(proj, 1)["metrics"]["verified"] == 4
    assert any("Anemometer.samplePeriod" in r for r in decision(proj, 2)["reasons"])
    # the rejected round's work is kept aside and the crate is back to the last accepted round
    assert (proj / "rounds/r02/rejected_src.tar").exists()
    assert run.after_ratchet[2] == (FIX / "rounds/r01.rs").read_text()
    assert decision(proj, 3)["against"] == "r01" and decision(proj, 3)["metrics"]["verified"] == 5


def test_a_disputed_fact_goes_to_the_reviewer_and_its_fix_resolves_it(replayed):
    proj, _, _ = replayed
    j1 = json.loads((proj / "rounds/r01/judge.json").read_text())
    assert j1["counts"]["not_stated"] == 1 and j1["disputes"] == 1
    (d,) = [json.loads(x) for x in (proj / "disputes.jsonl").read_text().splitlines()]
    assert d["key"] == "has_value|BatteryBank.voltage|" and d["round"] == 1
    assert (d["review"], d["reviewed_round"]) == ("uphold", 3)  # stale after two rounds: the reviewer ruled
    assert (d["status"], d["fixed_round"]) == ("fixed", 4)
    assert decision(proj, 4)["progress"] == ["1 disputes resolved"]


def test_the_ledger_holds_the_accepted_facts_and_not_the_rejected_value(replayed):
    proj, _, _ = replayed
    rows = [json.loads(x) for x in (proj / "ledger.jsonl").read_text().splitlines()]
    latest = {r["key"]: r for r in rows}
    values = {k.split("|")[1]: r for k, r in latest.items() if r["relation"] == "has_value"}
    assert set(values) == {"Hull.mass", "Hull.diameter", "BatteryBank.voltage", "SolarPanel.fullSunPower",
                           "Anemometer.samplePeriod"}
    assert {r["status"] for r in latest.values()} == {"active"}
    assert not [r for r in rows if r.get("round") == 2]  # nothing from the rejected round
