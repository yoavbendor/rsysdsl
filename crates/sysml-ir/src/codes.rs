//! Every code that a finding about a model can carry: what it means and how it is usually repaired.
//!
//! `rsysdsl explain <code>` prints an entry, and `docs/CODES.md` lists them all. A finding has its own
//! `fix:` line, which names the elements: that comes first, and the text here says it in general.
//!
//! A test of each producer fails on a code that is not here, and so does `scripts/codes.py`. Models
//! name codes (`allow("W001", ..)`), so a code is not renamed.

/// One code, its meaning and its usual repair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Code {
    pub id: &'static str,
    pub meaning: &'static str,
    pub fix: &'static str,
}

/// The codes that one part of the checks gives.
#[derive(Debug, Clone, Copy)]
pub struct Group {
    pub name: &'static str,
    pub codes: &'static [Code],
}

macro_rules! codes {
    ($($id:literal $meaning:literal $fix:literal;)*) => {
        &[$(Code { id: $id, meaning: $meaning, fix: $fix }),*]
    };
}

/// The entry of `id`. A rule of the SysML validator (`openmbee:..`) has the entry `audit`, and a
/// network check may be named as `net-check` names it, without `net_`.
pub fn find(id: &str) -> Option<&'static Code> {
    let id = match id.starts_with("openmbee:") {
        true => "audit",
        false => id,
    };
    let network = || all().find(|c| c.id.strip_prefix("net_") == Some(id));
    all().find(|c| c.id == id).or_else(network)
}

pub fn all() -> impl Iterator<Item = &'static Code> {
    GROUPS.iter().flat_map(|g| g.codes)
}

/// Stops a debug build, so a test, on a code without an entry.
pub fn assert_registered<'a>(ids: impl IntoIterator<Item = &'a str>) {
    if cfg!(debug_assertions) {
        for id in ids {
            assert!(
                find(id).is_some(),
                "the code `{id}` is not in sysml-ir/src/codes.rs"
            );
        }
    }
}

/// The code in front of a message as `[code] text`, if it is one of these.
pub fn leading(message: &str) -> Option<&'static Code> {
    find(message.strip_prefix('[')?.split_once(']')?.0)
}

