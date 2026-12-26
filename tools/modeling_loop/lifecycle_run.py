"""Run the modeling lifecycle unattended: next.py says what is next, this does it, until the stop rule holds.

    lifecycle_run.py PROJ --wiki WIKI [--agent-cmd CMD] [--judge-cmd CMD] [--review agent|human]
                     [--max-rounds N] [--max-first-attempts N] [--timeout S]

The deterministic steps (ratchet init and round, judge prepare and apply) run here. Each agent step is one call of
an agent command (`--agent-cmd`, else $AGENT_CMD), the prompt on stdin, in PROJ; for example
`AGENT_CMD="claude -p --model haiku --dangerously-skip-permissions"`. The judge gets `--judge-cmd` ($JUDGE_CMD,
else the agent command): a fresh call that sees only the batch.

    step          who        prompt
    start, first  agent      lifecycle/BRIEF_FIRST.md; on later attempts also what still blocks round 0
    first_ready   here       the `ratchet.py init` command next.py prints
    modeler       agent      lifecycle/BRIEF_ROUND.md for the round
    ratchet       here       ratchet.py round PROJ N
    judge_prepare here       judge.py prepare PROJ N
    judge         judge      lifecycle/BRIEF_JUDGE.md for the batch
    judge_apply   here       judge.py apply PROJ N
    reviewer      agent      the disputes to rule on (`--review human`: stop, a person rules, run again)
    done          -          the stop rule holds

The driver keeps no state: every loop asks next.py, so a stopped run resumes where the project is. A record of
each step (prompt, output, exit code, seconds) goes to PROJ/run/. A step that comes back again and again without
the project moving stops the run (exit 3) rather than spending calls; running the command again gives it new
tries (fix what stopped it first: the record says what the agent answered).

Exit: 0 done (or --max-rounds reached), 2 the first model never passed its gates, 3 a step repeats without
progress, 4 waiting for a human reviewer, 5 no agent command.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import shlex
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import next as nx  # noqa: E402
import ratchet as rt  # noqa: E402

T = nx.T
BRIEFS = nx.SKILL / "lifecycle"
TOOL_STEPS = ("first_ready", "ratchet", "judge_prepare", "judge_apply")
AGENT_STEPS = ("start", "first", "modeler", "judge", "reviewer")
RETRIES = {"modeler": 2, "judge": 2, "reviewer": 2, "ratchet": 1, "judge_prepare": 1, "judge_apply": 1,
           "first_ready": 2}


LIMIT = re.compile(r"hit your (?:[\w-]+ )?limit")
RESET = re.compile(r"resets (\d{1,2})(?::(\d\d))?\s*([ap]m)\s*\(UTC\)", re.I)


def limit_wait(out: str, now: dt.datetime) -> int | None:
    """Seconds to wait when the agent stopped on its usage limit ("You've hit your 5-hour limit · resets 2:50pm
    (UTC)"): to the reset and two minutes more, or 15 minutes when no time is given. None: not a usage limit."""
    if not LIMIT.search(out):
        return None
    m = RESET.search(out)
    if not m:
        return 15 * 60
    hour = int(m[1]) % 12 + (12 if m[3].lower() == "pm" else 0)
    reset = now.replace(hour=hour, minute=int(m[2] or 0), second=0, microsecond=0)
    if reset <= now:
        reset += dt.timedelta(days=1)
    return int((reset - now).total_seconds()) + 120


class Run:
    """One driver over one project. `where`, `call_agent` and `run_tool` are replaceable (the tests do)."""

    def __init__(self, proj: Path, wiki: str | None, agent_cmd: str, judge_cmd: str = "", review: str = "agent",
                 max_rounds: int = 20, max_first_attempts: int = 4, timeout: int = 3600, build: bool = True,
                 brief: str = "BRIEF_ROUND.md", no_stop: bool = False, simulate: bool = False):
        self.proj, self.wiki, self.review = proj, wiki, review
        self.agent_cmd, self.judge_cmd = agent_cmd, judge_cmd or agent_cmd
        self.max_rounds, self.max_first, self.timeout, self.build = max_rounds, max_first_attempts, timeout, build
        self.dir = proj / "run"
        self.simulate = simulate  # given to `ratchet.py init`, which records it in config.json
        self.brief = brief  # the round brief: BRIEF_ROUND.md (finder-led) or BRIEF_VIBE.md (model-led)
        self.where = lambda: nx.where(self.proj, self.wiki, self.build, no_stop=no_stop)
        self.start = len(self.log())  # the limits count this run's calls: rerunning gives a step new tries
        self.sleep, self.now = time.sleep, lambda: dt.datetime.now(dt.timezone.utc)

    # -- the record ------------------------------------------------------------------------------------------------
    def log(self) -> list[dict]:
        p = self.dir / "log.jsonl"
        return [json.loads(x) for x in p.read_text().splitlines() if x.strip()] if p.exists() else []

    def record(self, step: str, rnd: int | None, rc: int, secs: float, prompt: str = "", out: str = "",
               cmd: str = "") -> None:
        self.dir.mkdir(parents=True, exist_ok=True)
        seq = len(self.log()) + 1
        stem = f"{seq:03d}-{step}" + (f"-r{rnd:02d}" if rnd is not None else "")
        if prompt:
            (self.dir / f"{stem}.prompt.md").write_text(prompt)
        (self.dir / f"{stem}.out.txt").write_text(out)
        row = {"seq": seq, "step": step, "round": rnd, "rc": rc, "seconds": round(secs, 1), "cmd": cmd,
               "at": time.strftime("%Y-%m-%dT%H:%M:%S")}
        with (self.dir / "log.jsonl").open("a") as f:
            f.write(json.dumps(row) + "\n")

    def tries(self, step: str, rnd: int | None) -> int:
        """Calls of this step for this round since the project last moved (another step ran in between)."""
        n = 0
        for row in reversed(self.log()[self.start:]):
            if row["step"] != step or row["round"] != rnd:
                break
            n += 1
        return n

    def first_tries(self, this_run: bool = False) -> int:
        return sum(1 for r in self.log()[self.start if this_run else 0:] if r["step"] in ("start", "first"))

    # -- the work --------------------------------------------------------------------------------------------------
    def call_agent(self, cmd: str, prompt: str) -> tuple[int, str]:
        try:
            p = subprocess.run(shlex.split(cmd), input=prompt, text=True, capture_output=True, cwd=self.proj,
                               timeout=self.timeout)
            return p.returncode, p.stdout + (f"\n--- stderr ---\n{p.stderr}" if p.stderr else "")
        except subprocess.TimeoutExpired as e:
            return 124, f"timed out after {self.timeout} s\n{e.stdout or ''}"

    def run_tool(self, argv: list[str]) -> tuple[int, str]:
        p = subprocess.run(argv, text=True, capture_output=True, cwd=self.proj)
        return p.returncode, p.stdout + p.stderr

    def agent(self, step: str, rnd: int | None, prompt: str, cmd: str | None = None) -> int:
        cmd = cmd or self.agent_cmd
        t0 = time.time()
        rc, out = self.call_agent(cmd, prompt)
        for _ in range(12):  # a usage limit is not a failed try: wait for the reset (at most a few days of them)
            wait = limit_wait(out, self.now()) if rc != 0 else None
            if wait is None:
                break
            print(f"[{time.strftime('%H:%M:%S')}] {step}: usage limit, waiting {wait // 60} min", flush=True)
            self.sleep(wait)
            t0 = time.time()
            rc, out = self.call_agent(cmd, prompt)
        self.record(step, rnd, rc, time.time() - t0, prompt, out, cmd)
        return rc

    def tool(self, step: str, rnd: int | None, argv: list[str]) -> int:
        t0 = time.time()
        rc, out = self.run_tool(argv)
        self.record(step, rnd, rc, time.time() - t0, out=out, cmd=shlex.join(argv))
        return rc

    # -- prompts ---------------------------------------------------------------------------------------------------
    def fill(self, brief: str, **vals: str) -> str:
        text = (BRIEFS / brief).read_text()
        # The requirement rules are the same in every modeler brief: one file, put in where <RULES> stands.
        text = text.replace("<RULES>", (BRIEFS / "RULES.md").read_text().rstrip("\n"))
        about = nx.focus(self.proj)
        text = text.replace("<FOCUS>\n\n", about.read_text() + "\n" if about else "")
        # The binary and the build folder the tools use, so the modeler runs the same ones.
        vals = {"RSYSDSL_BIN": nx.RS, "CARGO_TARGET": rt.cargo_target(self.proj), **vals}
        if "N" in vals:  # rounds/r<N>/ is the round's folder, two digits
            text = text.replace("rounds/r<N>", f"rounds/r{int(vals['N']):02d}")
        for k, v in vals.items():
            text = text.replace(f"<{k}>", str(v))
        return text

    def wiki_of(self) -> str:
        cfg = self.proj / "config.json"
        return json.loads(cfg.read_text())["wiki"] if cfg.exists() else (self.wiki or "<WIKI>")

    def first_prompt(self, st: dict) -> str:
        text = self.fill("BRIEF_FIRST.md", PROJ=self.proj, WIKI=self.wiki_of(), RSYSDSL=nx.ROOT)
        if self.first_tries() == 0 or st["step"] == "start":
            return text
        more = "\n".join(f"- {b}" for b in st["blockers"])
        tail = f"\n\nThe last build or lint said (tail):\n\n{st['log']}\n" if st.get("log") else ""
        return (f"{text}\n\n## This is attempt {self.first_tries() + 1}\n\nThe crate in {self.proj}/crate exists. "
                f"It is not round 0 yet; next.py says it is blocked by:\n\n{more}{tail}\nFix these in the crate, "
                "keep what is right, and finish with step 5.\n")

    def round_prompt(self, n: int) -> str:
        cfg = json.loads((self.proj / "config.json").read_text())
        return self.fill(self.brief, PROJ=self.proj, N=n, WIKI=cfg["wiki"], RSYSDSL=nx.ROOT, BIN=cfg["bin"],
                         K=8)

    def review_prompt(self, n: int) -> str:
        _, listing = self.run_tool([sys.executable, str(T / "review.py"), "list", str(self.proj), "--round", str(n)])
        return (f"You are the reviewer of a modeling loop (Stage 3 of {nx.LIFECYCLE}). A judge found these model "
                f"facts not supported by their passages, and the modeler has not settled them:\n\n{listing}\n"
                f"For each dispute, read its passage(s) in the wiki {self.wiki_of()} (the page and line named under "
                "`sources`) and rule, with one sentence that quotes what decided it:\n\n"
                f"    python3 {T}/review.py rule {self.proj} --id <ID> --ruling uphold|overrule --note \"<why>\" "
                f"--round {n}\n\n`uphold` when the judge is right (the passage does not state this fact about this "
                "element; the modeler must fix or retract it), `overrule` when the passage does state it. Change "
                "nothing else. Report your rulings.\n")

    # -- one step --------------------------------------------------------------------------------------------------
    def stuck(self, st: dict) -> str:
        step, rnd = st["step"], st.get("round")
        if step in ("start", "first"):
            return f"the first model did not pass its gates in {self.max_first} attempts" \
                if self.first_tries(this_run=True) >= self.max_first else ""
        if self.tries(step, rnd) >= RETRIES.get(step, 2):
            return f"{st['title']}: tried {self.tries(step, rnd)} times and the project did not move (see {self.dir})"
        return ""

    def step(self, st: dict) -> int | None:
        """Do the step `st` names; an exit code ends the run, None goes on."""
        step, n = st["step"], st.get("round")
        if step == "done":
            return 0
        if step == "modeler" and n is not None and n > self.max_rounds:
            print(f"stopping: round {n} is past --max-rounds {self.max_rounds}")
            return 0
        if step == "reviewer" and self.review == "human":
            print(nx.render(st) + f"\n\nwaiting for a human reviewer: rule, then run {Path(sys.argv[0]).name} again")
            return 4
        why = self.stuck(st)
        if why:
            print(f"stopping: {why}")
            return 2 if step in ("start", "first") else 3
        if step in ("start", "first"):
            self.agent(step, None, self.first_prompt(st))
        elif step == "first_ready":
            self.tool(step, None, shlex.split(st["init"]) + ["--simulate"] * self.simulate)
        elif step == "modeler":
            self.agent(step, n, self.round_prompt(n))
        elif step == "ratchet":
            self.tool(step, n, [sys.executable, str(T / "ratchet.py"), "round", str(self.proj), str(n)])
        elif step == "judge_prepare":
            self.tool(step, n, [sys.executable, str(T / "judge.py"), "prepare", str(self.proj), str(n)])
        elif step == "judge":
            self.agent(step, n, self.fill("BRIEF_JUDGE.md", BATCH=st["batch"], OUT=st["out"]), self.judge_cmd)
        elif step == "judge_apply":
            self.tool(step, n, [sys.executable, str(T / "judge.py"), "apply", str(self.proj), str(n)])
        elif step == "reviewer":
            self.agent(step, n, self.review_prompt(n))
        else:
            print(f"stopping: next.py names a step this driver does not know: {step}")
            return 3
        return None

    def go(self, max_steps: int = 500) -> int:
        for _ in range(max_steps):
            st = self.where()
            print(f"[{time.strftime('%H:%M:%S')}] stage {st['stage']} -- {st['title']}", flush=True)
            rc = self.step(st)
            if rc is not None:
                if rc == 0 and st["step"] == "done":
                    print(nx.render(st))
                return rc
        print(f"stopping: {max_steps} steps")
        return 3


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("proj", type=Path)
    ap.add_argument("--wiki", help="the wiki folder (needed until round 0 records it)")
    ap.add_argument("--agent-cmd", default=os.environ.get("AGENT_CMD", ""),
                    help="the agent command, prompt on stdin, run in PROJ (default $AGENT_CMD)")
    ap.add_argument("--judge-cmd", default=os.environ.get("JUDGE_CMD", ""),
                    help="the judge's command (default $JUDGE_CMD, else the agent command)")
    ap.add_argument("--review", choices=("agent", "human"), default="agent")
    ap.add_argument("--max-rounds", type=int, default=20)
    ap.add_argument("--max-first-attempts", type=int, default=4)
    ap.add_argument("--timeout", type=int, default=3600, help="seconds per agent call")
    ap.add_argument("--brief", choices=("round", "vibe"), default="round",
                    help="the round brief: finder-led (BRIEF_ROUND.md) or model-led (BRIEF_VIBE.md)")
    ap.add_argument("--no-stop", action="store_true",
                    help="ignore the stop rule: run rounds until --max-rounds, to see where growth ends")
    ap.add_argument("--simulate", action="store_true",
                    help="the model is to be simulated: the second kept round makes it run (lifecycle/RUN.md)")
    ap.add_argument("--no-build", action="store_true", help=argparse.SUPPRESS)
    a = ap.parse_args()
    if not a.agent_cmd:
        print("no agent command: pass --agent-cmd or set AGENT_CMD (e.g. AGENT_CMD=\"claude -p --model haiku\")")
        sys.exit(5)
    a.proj.mkdir(parents=True, exist_ok=True)
    run = Run(a.proj.resolve(), str(Path(a.wiki).resolve()) if a.wiki else None, a.agent_cmd, a.judge_cmd,
              a.review, a.max_rounds, a.max_first_attempts, a.timeout, not a.no_build,
              brief="BRIEF_VIBE.md" if a.brief == "vibe" else "BRIEF_ROUND.md", no_stop=a.no_stop,
              simulate=a.simulate)
    sys.exit(run.go())


if __name__ == "__main__":
    main()
