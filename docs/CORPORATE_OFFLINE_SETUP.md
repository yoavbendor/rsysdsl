# Corporate Host, Offline Bundling & VS Code SysML v2 Setup

This guide covers cloning `rsysdsl` onto a corporate workstation, running Cursor-CLI with a cost-aware model (Composer 2.5 / Haiku-class), and visually inspecting emitted `.sysml` files in VS Code.

---

## 1. Corporate Host Setup (crates.io Accessible — Zero Git Submodules!)

`Open-MBEE/sysmlv2-syntax`, `sysmlv2-model`, and the official OMG Standard Library (`third_party/omg/sysml.library`) are **bundled directly in `third_party/`**, so Cargo never clones any external GitHub repositories or 2.1 GB git submodules. Root `rust-toolchain.toml` is intentionally omitted so `rustup` never stalls trying to download a pinned compiler on air-gapped or fenced corporate hosts (CI pins Rust `1.97.0` directly in `.github/workflows/ci-pages.yml` for deterministic `trybuild` UI snapshot checks).

```bash
git clone https://github.com/yoavbendor/rsysdsl.git
cd rsysdsl
cargo test -p starter-model
cargo run -q -p starter-model --bin emit -- -o target/starter_model.sysml
cargo run -q -p sysml-cli -- audit --files target/starter_model.sysml --stdlib --strict --pretty
```

---

## 2. Completely Air-Gapped Host Setup (No crates.io Access)

On a machine **with** crates.io access, run the bundling script once:

```bash
./scripts/vendor-offline.sh
```

This creates `vendor/` (all crates.io crates) and `.cargo/config.toml`. Transfer the repo directory to your air-gapped host, then run completely offline (`third_party/omg/sysml.library` is auto-discovered with no environment variables required):

```bash
cargo test --offline -p starter-model
cargo run --offline -q -p starter-model --bin emit -- -o target/starter_model.sysml
cargo run --offline -q -p sysml-cli -- audit --files target/starter_model.sysml --stdlib --strict --pretty
```

---

## 2b. Verified status, toolchain and corporate proxies (checked 2026-11-29 on branch `claude/antigravity-rust-review-j6vns0`)

- **Verified offline:** `cargo vendor --locked` produces a 74 MB `vendor/` (74 crates). With only that vendored source (empty `CARGO_HOME`, `--offline`), `cargo check --workspace --all-targets` passes, `cargo test -p starter-model` passes, and `rsysdsl-examples audit --model dishwasher --stdlib --strict` runs with the bundled OMG library (0 errors / 0 warnings). Re-run `./scripts/vendor-offline.sh` after every pull that changes `Cargo.lock`.
- **Toolchain (supported range):** Rust **1.96.1 through 1.99.1**. CI runs the whole suite on 1.96.1 for every pull request and on 1.99.1 every night (`toolchain-compat` job); both were verified locally, including the bare-metal `no_std` check; 1.97.0 and 1.98.0 were verified too. Install with `rustup toolchain install 1.96.1` (or `1.99.1`) from your corporate rustup mirror. Cargo refuses older compilers with `requires rustc 1.96`; versions newer than 1.99.1 are untested. The `trybuild` compile-fail snapshots are identical on all supported versions, so no skipping is needed.
- **crates.io through a proxy:** set `HTTPS_PROXY` (and `CARGO_HTTP_CAINFO=/path/to/corporate-ca.pem` if TLS is intercepted). **Internal registry mirror** (Artifactory/Nexus): add to `.cargo/config.toml`
  ```toml
  [source.crates-io]
  replace-with = "corp-mirror"
  [source.corp-mirror]
  registry = "sparse+https://<your-mirror>/api/cargo/crates-io/index/"
  ```
- **Disk:** a full `cargo test --workspace` build needs ~25–40 GB under `target/`; `cargo clean` between big phases.
- **Install the CLI once:** `cargo install --path crates/sysml-cli --locked` (add `--offline` on an air-gapped host) gives `rsysdsl` on `PATH`.

## 2c. Running the brownfield corpus pipeline (PX4 trial T5) behind corporate gates

The model-authoring tools are pure Rust and fully offline. The corpus pipeline needs three outside inputs; get them on a connected machine and copy them in:

1. **The corpus** (16 public PX4 / Pixhawk documents, pinned by commit SHA): on a connected machine run `bash scripts/fetch-px4-corpus.sh corpus/` (needs `curl` and `python3` with `pypdf`; uses `raw.githubusercontent.com` — no GitHub API or `gh` needed). Copy the resulting `corpus/` folder (≈ 7.5 MB incl. PDFs; `manifest.json` records SHA-256 and the source SHAs). If `raw.githubusercontent.com` is blocked, download the same files from a mirror and keep the file names; the PDF→text step only needs `pypdf` (`pip download pypdf` on a connected machine, `pip install --no-index pypdf-*.whl` inside).
2. **docmem** (deterministic, no-LLM scanner): `git clone https://github.com/yoavbendor/cppognee` (or copy the repo). Only `apps/docmem/docmem/scan.py` is used; put both the repo root and `apps/docmem` on `sys.path` and call `docmem.scan.scan_file`. No pip install, no model server.
3. **Python 3** for the scan and the KG-export script. There is no packaged scan → `reconcile` KG producer yet (stage C6.9); until then a short script builds `KgExport` JSON (schema in `crates/sysml-analyze/src/reconcile.rs`) from the scan output.

