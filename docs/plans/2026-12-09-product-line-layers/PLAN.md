# Product lines as modules → core + features → products

Status: approved 2026-12-09; in implementation (see Phases).

## Why

Today a product line comes out of rsysdsl as **one model with every product mixed in**: one abstract
base (`CordlessToolBase`), every variant specializing it in the same package, product-specific parts
beside shared ones, and optionally a `#[sysml::variation]` enum over all of them. The modeling loop's
`plan_variants` produces the same shape from documents. It is valid SysML v2, but it is hard to follow
and it is not how project management and engineering think about the product line.

They think in layers (whiteboard, 2026-12-09):

```
                Product A        Product B                 Product C
                  ▲   ▲           ▲      ▲                   ▲    ▲
                  │   └── Feat A  │      └── Feat B          │    └── Feat A
                  │               │                          │
             Product Core    Product Core with               Product Core
                             Base A + variant b
                  ▲
   ┌──────────────┴───────────────┐            Features
   │ Product Core = Base A, Base B │            Feat A ◄── Mod A
   └───────────────────────────────┘            Feat B ◄── Mod B, Mod C
   ───────────────────────────────────────────────────────────────────
   Modules:  Base A, Base B  (base modules)      Mod A, Mod B, Mod C (optional modules)
```

- **Modules** are the parts library: base modules and optional modules, plus named variants of
  modules (`Base A + variant b`).
- The **Product Core** is built from the base modules and is shared by every product.
- A **Feature** is a product capability. It has its own requirements and is delivered by one or more
  optional modules (Feat B = Mod B + Mod C).
- A **Product** is the core, plus adaptations (it picks a library variant of a base module), plus the
  features it has. Nothing else.

Decisions taken with the user (2026-12-09):

| Question | Decision |
| --- | --- |
| What is a feature | A capability with its own requirements, plus the optional modules that deliver it and how they attach to the core. Choosing a feature for a product brings in those modules and makes the product answer for the feature's requirements. |
| What is an adaptation | A named, reusable module variant in the module library (`BaseAVariantB` specializes `BaseA`; it may change values and swap sub-parts). A product picks it; a product never edits a module in place. |
| Layout and delivery | One model in layered packages (Modules, Core, Features, one package per product). rsysdsl emits a `.sysml` file and a view per product, and a product × feature × module matrix. The old "all products in one place" variation can still be generated from it. |
| First iteration covers | DSL + checks, CLI outputs, the docs → model loop, the example + skill/docs. |
| Feature variants | A feature can have variants too (`FeatAVariantX :> FeatA`): Product C is Core + a variant of Feat A. Same mechanism as module variants. |
| Product-specific parts | Allowed: sometimes all it takes to make a new product is one added part (a SW capability, a regulatory approval sticker). They are reported (matrix, `product-specific`), not warned about. |
| Counts | A module can be used many times under different names (three `HardDisk` usages on different PCIe ports, some PCs one, some three). Base / optional / product-specific is a property of the **usage**, not of the module. |
| Wording | Docs and views say **product feature** (in SysML v2 every usage is a "feature"). |

## 1. The SysML v2 it emits

Everything is plain SysML v2: specialization, redefinition, metadata. The roles live in the `.sysml`
as metadata, not only in Rust. That way every operator works on `--files` input, and the lifter
round-trips the roles.

```sysml
package ProductLine {                       // new sysml-std library package (SysmlStdProductLine)
    metadata def Module;                    // a library module (role base/optional is derived, see §3)
    metadata def ModuleVariant { ref part variantOf; }
    metadata def Core;
    metadata def Feature  { ref part requires[*]; ref part excludes[*]; }
    metadata def Product;
}

package PumpLineModules {
    part def BaseA   { @Module; part seal : Seal; port out : FluidPort; attribute mass = 1.0 [kg]; }
    part def BaseAVariantB :> BaseA { @ModuleVariant { variantOf = BaseA; }
        part :>> seal : HighTempSeal; attribute :>> mass = 1.3 [kg]; }
    part def BaseB   { @Module; ... }
    part def ModA    { @Module; ... }
    part def ModB    { @Module; ... }
    part def ModC    { @Module; ... }
}

package PumpLineCore {
    abstract part def ProductCore { @Core;
        part baseA : BaseA;
        part baseB : BaseB;
        connect baseA.out to baseB.in;
    }
}

package PumpLineFeatures {
    requirement def <'FA-001'> FeatAFlow { ... }
    abstract part def FeatA :> ProductCore { @Feature;      // a feature specializes the core:
        part modA : ModA;                                  // its modules and its wiring to the core
        connect modA.out to baseA.auxIn;                   // are written once, here
        satisfy requirement : FeatAFlow;
    }
    abstract part def FeatB :> ProductCore { @Feature;
        part modB : ModB; part modC : ModC; ...
    }
}

package ProductB {
    part def ProductB :> ProductCore, FeatB { @Product;     // core + features (the whiteboard arrows)
        part :>> baseA : BaseAVariantB;                    // adaptation = pick a library variant
    }
}
```

