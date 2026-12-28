# Product lines: several products from shared modules

Never put every product in one model. Use four layer packages (Pattern 11 of `references/PATTERNS.md`; `rsysdsl new <name> --product-line` scaffolds them):

| Layer | Write |
| --- | --- |
| `layer = "modules"` | `#[sysml::module] pub struct ModA {..}`, `#[sysml::module(variant_of = ModA)] pub struct ModAVariantX {..}` |
| `layer = "core"` | `#[sysml::product_core] pub struct Core { #[sysml::part] pub base_a: BaseA, .. }` (base modules, wired once) |
| `layer = "features"` | `#[sysml::feature(core = Core)] #[sysml::connect(from = mod_a.out, to = core.base_a.aux_in)] pub struct FeatA { #[sysml::part] pub mod_a: ModA }` |
| `layer = "products"` | `#[sysml::product(core = Core, features(FeatA), adapt(base_a = BaseAVariantB))] pub struct ProductA {}` |

**What only some products have, and what is outside every product:**
- A feature's parts connect to the core's parts by path: `#[sysml::connect(from = mod_a.out, to = core.base_a.aux_in)]`.
- A requirement may concern one product's part: a product's slice (`emit --product P`) drops a requirement whose
  every satisfier that product lacks, so the others' slices still audit.
- Something outside every product (a ground station, an operator, a grid) goes in its own package, with a context
  part that holds a product and it: `#[sysml::connect(from = sat.core.radio.link, to = ground.link)]` reaches the
  product's core parts through `core`. A slice drops the contexts of the other products.

**Before writing Rust, write `PRODUCT_TABLE.md`:** one row per component, one column per product (named as the sources name them), each cell `has` / `lacks` / `unstated` / a count / the other type, with its source. Then place each row (Pattern 11 of `references/PATTERNS.md`, "Deriving the layers"):

- every product has it -> core; some have a *modified version* of it (same parts, values changed or parts added) -> module variant + `adapt` (the common type is the base, not a variant);
- every product has *one of several different designs* (one lacks parts the other has, or the sources describe them as separate products) -> no variant: one feature per design, each `excludes` the others, every product selects exactly one. A variant inherits every part and value of its base and cannot remove one, so a different design made a variant still "has" the base's parts;
- every product has it, counts differ -> core gets the smallest count, a feature adds the rest;
- some have it, others lack it -> a feature selected by exactly those products; rows with the same products that the sources call one capability -> one feature;
- `unstated` for some -> core only if the sources call it standard, else a feature for the stated products + a TBD note;
- only a value differs -> an attribute on the product, not a variant. Products declare no module parts.

Check with `rsysdsl product-matrix --files <f>.sysml --format markdown` (it must reproduce your table cell by cell) and `rsysdsl lint` (PL001-PL008); `rsysdsl view --product-line <f>.sysml` draws the layers as a page; plain `rsysdsl view <f>.sysml` gets product buttons that grey out the boxes and lines the picked product does not use (`#product=<Name>` in the URL opens it picked). To split an existing mixed model into layers, start from `rsysdsl layer --files <old>.sysml` (it proposes the core, module variants and feature candidates).