Then: author the model with `rsysdsl new <name> --dir <dir>`, and run `cargo test`, emit with `--omit-std`, `rsysdsl audit --stdlib --strict`, `rsysdsl lint --strict`, `rsysdsl tbd`, `rsysdsl reconcile --kg ... --files ... --corpus-dir corpus/`, `rsysdsl view`.

**Known pitfall (T5 finding, fix planned in C6.1):** every scaffolded crate names its binary `emit`. Never share one `CARGO_TARGET_DIR` between two model crates — `cargo run --bin emit` can execute the other crate's binary and silently emit the wrong model. Give each model crate its own target dir (the default when you don't set `CARGO_TARGET_DIR`).

---

## 3. Viewing Emitted `.sysml` in VS Code or Standalone Offline HTML

### Option A — Zero-Install Standalone Offline HTML Viewer (`rsysdsl view`)

If you do not want to install any VS Code extensions, `rsysdsl view` bundles the MIT-licensed `VSCode_SysML_Extension` runtime together with D3, ELK, and Cytoscape into a single self-contained `.html` file that works offline over `file://` (or via `--serve`):

```bash
cargo run -q -p sysml-cli -- view target/starter_model.sysml --view interconnection -o target/starter_model.html
# Or launch a local loopback server on http://127.0.0.1:8080/
cargo run -q -p sysml-cli -- view target/starter_model.sysml --view interconnection --serve --port 8080
```

Features included in the generated HTML:
- **10 interactive diagram views:** General (`general`), Interconnection/IBD (`interconnection`), State (`state`), Action Flow (`activity`), Sequence (`sequence`), Package (`package`), Tree (`tree`), Hierarchy (`hierarchy`), Graph (`graph`), and Case (`usecase`).
- **SVG / PNG export** and **Light / Dark theme toggle** (`--theme light` or `--theme dark`).

### Option B — VS Code Extensions

1. Open the `rsysdsl` workspace in VS Code.
2. Install either (or both):
   - **[SysML v2 Support (`JamieD.sysml-v2-support`)](https://marketplace.visualstudio.com/items?itemName=JamieD.sysml-v2-support)** — syntax highlighting, outline navigation, and diagram previews.
   - **`sysml-reactflow`** (listed on [awesome-sysml](https://github.com/mycr0ft/awesome-sysml)) — interactive Internal Block Diagram (IBD) / Block Definition Diagram (BDD) graph renderer.
3. Open any emitted file (e.g., `target/starter_model.sysml` or `target/my_system.sysml`). Because every model crate defines a single top-level context `#[sysml::part]` with `#[sysml::connect(...)]` arrows, the IBD view will immediately show your Visio boxes and connections cleanly.

---

## 4. Starter Prompts for Cursor-CLI (Cost-Aware Models)

### Phase 1 Prompt — Visio Diagram to High-Level Model
```text
Read AGENTS.md first (and .agents/skills/rsysdsl-modeling/references/PATTERNS.md if needed).
Copy examples/starter_model to examples/<my_system>, register it in root Cargo.toml,
and model the attached Visio diagram (<path/to/diagram.png or .vsdx>) strictly in rsysdsl Rust.
Do NOT edit .sysml files directly.
Run `cargo test -p <my-system>`, emit `target/<my_system>.sysml`, and pass
`cargo run -q -p sysml-cli -- audit --files target/<my_system>.sysml --stdlib --strict --pretty`
with 0 errors and 0 warnings before finishing.
```

### Phase 2–3 Prompt — Crystallizing a Corpus (Provenance, Requirements, States)
```text
Follow Phase 2 and Phase 3 of .agents/skills/rsysdsl-modeling/references/CHECKLISTS.md on examples/<my_system>.
Read the documents in <docs_folder/>. For each requirement, add a #[sysml::requirement(id = "...")]
with #[sysml::rationale("Source: <file>, <section>")] provenance, #[sysml::require_constraint(...)]
for every numeric threshold, and #[sysml::satisfy(...)] on the realizing part.
Add #[sysml::state] enums for operating/fault modes and #[sysml::calc] for documented formulas.
Re-emit target/<my_system>.sysml, verify 0 errors / 0 warnings / 0 orphan requirements via
`rsysdsl audit --files target/<my_system>.sysml --stdlib --strict`, and print the Markdown trace matrix.
```