Why a feature **specializes the core** (a "mixin"):

- the wiring between a feature's modules and the core is written once, in the feature, and not
  repeated in every product;
- a product is literally `:> ProductCore, FeatA, FeatB`, which is what the whiteboard arrows say;
- the core's parts reach a product once through every path (a diamond), so budgets count them once.

Alternatives considered:

- **150% core with `0..1` optional usages.** This is the classic SysML v2 variability idiom. It
  rebuilds the mixed model we are leaving, so we do not author it. We can still generate it (§4,
  `--as-variation`).
- **A feature as a composed part with a `ref` back to the core.** This keeps the feature's modules in
  a sub-tree, but every product has to bind the `ref` and every path gets one level deeper. It is the
  fallback if P0 shows that the validator or the budget code cannot handle the diamond.

## 2. The DSL (what an engineer writes)

The new attributes are thin sugar over the existing `part` machinery. Each one adds a role and the
rustc checks for that role.

```rust
#[sysml::package(name = "PumpLineModules", layer = "modules")]
pub mod modules {
    #[sysml::module]
    pub struct BaseA { /* ports, attrs, sub-parts as today */ }

    /// Base A for hot media (source: ...).
    #[sysml::module(variant_of = BaseA)]          // = specializes(BaseA) + @ModuleVariant
    pub struct BaseAVariantB {
        #[sysml::part(redefines)] pub seal: HighTempSeal,
        #[sysml::attr(redefines = "mass", default = 1.3, unit = "kg")] pub mass: Quantity<f64>,
    }
    #[sysml::module] pub struct ModA { /* ... */ }
}

#[sysml::package(name = "PumpLineCore", layer = "core")]
pub mod core {
    #[sysml::core]                                // abstract part def + @Core
    #[sysml::connect(from = base_a.out, to = base_b.inlet)]
    pub struct ProductCore {
        #[sysml::part] pub base_a: BaseA,
        #[sysml::part] pub base_b: BaseB,
    }
}

#[sysml::package(name = "PumpLineFeatures", layer = "features")]
pub mod features {
    #[sysml::feature(core = ProductCore)]         // optional: requires(FeatX), excludes(FeatY)
    #[sysml::satisfy(req = FeatAFlow, id = "FA-001")]
    #[sysml::connect(from = mod_a.out, to = core.base_a.aux_in)]   // `core.` = the inherited core
    pub struct FeatA { #[sysml::part] pub mod_a: ModA }
}

#[sysml::package(name = "ProductB", layer = "product")]
pub mod product_b {
    #[sysml::product(core = ProductCore, features(FeatB), adapt(base_a = BaseAVariantB))]
    pub struct ProductB {
        // datasheet-level figures, satisfy/verify of product requirements; no new parts
    }
}
```

- `core.<path>` (in a feature or a product) and `<feature>.<path>` (in a product) reach inherited
  parts. The macro rewrites them to the SysML path (`baseA.auxIn`). This replaces today's
  `#[sysml::part(ref)] pub base: CordlessToolBase` field and its `from_sysml = "motor.mechOut"`
  overrides.
- `rsysdsl new <name> --product-line` scaffolds the four layers with one module, the core, one feature
  and one product, and they compile.

## 3. Checks

**rustc** (Gate 1, one `trybuild` compile-fail test per rule):

