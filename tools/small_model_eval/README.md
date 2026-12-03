# Small-Model & Local GPU Authoring Toolkit (`tools/small_model_eval`)

Zero-dependency Python (stdlib only) tooling for authoring verified, OMG-valid `rsysdsl` SysML v2 models with small or local models (e.g., Gemma 4 E2B/E4B/12B on Ollama, Haiku, Gemini Flash) and comparing them against frontier models.

Every tool emits a standard **out-of-source** Rust crate and verifies it with `rsysdsl check` (`rustc` → `emit` → strict OMG stdlib `audit` → strict `lint`).

---

## 1. Single-System 15-Template JSON Compiler (`spec_to_rsysdsl.py`)

Uses grammar-constrained JSON Schema (`format` in Ollama, `responseSchema` in Gemini) with a modular router (`select_active_schema(task)`) so small models only see the core 5 templates plus domain slices relevant to the prompt (`variations`, `state_machines`, `sw_hw`, `safety_goals`/`fmea`/`asil_decompositions`, `enums`, `actions`, `verifications`).

Pipeline stages (Stages 2, 2b, and 3 automatically roll back if `rsysdsl check` fails):
- **Stage 1:** Modular 15-template JSON spec → deterministic Rust → `rsysdsl check`
- **Stage 2:** Attribute, budget-role & hierarchy enrichment (`--no-enrich` to skip)
- **Stage 2b:** Focused `@TBD` gap extraction when the prompt mentions undecided/TBD specs (`--no-tbd` to skip)
- **Stage 3 (optional):** Free-Rust refinement (`--free-rust-goal "Add #[sysml::calc] ..."`)

### Quick Commands

```bash
# Local Ollama (CPU or GPU):
python3 tools/small_model_eval/spec_to_rsysdsl.py \
  --provider ollama --model gemma4:e2b \
  --name drone_gimbal \
  --dir ~/my_sys/drone_gimbal \
  --task "Model a drone_gimbal: GimbalController drives PitchMotor (0.3 kg) and RollMotor (0.3 kg) with TorqueCmd (N). REQ-MASS-01 (Airframe Spec §2.1): total mass <= 1.2 kg. Motor power ratings (W) and bus protocol are TBD."

# Gemini API (set GEMINI_API_KEY):
python3 tools/small_model_eval/spec_to_rsysdsl.py \
  --provider gemini --model gemini-2.5-flash \
  --name ebike_drive \
  --dir ~/my_sys/ebike_drive \
  --task "..." \
  --free-rust-goal "Add a #[sysml::calc] range_estimate_km function"
```

---

## 2. Apollo-Scale Multi-Subsystem Stitcher (`stitch_subsystems.py`)

For large multi-package systems (like `examples/apollo11_model`), decompose the mission into 2+ subsystems so each subsystem stays inside the ~250–400 token sweet spot where small models achieve Turn-1 PASS. `stitch_subsystems.py` compiles each subsystem into its own 4-layer packages and stitches them with `SharedTypes`, `MissionRequirements`, and `MissionContext`.

### Quick Commands

```bash
# Generate any subsystem that provides `task` (instead of `spec`) via Ollama/Gemini, stitch, and check:
python3 tools/small_model_eval/stitch_subsystems.py \
  --manifest mission_manifest.json \
  --provider ollama --model gemma4:e2b \
  --dir ~/my_sys/apollo_mini --check

# Deterministic stitch from pre-written or previously generated subsystem specs (no LLM call):
python3 tools/small_model_eval/stitch_subsystems.py \
  --manifest mission_manifest.json \
  --dir ~/my_sys/apollo_mini --check
```

### Example `mission_manifest.json`

```json
{
  "system_name": "apollo_mini",
  "shared_signals": [
    {"name": "StagingCmd", "unit": "dimensionless", "default_value": 1.0},
    {"name": "TelemetryLink", "unit": "Hz", "default_value": 2287.5}
  ],
  "top_requirements": [
    {
      "id": "REQ-MISSION-01",
      "name": "TotalLaunchMass",
      "source": "Apollo Mission Spec §1",
      "metric": "mass",
      "op": "<=",
      "limit_value": 3000000.0,
      "unit": "kg",
      "satisfied_by_subsystem": "saturn_v"
    }
  ],
  "subsystems": [
    {"name": "saturn_v", "task": "Model Saturn V: InstrumentUnit drives 5x F1Engine (8400 kg each, mult=5) with ThrustCmd (N)..."},
    {"name": "csm", "task": "Model CSM: ServiceModule supplies PowerBus (W) to CommandModule..."},
    {"name": "lunar_module", "task": "Model Lunar Module: AscentStage commands DescentStage (10300 kg) with DescentCmd (N)..."}
  ],
  "inter_connections": [
    {"name": "stageSeparation", "signal": "StagingCmd", "from_subsystem": "csm", "to_subsystem": "saturn_v"},
    {"name": "dockingTelemetry", "signal": "TelemetryLink", "from_subsystem": "csm", "to_subsystem": "lunar_module", "tbd_reason": "S-band modulation TBD"}
  ]
}
```

---

## 3. Direct-Rust Evaluation Harnesses & Post-Generation Analysis

- **`layered_agent.py`**: 4-stage layer-by-layer direct-Rust agent + Stage 5 `rsysdsl elevate` pass.
- **`run_eval.py`**: Single-prompt direct-Rust eval loop using `.agents/skills/rsysdsl-modeling/MINI_SKILL.md` + `rsysdsl check`.
- **Unit tests** (deterministic, no LLM required):
  ```bash
  python3 -m unittest tools/small_model_eval/test_spec_to_rsysdsl.py -v
  ```
- **Downstream `rsysdsl` reports on any generated crate:**
  ```bash
  rsysdsl check ~/my_sys/<name> --format markdown          # rustc -> emit -> audit -> lint -> FSM BFS reachability
  rsysdsl model-check --files ~/my_sys/<name>/target/<name>.sysml --pretty
  rsysdsl budget --files ~/my_sys/<name>/target/<name>.sysml --format markdown
  rsysdsl tbd --files ~/my_sys/<name>/target/<name>.sysml --format markdown
  rsysdsl safety-report --files ~/my_sys/<name>/target/<name>.sysml --format markdown
  rsysdsl view ~/my_sys/<name>/target/<name>.sysml --view interconnection -o ~/my_sys/<name>/target/<name>.html
  ```
