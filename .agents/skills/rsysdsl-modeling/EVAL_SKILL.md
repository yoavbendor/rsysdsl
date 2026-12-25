# `rsysdsl` Compact Model Evaluation Guide (Small-Model Fast Path)

Use this guide when asked to **review or evaluate** a SysML v2 (`.sysml`) or `rsysdsl` model. Always run the deterministic CLI first—never guess errors or invent element names.

## 2-Step Evaluation Protocol

### Step 1: Run `rsysdsl review` (Single-Command Dossier)
```bash
rsysdsl review --files <model.sysml> --stdlib --format markdown
# Or for one of the examples:
rsysdsl-examples review --model <name> --stdlib --format markdown
# JSON output (machine-readable):
rsysdsl review --files <model.sysml> --stdlib --format json
```
Flags:
- `--strict`: exit 1 on any warning (not just errors).
- `--maturity concept|preliminary|detailed|release`: flag overdue TBDs.
- `--ignore code1,code2`: suppress specific info/warning codes (e.g. `missing_doc`).

### Step 2: Interpret & Synthesize (No Hallucinations)
Read the `rsysdsl review` output:
1. **Verdict:** Copy the exact verdict word (`PASS`, `NEEDS_FIXES`, or `FAIL`) from the dossier header — never override `PASS` or `FAIL` with `NEEDS_FIXES`.
2. **Model Atlas:** Check structural balance (parts vs. abstract bases, connections > 0 when ports exist, requirements satisfied & verified, doc coverage, open TBDs).
3. **Findings (`F1`, `F2`, ...):**
   - Prioritize all `ERROR` findings first, then `WARNING`, then high-impact `INFO` (`unconnected_port`, `orphan_part_def`, `unperformed_action`, `unverified_requirement`).
   - Cite exact finding IDs (`F1`), rule codes (`orphan-requirement`), and element names exactly as printed.
   - Carry forward each finding's concrete `fix:` hint (do not invent new syntax or non-SI units).
4. **Domain Review (only after reading the model text):** Check whether stated requirements have real quantitative constraints (not empty shells), whether shared components sit on abstract bases rather than being copied across variants, and whether key flows are wired.

## Output Format (when asked for structured JSON)
```json
{
  "verdict": "PASS | NEEDS_FIXES | FAIL",
  "summary": "1-2 sentence overall assessment grounded in the Model Atlas and findings.",
  "findings": [
    {
      "id": "F1",
      "severity": "error | warning | info",
      "code": "rule_code",
      "element": "Package::Element",
      "issue": "Concise factual issue.",
      "fix": "Concrete 1-line fix."
    }
  ],
  "top_3_priorities": ["Most important fix first", "Second", "Third"]
}
```