| Rule | Check |
| --- | --- |
| R1 | Every part of a `#[sysml::core]` and of a `#[sysml::feature]` is a `#[sysml::module]` (or a variant of one): trait bound `SysmlModule`. |
| R2 | `adapt(x = V)`: `x` is a usage of the core (or `feat.x` of a selected feature) and `V: ModuleVariantOf<TypeOf<x>>`. A feature variant `#[sysml::feature(variant_of = FeatA, adapt(...))]` is checked the same way. |
| R3 | Every feature listed in a product has `Feature::Core == Product::Core`. |
| R4 | `requires` / `excludes` hold for each product's feature list (const assertions generated by `#[sysml::product]`). |
| R5 | A part a `#[sysml::product]` adds is a product-specific part. It is allowed (a SW capability, an approval sticker), must still be typed by a `#[sysml::module]` or a `#[sysml::part]`, and is listed as `product-specific` in the matrix. |
| R6 | Layer discipline: a `layer = "modules"` package holds no core, feature or product; a feature package holds no product; and so on. |

**lint** (on the emitted `.sysml`, so it also works on lifted models), new `PL` rules:

| Rule | Level | Finding |
| --- | --- | --- |
| PL001 | warn | Orphan module: no core, feature or variant uses it. |
| PL002 | error | A feature with no module, or a feature no product selects (warn). |
| PL003 | error | The same usage name declared by the core and by a feature, or by two features a product selects (two parts would collide). Using one module several times under different names is fine. |
| PL004 | info | Product-specific parts, listed (not a warning). |
| PL005 | warn | A product redefines something *inside* a module: make it a module variant in the library. |
| PL006 | warn | A module variant that changes nothing, or two variants that are identical. |
| PL007 | error | A product that does not satisfy a requirement of a feature it has (inherited satisfy that is unbound). |
| PL008 | warn | Two products with the same adaptations and features. |

A role (base, optional, product-specific) belongs to a **usage**, not to a module, and is derived from
where the usage lives (core, feature, product). One `HardDisk` module may be used as `disk0` in the core,
`disk1` and `disk2` in a product feature "Extra storage", or as a product-specific part.

## 4. CLI outputs

| Command | Output |
| --- | --- |
| `rsysdsl product-matrix --model X --format markdown\|csv\|json` | The table engineering and PM read (below), plus feature → modules and feature → requirements tables. |
| `rsysdsl emit --split <dir>` | One `.sysml` per package: `Modules`, `Core`, `Features`, one per product, plus `ProductLine.sysml` importing them. |
| `rsysdsl emit --product ProductB` | A self-contained `.sysml` holding only what ProductB uses: the core, its features' modules, the variants it picked. This is the file a product team reads. |
| `rsysdsl view --product-line` / `view --product ProductB` | The whiteboard as a page: modules at the bottom, core and features in the middle, products on top, with the selected path highlighted per product. |
| `budget / refute / trade-study / what-if --product P` | The existing operators with the product as context. `trade-study --products` compares the products. |
| `rsysdsl emit --as-variation` | The classic `variation part def <Line>Products { variant part productA : ProductA; ... }`, for tools and for the existing design-space code that expect one. |
| `rsysdsl layer --model X` | Migration: for an existing mixed model, proposes Core (parts every variant has), feature candidates (optional parts grouped by which products have them; parts that always come together form one candidate) and module variants (per-variant redefinitions of a shared part). |

`product-matrix` for the whiteboard as I read it:

| Module | Role | Product A | Product B | Product C |
| --- | --- | --- | --- | --- |
| Base A | base | core | **variant b** | core |
| Base B | base | core | core | core |
| Mod A | optional (Feat A) | Feat A | – | Feat A **variant x** |
| Mod B | optional (Feat B) | – | Feat B | – |
| Mod C | optional (Feat B) | – | Feat B | – |

## 5. The docs → model loop