pub const GROUPS: &[Group] = &[
    Group {
        name: "Reading a model",
        codes: codes! {
            "parse_error" "The text is not `.msysml`, so nothing of it is checked." "Correct the place that the message names; `docs/MSYSML.md` shows each form.";
            "bad_expression_syntax" "An expression cannot be read." "Use numbers with units, names, `+ - * /`, comparisons, `and`, `or`, `not`, `if/then/else` and calls.";
            "bad_constraint_syntax" "A `require` or `assume` cannot be read." "Write it as a comparison, such as `actual <= limit`.";
            "bad_logic_syntax" "A logic rule, fact or requirement cannot be read." "Write it as `term => term`, with `&&`, `!=` and `false` where needed.";
            "bad_number" "A number is too large or too small to compute with." "Write a number between 1e-300 and 1e300, or choose another unit.";
            "empty_model" "The file has no model in it." "Write a package: `pkg Name { part Thing { attr mass = 1.0 [kg] } }`.";
            "file_not_read" "A file cannot be read." "Check the path and the rights of the file.";
            "not_simulated" "`rsysdsl run` cannot compute with a text or an expression; the model can still be right." "Nothing to repair, unless the value has to be simulated: give it a number.";
        },
    },
    Group {
        name: "Names",
        codes: codes! {
            "unknown_name" "A name is used that nothing has, or that is declared as another kind." "Declare it, or correct the name; the message suggests the nearest one.";
            "unknown_type" "A part or port has a type that is not declared." "Declare the type, or import its package.";
            "unknown_package" "A patch names a package that the model does not have." "Declare the package with `pkg`, or add it with `upsert pkg`.";
            "unknown_target" "A patch names a definition that the package does not have." "Use the name of an existing definition, or `upsert` it.";
            "unknown_attribute" "A patch sets an attribute that the definition does not have." "Use an existing attribute, or `upsert` the definition with the new one.";
            "ambiguous_name" "A name stands for definitions of several packages." "Import the package that is meant, or write the path: `Pkg::Name`.";
            "duplicate_definition" "Two definitions have the same name, and only one would be in the model." "Rename one; to change a definition use `in pkg` or `upsert pkg`.";
            "duplicate_member" "A definition declares a member twice." "Remove one, or give it another name.";
            "written_twice" "The same line stands twice." "Remove one, or change what the copy should say.";
            "reserved_name" "A `calc` has the name of a function of the language." "Give the `calc` another name, or call the function without declaring it.";
            "reserved_package_name" "A package has the name of one that comes with the tool, which is not checked." "Give the package another name.";
            "hides_a_unit" "A name is also a unit, which then means the name." "Give it a longer name.";
            "inherited_twice" "An attribute is declared again that is inherited already." "Write `:>> name` to give the inherited one its value, or use another name.";
        },
    },
    Group {
        name: "Values and units",
        codes: codes! {
            "missing_unit" "A number has no unit, so nothing can check it." "Add `[kg]`, `[W]`, ..., `[1]` for a plain number, or `[TBD(\"reason\")]`.";
            "unit_of_no_number" "Something that is no number has a unit." "Remove the unit, or give a number.";
            "bad_unit_symbol" "A unit is not known." "Use an SI symbol, or add `@custom_unit(\"reason\")`.";
            "bad_unit_not_in_omg" "A unit is not in the SI library of SysML." "Use the unit that the message names, and convert the value.";
            "bad_redefinition_unit" "An inherited value is redefined as another quantity." "Give the value in the inherited unit, or declare it under another name.";
            "bad_redefines_field" "`:>>` names no inherited attribute." "Check the name in the parent, or remove `:>>`.";
            "mixed_units_value" "The two sides of a value have different dimensions." "Use values of the same dimension on both sides.";
            "mixed_units_constraint" "The two sides of a requirement have different dimensions." "Compare values of the same dimension.";
            "mixed_units_calc" "A `calc` adds or compares different dimensions." "Use values of the same dimension on both sides.";
            "mixed_units_action" "An action assigns a value of another dimension." "Assign a value of the dimension of the attribute.";
            "mixed_units_guard" "A guard compares different dimensions." "Compare values of the same dimension.";
            "integer_division" "Two whole numbers are divided, which drops the remainder." "Write one with a decimal point: `1.0 / 2.0`.";
            "not_a_number" "A value is not a number at the start, perhaps by a division by zero." "Give the divisor a value that is not 0.";
            "value_cycle" "A value is computed from itself." "Give one of the values as a number.";
            "not_a_condition" "A value stands where true or false is needed." "Compare it: `power > 3.0`.";
            "truth_as_number" "Something true or false stands where a number is needed." "Say which numbers it stands for: `if isHot then 1.0 else 0.0`.";
        },
    },
    Group {
        name: "Calculations",
        codes: codes! {
            "bad_call_count" "A `calc` is called with another number of values than it takes." "Call it as the message shows.";
            "bad_call_unit" "A `calc` is called with a value of another dimension." "Pass values in the units of the parameters.";
            "calc_cycle" "A `calc` calls itself and never gives a value." "Write the formula without the call.";
            "opaque_call_in_calc" "A function is called that the model does not have." "Declare a `calc` with that name.";
            "budget_outside_bind" "`budget(..)` stands outside the `bind` of a `satisfy`." "Write the sum there: `satisfy X id: \"R-1\" (bind total = budget(power))`.";
            "never_used" "The result does not depend on a parameter." "Use the parameter, or remove it.";
            "unused_calc" "A `calc` is never called." "Call it where its result is needed, or remove it.";
        },
    },
    Group {
        name: "Ports and connections",
        codes: codes! {
            "bad_port_mismatch" "A connection joins ports of different types." "Connect a port `P` with its `~P`, or with that of a special kind of `P` (`port Q :> P`), or mark the connection `@tbd(\"reason\")`.";
            "bad_port_polarity" "A connection joins two ports that point the same way." "Make the receiving port `~P`, swap the ends, or mark the port `symmetric`.";
            "interface_end_mismatch" "The ends of an interface do not match the ports that it connects." "Use the interface whose `end` types match (a special kind of an end will do), or change its ends.";
            "no_interface_ends" "An interface declares no ends." "Give it two: `end src : P; end dst : ~P;`.";
            "untyped_connections" "Connections have no interface type, so their kind is not said." "Write `connect a -> b via SomeInterface`.";
            "unclassified_interfaces" "Interfaces have no common base, so they cannot be told apart by kind." "Declare an abstract base interface and specialize it.";
            "unconnected_port" "A port is connected to nothing." "Connect it, or remove it.";
            "not_connected" "Two ports fit each other and nothing connects them." "Add the `connect` that the message names, or remove the port.";
            "E001" "A connection ends at a part or port that is not there." "Declare the part and port of the end, or correct the path.";
        },
    },
    Group {
        name: "Behaviour",
        codes: codes! {
            "no_initial" "A state machine does not say where it starts." "Add `initial <Mode>`.";
            "not_exhibited" "A state machine belongs to a part that does not exhibit it." "Add `exhibit <Machine>` to the part.";
            "unknown_initial_state" "The initial state is not declared." "Declare the mode, or name an existing one.";
            "unknown_transition_state" "A transition names a state that is not declared." "Declare the mode, or correct the name.";
            "unknown_action" "An entry, do or exit action is not defined." "Define the action, or correct the name.";
            "unknown_action_field" "An action sets what is no attribute of its part." "Assign an attribute of the parameter.";
            "write_to_read_only" "An action changes a part that it only reads." "Write the parameter as `&mut Part`.";
            "unknown_after_duration" "`after` names an attribute that the part does not have." "Declare it with a time unit, or correct the name.";
            "after_wrong_unit" "`after` is given a value that is not a time." "Give it in `[s]`.";
            "unknown_rate_field" "`rate_of:` names no attribute." "Write `rate_of: Part::attribute` with an attribute of the part.";
            "unknown_rate_input" "A rate law takes a value that the part does not have." "Name the parameter like an attribute of the part, or declare it.";
            "bad_rate_input_unit" "A rate law takes a value in another unit than the part has." "Declare the parameter in the unit of the attribute.";
            "bad_rate_unit" "A rate law does not give the change per second of its attribute." "Return the attribute's unit per second: `-> K/s`.";
            "duplicate_rate" "An attribute has two rate laws." "Combine them into one `calc`.";
            "FSM-UNREACHABLE" "A state cannot be reached from the initial state." "Add the transition into it that the source describes, or remove the state.";
            "unreachable_state" "A state has no transition path from the initial state." "Add the transition that the source describes, or remove the state.";
            "dead_end_state" "A state has no transition out of it." "Add the way out, unless the machine is meant to end there.";
            "overlapping_guards" "Two transitions of a state may be possible at once." "Make their guards exclude each other.";
            "skipped_steps" "A run leaves out steps of a sequence." "Check the order of the transitions against the source.";
            "unperformed_action" "An action is never performed." "Let a part or state perform it, or remove it.";
        },
    },
    Group {
        name: "Structure",
        codes: codes! {
            "bad_specialization_kind" "A definition specializes one of another kind." "Specialize a definition of the same kind.";
            "specialization_cycle" "A definition specializes itself through others." "Remove the `:>` that closes the circle.";
            "containment_cycle" "A part contains itself without end." "Remove one part of the circle, or make it optional: `[0..1]`.";
            "bad_variation_member" "A variant does not specialize the base of its variation." "Add `:> Base` to the variant.";
            "duplicate_part_shape" "Several parts have the same members and no common base." "Put the members on an abstract part and specialize it.";
            "flat_god_assembly" "One part holds very many parts directly." "Group them into subsystems.";
            "wide_part" "A part has many direct parts." "Group them, if the source does.";
            "repeated_sibling_part" "Each variant declares the same part." "Move it to the common base.";
            "repeated_sibling_attribute" "Each specialization declares the same attribute." "Declare it on the base and redefine it in the specializations.";
            "renamed_inherited_attribute" "A specialization declares under a new name what it inherits." "Redefine the inherited attribute instead.";
            "inherited_std_default" "A value comes from the default of a standard part, not from the source." "Redefine it with the sourced value, or mark it TBD.";
            "count_attribute_instead_of_multiplicity" "An attribute counts parts." "Give the part usage a multiplicity and remove the count.";
            "orphan_part_def" "A part is defined and used nowhere." "Use it, or remove it.";
            "unused_definition" "A definition is used nowhere." "Use it, or remove it.";
            "missing_doc" "Definitions have no doc comment." "Write a `///` line that says what each is and where it comes from.";
            "missing_physical_unit" "A value that looks physical has no unit." "Give it the unit of the source, or mark it TBD.";
        },
    },
    Group {
        name: "Requirements",
        codes: codes! {
            "bad_duplicate_req_id" "Two requirements have the same ID." "Give each its own ID.";
            "duplicate-requirement-id" "Two requirements of the model have the same ID." "Give each its own ID.";
            "bad_requirement_id" "A `satisfy` gives another ID than the requirement has." "Copy the requirement's ID.";
            "E002" "A `satisfy` names a requirement that does not exist." "Define the requirement, or correct the name.";
            "bad_satisfy_subject" "The part that satisfies is not of the kind that the requirement is about." "Satisfy it on a part of that kind, or delegate with `by`.";
            "bad_bind_req_field" "`bind` names an attribute that the requirement does not have." "Bind an attribute of the requirement.";
            "bad_bind_design_path" "`bind` names a value that the design does not have." "Correct the path, as seen from the part that satisfies.";
            "bad_bind_dimension" "`bind` joins values of different dimensions." "Bind values of the same dimension.";
            "bad_constraint_field" "A requirement uses a name that it does not declare." "Declare the attribute, or correct the name.";
            "value_of_another" "The part named by `by` is not the one whose value is bound." "Write `by` the part of the value, or bind a value of that part.";
            "satisfied_and_not" "The same requirement is both satisfied and not satisfied." "Remove the statement that is not true.";
            "refines_loop" "A requirement refines itself through others." "Remove the `refines` that goes from the higher to the lower level.";
            "not_linked" "No value of the design reaches the requirement, so nothing is checked." "Bind a value: `satisfy X ... (bind actual = part.value)`.";
            "nothing_required" "A requirement has values and no `require`, so every design satisfies it." "Say what has to hold: `require actual <= limit`.";
            "requirement-fails" "A design does not meet a requirement." "Compare both numbers with the source; never change a value to make it pass.";
            "requirement-not-judged" "A requirement cannot be computed for a part." "Correct what the part supplies through `bind`: an existing value in a fitting unit.";
            "requirement-evaluation-error" "A constraint cannot be evaluated." "Align the attribute names and units in the constraint.";
            "requirement-not-satisfied" "The design says `not satisfy`." "Change the design, or agree with the stakeholder on what it can meet.";
            "orphan-requirement" "Nothing satisfies a requirement." "Add `satisfy` on the part that fulfills it, with a `bind`.";
            "uncoupled-requirement" "A `satisfy` has no `bind` and no test, so no change of the design can affect it." "Add a `bind` to a value of the design, or a verification case.";
            "paper_satisfy" "A requirement is satisfied on paper only: no `bind`, no test." "Add a `bind` to a value of the design, or a verification case.";
            "prose-only-requirement" "A requirement is only text." "Add a constraint or a logic line, refine it, or mark it TBD.";
            "no-requirements" "The model has parts and no requirement." "Write the requirements of the source, each satisfied by a part.";
            "tautological_requirement" "All values of a requirement are fixed, so its verdict can never change." "Bind a value of the design, or mark the measured one as `evidence`.";
            "tautological-requirement" "The same as `tautological_requirement`, where the maturity of the model asks for it." "Bind a value of the design, or mark the measured one as `evidence`.";
            "hollow-requirement" "Both sides of a constraint hold the same value: the measured one looks copied from the limit." "Mark the measured attribute `evidence` without a default.";
            "hollow-requirement-strict" "`hollow-requirement`, where the maturity of the model refuses it." "Mark the measured attribute `evidence` without a default.";
            "unverified_requirement" "A requirement has no test." "Add a verification case that verifies it.";
            "unverified-constrained-requirement" "A constrained requirement has no PASS verdict." "Run or add its verification.";
            "unverified-release-requirement" "Release maturity needs a PASS verdict for each constrained requirement." "Supply a verification report that covers them.";
            "logic_contradiction" "Required logic statements cannot all hold." "Record a real conflict as TBD, or correct the wrong rule or strength.";
            "logic_tradeoff" "A goal or assumption conflicts with other statements." "Note which gives way, or correct its strength.";
        },
    },
    Group {
        name: "Review of requirements",
        codes: codes! {
            "req_without_id" "A requirement has no ID, so nothing can refer to it." "Write an ID: `req Name \"SYS-001\"`.";
            "req_without_source" "A requirement does not say where it comes from." "Write `/// Source: ...` above it.";
            "req_no_stakeholder" "Others name who wants them, and this one does not." "Write `stakeholder name : Kind;`.";
            "req_no_test" "Others have a test, and this one does not." "Add `verifies <name>;` to a `verify`.";
            "req_not_testable" "A requirement has no `require`, so it cannot be tested." "Say what is measured and its limit, or mark it open.";
            "req_not_met" "The design does not meet a requirement." "Change the design or the limit, after checking the source.";
            "req_about_nothing" "A requirement names no item, so nothing can be traced to it." "Write `on <Item>`.";
            "req_named_as_item" "A requirement is named like an item and is about none." "Write which item it is about: `on <Item>`.";
            "req_items_alike" "Two item names differ by little: perhaps one thing." "Write the same name, or names that differ more.";
            "req_measures_nothing" "A requirement does not say which value it measures." "Name the value: `require Door.temperature <= limit`.";
            "req_value_of_nothing" "A value is named that no item has." "Name the item of the value, or declare it.";
            "req_value_not_modelled" "An item is modelled and lacks the value that a requirement names." "Add the attribute, or correct the name.";
            "req_no_unit" "Nothing says the unit of values that are compared." "Give a limit with a unit, or `TBD` with its unit open.";
            "req_other_quantity" "The same name is a different quantity in two requirements." "Rename one, or correct its unit.";
            "req_text_differs" "The text of a requirement says another number than its `require`." "Correct the one that is wrong.";
            "req_contradiction" "Two requirements cannot both be met." "Agree on one limit, or say when each holds with `assume`.";
            "req_tradeoff" "A requirement that is not required cannot be met with one that is." "Accept it as open, or change its limit.";
            "req_impossible" "Nothing can fulfil a requirement." "Correct a limit, or split it into two requirements with conditions.";
            "req_never_applies" "The conditions of a requirement can never all be true." "Correct a condition, or write two requirements.";
            "req_copy" "Two requirements say the same." "Remove one, or change what the copy should say.";
            "req_covered" "A requirement adds nothing to a stricter one." "Remove it, or say what is different.";
            "req_looser_than_parent" "A requirement allows more than the one that it refines." "Make its limit as strict as the one above, or stricter.";
            "req_parts_exceed_whole" "The limits of the parts together exceed that of the whole." "Give the parts smaller limits.";
            "req_seen_or_hidden" "It is not said whether a value can be seen from outside." "Write `exposes` in a requirement, or `out attr` in the item.";
            "req_value_hidden" "A requirement asks about a value that nothing shows." "Let the item show it with `out attr` or a port, and ask for it with `exposes`.";
            "req_not_exposed" "A requirement asks to see a value that the item does not show." "Write `out attr` in the item, or give it a port with the value.";
            "bad_exposes" "`exposes` names a value of no item." "Write `exposes Item.value;`, or `on Item` for the requirement.";
            "test_cannot_see" "A test uses a value that is inside the item." "Let the item show it, and ask for it in a requirement.";
            "test_misses_value" "A test does not look at a value that its requirement compares." "Capture it and use it in `pass if`.";
            "test_measures_other" "A test passes without a look at what the requirement asks for." "Add it to `pass if`, or verify another requirement.";
            "test_passes_too_easily" "A test passes beyond the limit of its requirement." "Make the limit of the test as strict as that of the requirement.";
            "test_without_verdict" "A test does not say when it passes." "Add `pass if <value> <= <limit>;`.";
        },
    },
    Group {
        name: "Open points",
        codes: codes! {
            "bad_tbd_marker" "A TBD has an unknown key or phase." "The phases are `concept`, `preliminary`, `detailed` and `release`.";
            "bad_tbd_no_reason" "A TBD says no reason." "Write why it is open: `TBD(\"supplier open\")`.";
            "bad_tbd_value_with_default" "A value is both open and given." "Remove the number, or the TBD.";
            "gap_no_reason" "Something is open and does not say why." "Write the reason in the TBD.";
            "tbd-overdue" "A TBD is due at or before the current phase." "Put in the sourced value, or agree on a later phase.";
        },
    },
    Group {
        name: "Safety and software",
        codes: codes! {
            "bad_asil_decomposition" "An ASIL decomposition adds up to less than its parent." "Use a pair of ISO 26262-9 Table 1.";
            "missing_asil_independence" "The parts of a decomposition are not said to be independent." "Add `@independent(a, b)`, if the design really is.";
            "bad_budget_role_dimension" "`@role` is on a value of another dimension." "Use the unit of the role, or correct the role.";
            "missing-safe-state" "No state matches the `safe_state` of a safety goal." "Add the state, or correct the name in `safe_state`.";
            "missing_safe_state" "The same as `missing-safe-state`, as a note of `lint`." "Add the state, or correct the name in `safe_state`.";
            "E003" "Timing of software cannot be kept: a deadline or the load of a processor." "Check `wcet`, `deadline`, `period` and `cores` against the source.";
            "E004" "Data of an AI or QM partition reaches a high-ASIL partition without a guardrail." "Put a guardrail partition in between, or give the receiver a fallback.";
            "W001" "A safety-relevant partition is allocated to no compute node." "Allocate it.";
        },
    },
    Group {
        name: "Product lines",
        codes: codes! {
            "PL001" "A module is used nowhere." "Use it in the core, a feature or a product, or remove it.";
            "PL002" "A feature adds no module." "Add the parts and wiring that deliver it, or use `requires(..)`.";
            "PL003" "Two part usages have the same name." "Give each its own name, or redefine with `adapt`.";
            "PL004" "Only some products have a part of their own." "Make it a feature if more products need it.";
            "PL005" "A product redefines a part of the core." "Check that the change belongs to this product only.";
            "PL006" "A variant module differs in nothing." "State what differs, or use the module itself.";
            "PL007" "A product selects a feature of another core." "Select features of the product's core.";
            "PL008" "Two products cannot be told apart." "Merge them, or model what differs.";
            "pl_wrong_layer" "A definition is in the package of another layer." "Move it to the package of its layer.";
            "pl_core_part_not_module" "A part of a core is not a module." "Declare it as `module` and use it as one.";
            "pl_adapt_not_variant" "`adapt` uses a module that is not a variant of the part." "Declare it `module X (variant_of: Base)`.";
            "pl_connect_bad_inherited" "`core.` names something that the core does not have." "Check the part and port names of the core, and declare `core:`.";
            "pl_feature_of_other_core" "A product selects a feature of another core." "Select features of the product's core.";
            "pl_requires_missing" "A product lacks a feature that another one requires." "Add it to `features: [..]`.";
            "pl_excludes_selected" "A product selects two features that exclude each other." "Remove one.";
            "pl_requires_variant_base_selected" "A product selects a feature and its variant." "Keep one of the two.";
        },
    },
    Group {
        name: "Governance",
        codes: codes! {
            "frozen_package" "A frozen package differs from the baseline, or is not there." "Put the change in another package.";
            "unchecked_model" "A model crate has no `sysml_checks!` line, so `cargo test` does not check it." "Add the line that the `fix:` names.";
            "unused_allowance" "`allow(..)` names a finding that the model does not have." "Remove the `allow(..)`.";
            "emit_failed" "The model could not write itself as SysML." "Make `cargo run --bin emit` of the crate succeed.";
        },
    },
    Group {
        name: "Against a knowledge graph",
        codes: codes! {
            "R001" "An entity of the knowledge graph is not in the model." "Model it, or note why it is left out.";
            "R002" "The model uses another name than the canonical one." "Use the canonical name.";
            "R003" "Parts or requirements cite no source." "Write the source above them.";
            "R004" "A conflict of the sources is not recorded in the model." "Record it as a TBD that cites both passages.";
            "R005" "A source document changed or is missing." "Extract the graph again and check the affected elements.";
        },
    },
    Group {
        name: "Network",
        codes: codes! {
            "net_syntax" "The `net` block cannot be read." "See \"A network\" in `docs/MSYSML.md`.";
            "net_shared_port" "One port is used by two links." "Give each link its own port.";
            "net_mac_clash" "Two ports of a broadcast domain have the same MAC address." "Give each its own.";
            "net_ip_clash" "Two ports of a broadcast domain have the same IP address." "Give each its own.";
            "net_l2_loop" "A layer-2 loop has no loop protection." "Remove a link, or split the VLANs.";
            "net_vlan_mismatch" "A stream arrives in a VLAN that the port discards." "Use the same VLAN on both ends.";
            "net_link_overload" "A port has more to send than it can: its queues grow without bound." "Send less, or use a faster link.";
            "net_coherent_burst_backlog" "Bursts that arrive together build a queue." "Shift the senders, or give the port more buffer.";
            "net_buffer_overflow_risk" "A queue or shared buffer can overflow." "Give more buffer, or shape the traffic.";
            "net_management_overload" "gPTP and management take too much of a switch processor." "Send less often, or use a stronger processor.";
            "net_processor_overload" "Receiving and processing take too much of a processor." "Lower the load, or use a stronger processor.";
        },
    },
    Group {
        name: "Wrappers",
        codes: codes! {
            "audit" "A finding of the SysML validator, which has no code of its own." "Follow the message; it is often a missing import or a wrong kind.";
            "lint" "A finding of `lint`; its own code stands in brackets in the message." "Explain the code in the brackets.";
            "product_audit" "A product of a product line fails the audit." "Follow the message, which names the product.";
        },
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_code_is_there_once_and_says_something() {
        let mut seen = std::collections::BTreeSet::new();
        for code in all() {
            assert!(seen.insert(code.id), "{} is there twice", code.id);
            assert!(code.meaning.ends_with('.'), "{}", code.id);
            assert!(code.fix.ends_with('.'), "{}", code.id);
        }
    }

    #[test]
    fn a_code_is_read_from_the_front_of_a_message() {
        assert_eq!(leading("[E001] S: text").unwrap().id, "E001");
        assert_eq!(leading("[openmbee:semantics] text").unwrap().id, "audit");
        assert_eq!(leading("[nothing] text"), None);
        assert_eq!(leading("E001"), None);
    }
}