- `plan_variants` becomes `plan_product_line`. Its input is still a has / lacks / unstated row per
  component and product, plus "adapted in product X: how". It returns placement: **core** (every
  product, or called the platform), **feature candidates** (the `rsysdsl layer` grouping, named from the
  sources' own words: option, kit, package, feature) and **module variants**.
- Skeleton by layer: Modules, then Core, then Features, then Products, with `rsysdsl check` after each.
  The loop refuses a product file that adds a part (R5) and a feature without modules (PL002).
- Coverage labels a section by the layer it feeds. A section that names a product goes to that product
  package. A section that names a feature or option goes to the feature. An unlabelled section is
  probably about a module.
- The rubric and the code review get the layering rules. `MINI_SKILL.md` gets a short product-line page.
- Evaluation: compare the old loop and the new loop on the OreSat corpus (docmem
  `docs/eval/2026-12-06-product-corpora/`). It has three missions on one modular card bus: shared cards
  are the core, cards added per mission are the features (reaction wheels in OreSat0.5), and processor
  swaps are module variants (STM32 → MCX-N in OreSat1). `oresat-configs` `cards.csv` per mission is a
  ready-made key for `product-matrix`. Measure: PL lint clean, matrix against `cards.csv`, product
  file size, value coverage unchanged or better. BIRDS (1U/2U vs 3U+) is the second corpus.

## 6. Example, skill and docs

- New example `examples/power_tools_line`: the power tools family in layers. Modules: motor,
  inverter, MCU, trigger HMI, temperature sensor, battery packs, chuck gearbox, anvil, blade arbor,
  guard interlock, plus e.g. a high-power motor variant. Core: the cordless platform. Features:
  Drilling, Impact, Cutting (with the blade-guard safety requirements). Products: Drill, Impact
  Driver, Circular Saw. `power_tools_family` stays as the "before" model and keeps the existing
  refute/trade-study tests. `emit --as-variation` of the new example must give the same design-space
  answers (a test).
- `PATTERNS.md` Pattern 11 "Product line", compiled in `crates/sysml-dsl/tests/patterns_pl.rs`. It is
  the whiteboard (Base A/B, Mod A/B/C, Feat A/B, Products A/B/C).
- `AGENTS.md`: a concept-map row, and a golden rule: *a product line is modules → core + features →
  products; never one package with every product in it.* `ERRORS.md` gets one row per R and PL rule.

## Phases

| Phase | Work | Done when |
| --- | --- | --- |
| P0 spike | Hand-write §1 for the whiteboard: diamond via features, `:>>` to a variant, the metadata library. | Open-MBEE validator with stdlib: 0 errors and 0 warnings. `budget` counts the core once. If either fails, switch to the `ref` fallback (§1) before P1. |
| P1 IR + emit | Roles as metadata in IR, `SysmlStdProductLine` package, `emit --split`, `emit --product`. | Round trip: emit → lift → emit is identical. Per-product file validates on its own. |
| P2 macros | `module`, `core`, `feature`, `product`, `layer =`, the `core.` / `<feature>.` path rewriting, R1–R6. | One compile-fail test per rule. Pattern 11 compiles. |
| P3 lint | PL001–PL008, `audit --strict` treats PL errors as errors. | A test model per rule fires exactly that rule. |
| P4 CLI | `product-matrix`, `view --product-line/--product`, `--product` on budget/refute/trade-study/what-if, `--as-variation`, `layer`. | `power_tools_line`: matrix matches the hand key. `--as-variation` answers match `power_tools_family`. |
| P5 example + docs | `power_tools_line`, Pattern 11, AGENTS/ERRORS/MINI_SKILL, `rsysdsl new --product-line`. | `cargo test --workspace` and the snippet checks pass. |
| P6 loop | `plan_product_line`, layered skeleton, coverage labels, rubric, eval. | The eval shows the new loop puts at least as many components in the right place as the key, with PL lint clean. |

**Progress (2026-12-09):** P0, P1, P2, P3 done. P4 done (2026-12-10: `view --product-line/--product`,
`product_line_view.rs`, one offline HTML page from the product matrix; `rsysdsl layer`, `layer_proposal.rs`,
products from `--products` or the largest `variation part def`). P5 done (`rsysdsl new --product-line` included); `power_tools_line` is a fresh layered model
(own modules and ports), so its `--as-variation` test checks that the view validates rather than
comparing answers with `power_tools_family`. P6 done (2026-12-10): `--product-line on`, eval in
`docs/eval/product_line_oresat/` (Haiku 5.5 card F1 1.0 in 3/3 runs, PL lint clean; Haiku 4.5 finishes at 0.967).

P0 decides the shape, so it goes first. P1 to P3 can be delegated in pieces (`notes/DELEGATION.md`
style briefs) once P0 has fixed the emitted SysML.

## Answered 2026-12-09

1. Docs and views say **product feature**; the DSL attribute stays `#[sysml::feature]`.
2. Counts: yes, many named usages of one module (see §3, roles belong to usages).
3. Variants: modules **and product features** have variants (the whiteboard's Product C uses a Feat A
   variant).
4. Product-specific parts: allowed, reported.
5. The whiteboard: Product A = Core + Feat A, Product B = Core with Base A variant b + Feat B,
   Product C = Core + a variant of Feat A.

## Later

- **Feature-model exchange.** Export and import the product-feature layer (requires/excludes, which
  products have which) as UVL, the format of the 484 models in the docmem corpus survey.
