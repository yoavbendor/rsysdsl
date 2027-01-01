//! What the style rules tell of a model, each with its package and words, and what they leave alone.

use sysml_analyze::{lint_model, render_lint_markdown, LintReport};

fn lint(sysml: &str) -> LintReport {
    let lifted = sysml_lift::lift_sysml_source("m.sysml", sysml);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    lint_model("m", &lifted.model)
}

/// `severity package element: message` of each finding of `code`.
fn told(sysml: &str, code: &str) -> Vec<String> {
    let found = lint(sysml).findings.into_iter().filter(|f| f.code == code);
    found
        .map(|f| format!("{} {} {}: {}", f.severity, f.package, f.element, f.message))
        .collect()
}

const NONE: [&str; 0] = [];

/// `n` parts `a1 : L` and so on.
fn leaves(n: usize) -> String {
    (1..=n).map(|i| format!("part a{i} : L; ")).collect()
}

#[test]
fn two_parts_that_say_the_same() {
    let three = "attribute p : Real = 1.0 [W]; attribute u : Real = 1.0 [V]; port q : Q;";
    let code = "duplicate_part_shape";
    let model =
        |more: &str| format!("package P {{ port def Q; part def Left {{ {three} }} {more} }}");
    assert_eq!(
        told(&model(&format!("package In {{ part def Right {{ {three} }} }}")), code),
        ["warning P Left & Right: Concrete parts `Left` and `Right` share 3 identical features (attr:p, attr:u, port:q) with no common ancestor."]
    );
    for fine in [
        "part def Right { attribute p : Real = 1.0 [W]; attribute u : Real = 1.0 [V]; }"
            .to_string(),
        format!("abstract part def Right {{ {three} }}"),
        format!("part def Right :> Left {{ {three} }}"),
    ] {
        assert_eq!(told(&model(&fine), code), NONE, "{fine}");
    }
    let cousins = format!(
        "package P {{ port def Q; part def Base; part def Mid :> Base;
           part def Left :> Mid {{ {three} }} part def Right :> Base {{ {three} }} }}"
    );
    assert_eq!(told(&cousins, code), NONE);
}

#[test]
fn interfaces_without_a_base() {
    let of = |names: &[&str]| -> String {
        let one = |n: &&str| format!("interface def {n} {{ end a : Q; end b : ~Q; }} ");
        names.iter().map(one).collect()
    };
    let code = "unclassified_interfaces";
    let model = |more: String| {
        format!("package P {{ port def Q; abstract interface def Base; package In {{ {more} }} }}")
    };
    assert_eq!(
        told(&model(of(&["I", "J", "K"])), code),
        ["warning In I, J, K: 3 concrete interfaces (I, J, K) have no abstract parent channel."]
    );
    assert_eq!(told(&model(of(&["I", "J"])), code), NONE);
    assert_eq!(told(&model(of(&["I", "J", "K :> Base"])), code), NONE);
}

#[test]
fn connections_without_a_type() {
    let code = "untyped_connections";
    let model = |more: &str, link: &str| {
        format!(
            "package P {{ port def Q; {more} part def L {{ port q : Q; }}
               package In {{ part def A {{ part a : L; part b : L; {link} }} }} }}"
        )
    };
    let cable = "interface def Cable { end a : Q; end b : ~Q; }";
    let plain = "connect a.q to b.q;";
    assert_eq!(
        told(&model(cable, plain), code),
        ["warning In A (a.q -> b.q): Part `A` has 1 connection(s) with no interface type (a.q -> b.q) while the model uses typed interfaces."]
    );
    assert_eq!(told(&model("", plain), code), NONE);
    assert_eq!(
        told(&model("abstract interface def Cable;", plain), code),
        NONE
    );
    assert_eq!(
        told(&model(cable, "interface : Cable connect a.q to b.q;"), code),
        NONE
    );
}

#[test]
fn a_long_list_of_parts() {
    let model = |n: usize, more: &str| {
        format!(
            "package P {{ part def L; part def Box {{ part l : L; }} part def A {{ {} {more} }} }}",
            leaves(n)
        )
    };
    let (flat, wide) = ("flat_god_assembly", "wide_part");
    let all =
        |n: usize, more: &str| [told(&model(n, more), flat), told(&model(n, more), wide)].concat();
    assert_eq!(
        all(11, ""),
        ["warning P A: Part `A` directly owns 11 leaf parts with no intermediate subsystem layers."]
    );
    let owns = |n: usize| {
        [format!(
            "info P A: `A` owns {n} part usages directly; a reader sees one long list."
        )]
    };
    assert_eq!(all(10, ""), owns(10));
    assert_eq!(all(9, ""), NONE);
    assert_eq!(all(10, "part box : Box;"), owns(11));
    assert_eq!(all(10, "part box { part l : L; }"), owns(11));
}

#[test]
fn a_number_without_a_unit() {
    let code = "missing_physical_unit";
    let of = |attribute: &str| {
        told(&format!("package P {{ part def Base {{ attribute old : Real = 1.0 [kg]; }} part def A :> Base {{ attribute {attribute}; }} }}"), code)
    };
    assert_eq!(
        of("power : Real = 2.5"),
        ["info P A.power: Numeric attribute `A.power` has value `2.5` without an SI unit."]
    );
    for real in [
        "acceleration : Real = 2.0",
        "duration : Real = 2.0",
        "phaseCurrent : Real = 2.0",
        "numericPower : Real = 2.0",
        "copperMass : Real = 2.0",
        "gainedMass : Real = 2.0",
    ] {
        assert_eq!(of(real).len(), 1, "{real}");
    }
    for fine in [
        "power : Real = 2.5 [W]",
        "power : Real",
        "blades : Integer = 3",
        ":>> old = 2.0",
        "gearRatio : Real = 2.0",
        "gear_ratios : Real = 2.0",
        "efficiency : Real = 0.5",
        "dragCoefficient : Real = 0.5",
        "bladeCount : Real = 3.0",
        "numTeeth : Real = 3.0",
        "loopGain : Real = 3.0",
        "fanNoise : Real = 3.0",
        "levelDb : Real = 3.0",
        "dB : Real = 3.0",
        "pH : Real = 7.0",
        "waterPH : Real = 7.0",
        "'gear ratio' : Real = 7.0",
        "'gear-ratio' : Real = 7.0",
    ] {
        assert_eq!(of(fine), NONE, "{fine}");
    }
}

#[test]
fn an_inherited_value_under_a_longer_name() {
    let code = "renamed_inherited_attribute";
    let supply = |more: &str, attribute: &str| {
        told(
            &format!(
                "package P {{ part def Thing {{ attribute mass : Real = 1.0 [kg]; attribute size; }} part def Supply :> Thing;
                   part def PowerSupply :> Supply {{ {more} attribute {attribute}; }} }}"
            ),
            code,
        )
    };
    assert_eq!(
        supply("", "powerSupplyMass : Real = 2.0 [kg]"),
        ["warning P PowerSupply.powerSupplyMass: `PowerSupply` declares `powerSupplyMass` beside the inherited `Thing::mass` (same unit [kg]): the part now carries two values for one property."]
    );
    assert_eq!(
        supply("", "supply_size"),
        ["warning P PowerSupply.supply_size: `PowerSupply` declares `supply_size` beside the inherited `Thing::size` (same unit): the part now carries two values for one property."]
    );
    assert_eq!(supply("", "massOfSupply : Real = 2.0 [kg]"), NONE);
    assert_eq!(supply("", "massSupply : Real = 2.0 [kg]").len(), 1);
    assert_eq!(supply("", "thingMass : Real = 2.0 [kg]").len(), 1);
    assert_eq!(supply("", "powerSupplyMass : Real = 2.0 [g]"), NONE);
    assert_eq!(supply("", "fuelMass : Real = 2.0 [kg]"), NONE);
    assert_eq!(supply("", "Mass : Real = 2.0 [kg]"), NONE);
    assert_eq!(
        supply(
            "attribute :>> mass = 3.0 [kg];",
            "powerSupplyMass : Real = 2.0 [kg]"
        ),
        NONE
    );
}

#[test]
fn what_every_special_kind_says_again() {
    let code = "repeated_sibling_attribute";
    let model = |base: &str, a: &str, b: &str, more: &str| {
        told(
            &format!(
                "package P {{ part def Top {{ attribute weight; }} part def Fan :> Top {{ {base} }}
                   part def A :> Fan {{ {a} }} part def B :> Fan {{ {b} }} {more} }}"
            ),
            code,
        )
    };
    let speed = "attribute speed : Real = 1.0 [m];";
    assert_eq!(
        model("", speed, speed, ""),
        ["warning P Fan: 1 attribute(s) are declared separately in A, B specializations of `Fan` but not on `Fan`: `speed`."]
    );
    // In a special kind of a special kind.
    let found = model("", speed, "", &format!("part def C :> B {{ {speed} }}"));
    assert_eq!(found.len(), 1);
    assert!(found[0].contains("in A, C specializations"), "{found:?}");
    for (base, a, b) in [
        (speed, speed, speed),
        ("", speed, ""),
        ("", speed, "attribute speed : Real = 1.0 [s];"),
        ("", "attribute weight;", "attribute weight;"),
    ] {
        assert_eq!(model(base, a, b, ""), NONE, "{base} | {a} | {b}");
    }
    let many = |n: usize| -> String { (1..=n).map(|i| format!("attribute v{i}; ")).collect() };
    let found = model("", &many(10), &many(10), "");
    assert!(
        found[0].ends_with("`v10`, `v2`, `v3`, `v4`, `v5`, `v6`, `v7` (+2 more)."),
        "{found:?}"
    );
    assert!(model("", &many(8), &many(8), "")[0].ends_with("`v8`."));
}

#[test]
fn a_part_that_every_special_kind_has() {
    let code = "repeated_sibling_part";
    let model = |base: &str, kids: [&str; 3], more: &str| {
        let [a, b, c] = kids;
        told(
            &format!(
                "package P {{ part def M; part def N; part def Top {{ part t : N; }} part def Fan :> Top {{ {base} }}
                   part def A :> Fan {{ {a} }} part def B :> Fan {{ {b} }} part def C :> Fan {{ {c} }} {more} }}"
            ),
            code,
        )
    };
    let m = "part m : M;";
    assert_eq!(
        model("", [m, m, m], ""),
        ["warning P Fan: 1 part usage(s) are declared separately in every specialization of `Fan` (A, B, C) but not on `Fan`: `m: M`."]
    );
    assert_eq!(
        model("", [m, m, ""], ""),
        ["info P Fan: 1 part usage(s) are declared separately in several specializations of `Fan` (A, B) but not on `Fan`: `m: M`."]
    );
    let deeper = model("", [m, m, ""], "part def D :> C { part other : M; }");
    assert!(
        deeper[0].contains("in every specialization of `Fan` (A, B, D)"),
        "{deeper:?}"
    );
    for (base, kids) in [
        ("", [m, "", ""]),
        (m, [m, m, m]),
        ("", ["part n : N;", "part n : N;", ""]),
        ("", ["part f : Fan;", "part f : Fan;", ""]),
        ("", ["part f : Top;", "part f : Top;", ""]),
        ("", ["part f : C;", "part f : C;", ""]),
        ("", ["part :>> t : M;", "part :>> t : M;", ""]),
        ("", ["part s :> t : M;", "part s :> t : M;", ""]),
    ] {
        assert_eq!(model(base, kids, ""), NONE, "{base} | {kids:?}");
    }
}

#[test]
fn more_parts_of_the_same_kind_than_are_shown() {
    let of = |n: usize| {
        let defs: String = (1..=n).map(|i| format!("part def M{i}; ")).collect();
        let parts: String = (1..=n).map(|i| format!("part m{i} : M{i}; ")).collect();
        told(
            &format!("package P {{ {defs} part def Fan; part def A :> Fan {{ {parts} }} part def B :> Fan {{ {parts} }} }}"),
            "repeated_sibling_part",
        )
    };
    assert!(of(8)[0].ends_with("`m8: M8`."), "{:?}", of(8));
    assert!(of(10)[0].ends_with("`m7: M7` (+2 more)."), "{:?}", of(10));
}

#[test]
fn a_number_of_parts_as_a_value() {
    let code = "count_attribute_instead_of_multiplicity";
    let fan = |attribute: &str, part: &str| {
        told(&format!("package P {{ part def Blade; part def GearBox; part def Fan {{ attribute {attribute} = 3; part {part}; }} }}"), code)
    };
    assert_eq!(
        fan("bladeCount", "blade : Blade"),
        ["warning P Fan.bladeCount: `Fan` stores `bladeCount` as a number beside the single part usage `blade`: the model shows one `Blade` where the system has several."]
    );
    for wrong in [
        ("numberOfBlades", "b : Blade"),
        ("num_blades", "blades"),
        ("qtyGearBoxes", "box : GearBox"),
        ("numberOfSwitches", "switch"),
        ("numberOfBrushes", "brush"),
    ] {
        assert_eq!(fan(wrong.0, wrong.1).len(), 1, "{wrong:?}");
    }
    for fine in [
        ("bladeCount", "blade : Blade[3]"),
        ("bladeCount", "box : GearBox"),
        ("blade", "blade : Blade"),
        ("count", "blade : Blade"),
        ("countGlass", "glas"),
    ] {
        assert_eq!(fan(fine.0, fine.1), NONE, "{fine:?}");
    }
}

#[test]
fn parts_that_nothing_uses() {
    let code = "orphan_part_def";
    let model = |more: &str| {
        told(
            &format!("package P {{ part def A; part def B; {more} }}"),
            code,
        )
    };
    assert_eq!(
        model(""),
        ["info P A, B: 2 concrete part definitions are neither composed as a part usage nor specialized (only one top-level context root is expected): A, B."]
    );
    for fine in [
        "abstract part def C { part a : A; }",
        "package In { abstract part def C { part x { part a : A; } } }",
        "part a : A;",
        "abstract part def C :> A;",
    ] {
        assert_eq!(model(fine), NONE, "{fine}");
    }
}

#[test]
fn ports_that_nothing_connects() {
    let code = "unconnected_port";
    let model = |ports: &str, parts: &str, more: &str| {
        told(
            &format!("package P {{ port def Q; part def A {{ {ports} }} part def B {{ {parts} }} {more} }}"),
            code,
        )
    };
    let (port, two) = ("port q : Q;", "part a : A; part b : A;");
    assert_eq!(
        model(port, two, ""),
        ["info P A: 1 part(s) declare ports (A) but the model has 0 connections; diagrams will show disconnected boxes."]
    );
    assert_eq!(model("", two, ""), NONE);
    assert_eq!(model(port, "", ""), NONE);
    assert_eq!(model(port, &format!("{two} connect a.q to b.q;"), ""), NONE);
    let inner = format!("package In {{ part def C {{ {two} connect a.q to b.q; }} }}");
    assert_eq!(model(port, two, &inner), NONE);
    assert_eq!(
        model(
            port,
            two,
            &format!("part c {{ {two} connect a.q to b.q; }}")
        ),
        NONE
    );
}

#[test]
fn states_that_are_wrong_on_their_own() {
    let all = |more: &str| {
        let model = format!(
            "package P {{ package In {{ item def Go; item def Stop; state def S {{
               entry; then off; state off; state on; {more} }} }} }}"
        );
        let codes = ["unreachable_state", "dead_end_state", "overlapping_guards"];
        codes.map(|code| told(&model, code)).concat()
    };
    let go = "transition first off accept Go then on;";
    let stop = "transition first on accept Stop then off;";
    assert_eq!(all(&format!("{go} {stop}")), NONE);
    assert_eq!(
        all(go),
        ["info In S.on: State `on` of `S` has no transition to another state (once entered, the machine stays there)."]
    );
    assert_eq!(
        all(&format!("{go} {stop} state lost; transition first lost accept Go then off;")),
        ["warning In S.lost: State `lost` of `S` is not reachable from the initial state `off` by any transition."]
    );
    let to_itself = all(&format!("{go} transition first on accept Stop then on;"));
    assert!(
        to_itself.len() == 1 && to_itself[0].starts_with("info In S.on: State"),
        "{to_itself:?}"
    );
    assert_eq!(
        all(&format!("{go} {stop} transition first off accept Go if x > 1 then off;")),
        ["info In S.off: 2 transitions leave `off` on `Go` and may be enabled together: (no guard) -> on; `x > 1` -> off."]
    );
}

#[test]
fn values_that_come_from_the_library() {
    let code = "inherited_std_default";
    let model = |more: &str| {
        told(
            &format!(
                "package SysmlStdPower {{
                   part def Cell {{ attribute voltage : Real = 3.7 [V]; attribute cells : Integer = 1; attribute label = \"x\"; }}
                   part def Pack :> Cell {{ attribute :>> cells = 4; attribute charge : Real; }}
                   item def Load {{ attribute mass : Real = 1.0 [kg]; }}
                   port def Plug {{ attribute current : Real = 2.0 [A]; }}
                   interface def Wire {{ attribute length : Real = 3.0 [m]; }}
                 }}
                 package P {{ package In {{ {more} }} }}"
            ),
            code,
        )
    };
    assert_eq!(
        model("part def Mine :> Pack;"),
        ["info In Mine: `Mine` inherits 2 numeric sysml-std library default(s) it does not redefine: cells = 4 (from Pack); voltage = 3.7 [V] (from Cell)."]
    );
    assert!(
        model("part def Mine :> Pack { attribute :>> voltage = 4.0 [V]; }")[0]
            .ends_with("redefine: cells = 4 (from Pack).")
    );
    assert_eq!(model("item def Mine :> Load;").len(), 1);
    assert_eq!(model("port def Mine :> Plug;").len(), 1);
    assert_eq!(model("interface def Mine :> Wire;").len(), 1);
    assert_eq!(model("abstract part def Mine :> Pack;"), NONE);
    assert_eq!(model("part def Mine;"), NONE);
}

#[test]
fn parts_without_a_word_on_what_they_are() {
    let code = "missing_doc";
    let model = "package P { part def A; part def B { doc /* A box. */ } package In { part def C; part def D; } }";
    assert_eq!(
        told(model, code),
        [
            "info In C, D: 2 part definition(s) have no doc comment: C, D.",
            "info P A: 1 part definition(s) have no doc comment: A."
        ]
    );
    let many = |n: usize| {
        let parts: String = (1..=n).map(|i| format!("part def X{i}; ")).collect();
        told(&format!("package P {{ {parts} }}"), code).concat()
    };
    assert!(many(10).ends_with("X9, X10."), "{}", many(10));
    assert!(many(12).ends_with("X9, X10 (+2 more)."), "{}", many(12));
}

/// Everything that the report counts, each another number of times.
#[test]
fn the_report_as_a_whole() {
    let model = "package P {
        item def Go;
        abstract port def Q { in item g : Go; }
        port def R :> Q;
        abstract interface def Wire { attribute old : Real = 1.0 [m]; }
        interface def Cable :> Wire { attribute :>> old = 2.0 [m]; end a : R; end b : ~R; }
        part def Base { doc /* All. */ attribute mass : Real = 1.0 [kg]; part inner : Leaf; }
        part def Leaf;
        package In {
            abstract part def Box { part a : Leaf; part b : Leaf; }
            part def Small :> Base { attribute :>> mass = 2.0 [kg]; part :>> inner : Leaf; }
            part def Large :> Base, Box { attribute power : Real = 3.0; }
            variation part def Choice :> Base { variant part s : Small; }
        }
        state def S { entry; then off; state off; }
    }";
    let report = lint(model);
    let text = render_lint_markdown(&report);
    let head: Vec<&str> = text.lines().take(7).collect();
    assert_eq!(
        head,
        [
            "# Architecture Lint Report — `m`",
            "",
            "- **Status:** CLEAN (0 warnings)",
            "- **Hierarchy Metrics:** 6 parts (3 abstract bases, 6 specializations, 3 redefinitions, 1 variations, 0 allocations), reuse ratio 60.0%",
            "- **Readability:** 6 model part defs, 17% documented, composition depth 2, widest `Box` (2 usages), 50% of part usages on abstract bases",
            "- **Findings:** 0 error(s), 0 warning(s), 3 info(s), 0 definition(s) inheriting sysml-std library defaults, 1 state-machine review item(s), 0 coherence advisory(s)",
            "",
        ]
    );
    assert!(text.contains("| --- | --- | --- | --- | --- | --- |\n| info | `missing_physical_unit` | `In` | `Large.power` | Numeric attribute"), "{text}");
    let s = &report.summary;
    assert_eq!(
        (
            s.total_packages,
            s.total_interfaces,
            s.classified_interfaces
        ),
        (2, 2, 1)
    );
}

#[test]
fn a_report_says_how_bad_it_is() {
    let text = |model: &str| render_lint_markdown(&lint(model));
    let none = text("package P { }");
    assert!(
        none.ends_with("No architectural smells detected.\n"),
        "{none}"
    );
    assert!(none.contains("reuse ratio 100.0%"), "{none}");
    assert!(
        !none.contains("**Readability:**") && !none.contains("**TBDs"),
        "{none}"
    );

    let blade = "part def Blade; part def Fan { attribute bladeCount = 3; part blade : Blade; part hub : Blade; allocate blade to hub; }";
    let smells = text(&format!("package P {{ {blade} requirement def R {{ attribute a : Real = 1.0 [W]; require constraint {{ a <= a }} }} }}"));
    assert!(smells.contains("- **Status:** SMELLS DETECTED"), "{smells}");
    assert!(
        smells.contains("0 error(s), 1 warning(s), 1 info(s)"),
        "{smells}"
    );
    assert!(smells.contains("1 coherence advisory(s)"), "{smells}");
    assert!(smells.contains("1 allocations"), "{smells}");

    let open = text(
        "package P { part def A { @TbdMetadata::TBD { category = \"value\"; reason = \"r\"; } } }",
    );
    assert!(
        open.contains("- **TBDs (info):** 1 open escape hatch(es)"),
        "{open}"
    );

    let task = "attribute :>> period = 10 [ms]; attribute :>> wcet = 20 [ms];";
    let late = lint(&format!(
        "package P {{ part def Task :> SwTask {{ {task} }} }}"
    ));
    let late_text = render_lint_markdown(&late);
    assert!(
        !late.clean && late_text.contains("- **Status:** RULE VIOLATIONS"),
        "{late_text}"
    );
    assert!(
        late_text.contains("| error | `E003` | `P` | `Task` |"),
        "{late_text}"
    );
}

/// The report also fails for a model that was read in spite of such a name.
#[test]
fn a_name_that_can_mean_two_things() {
    let text = "package P { package A { part def X; } package B { part def X; }
        package C { private import P::A::*; private import P::B::*; part def Y { part x : X; } } }";
    let report = lint_model("m", &sysml_lift::lift_sysml_source("m.sysml", text).model);
    let found = report.findings.iter().find(|f| f.code == "ambiguous_name");
    assert_eq!(found.expect("it is told").element, "X");
    assert!(
        !report.clean && report.summary.error_count == 1,
        "{report:#?}"
    );
}

/// What to do about a finding of `code`.
fn advice(sysml: &str, code: &str) -> String {
    let mut found = lint(sysml).findings.into_iter().filter(|f| f.code == code);
    found.next().expect("it is told").suggestion
}

#[test]
fn what_to_do_about_it() {
    let link = "port def Q; interface def I { end a : Q; end b : ~Q; }";
    let plain =
        "part def L { port q : Q; } part def A { part a : L; part b : L; connect a.q to b.q; }";
    let three = "attribute x; attribute y; attribute z;";
    let both = "part coldFan : M;";
    let kinds = |c: &str| {
        format!("part def M; part def Fan; part def A :> Fan {{ {both} }} part def B :> Fan {{ {both} }} part def C :> Fan {{ {c} }}")
    };
    for (code, model, words) in [
        (
            "duplicate_part_shape",
            format!("part def L {{ {three} }} part def R {{ {three} }}"),
            "holding (attr:x, attr:y, attr:z)",
        ),
        (
            "unclassified_interfaces",
            format!("{link} interface def J; interface def K;"),
            "Keep the interfaces and classify them",
        ),
        (
            "untyped_connections",
            format!("{link} {plain}"),
            "Type every arrow",
        ),
        (
            "flat_god_assembly",
            format!("part def L; part def A {{ {} }}", leaves(11)),
            "Group cohesive components",
        ),
        (
            "missing_physical_unit",
            "part def A { attribute x : Real = 1.0; }".into(),
            "Add `unit = ",
        ),
        (
            "repeated_sibling_part",
            kinds(both),
            "`#[sysml::part] pub cold_fan: M`",
        ),
        ("repeated_sibling_part", kinds(""), "Check the source"),
    ] {
        let told = advice(&format!("package P {{ {model} }}"), code);
        assert!(told.contains(words), "{code}: {told}");
    }
}

#[test]
fn a_connection_by_its_name_or_still_open() {
    let code = "untyped_connections";
    let model = |link: &str| {
        let cable = "interface def Cable { end a : Q; end b : ~Q; }";
        told(&format!("package P {{ port def Q; {cable} part def L {{ port q : Q; }} part def A {{ part a : L; part b : L; {link} }} }}"), code)
    };
    assert!(model("connection power connect a.q to b.q;")[0].contains("type (power) while"));
    let open = |kind: &str| {
        format!("connect a.q to b.q {{ @TbdMetadata::TBD {{ category = \"{kind}\"; reason = \"r\"; }} }}")
    };
    assert_eq!(model(&open("channel")), NONE);
    assert_eq!(model(&open("value")).len(), 1);
}

#[test]
fn a_flow_is_a_connection_too() {
    let model = |flow: &str| {
        let parts = "part a : A; part b : A;";
        told(
            &format!(
                "package P {{ port def Q {{ out item d; }} part def A {{ port q : Q; }} {} }}",
                flow.replace("PARTS", parts)
            ),
            "unconnected_port",
        )
    };
    assert_eq!(model("part def B { PARTS }").len(), 1);
    assert_eq!(model("part def B { PARTS flow a.q.d to b.q.d; }"), NONE);
    assert_eq!(
        model("part def B { PARTS } part c { PARTS flow a.q.d to b.q.d; }"),
        NONE
    );
}

#[test]
fn a_base_from_the_library_is_not_to_be_changed() {
    let twice = "part m : M; attribute v;";
    let model = format!("package SysmlStdParts {{ part def Fan; }} package P {{ part def M; part def A :> Fan {{ {twice} }} part def B :> Fan {{ {twice} }} }}");
    assert_eq!(told(&model, "repeated_sibling_part"), NONE);
    assert_eq!(told(&model, "repeated_sibling_attribute"), NONE);
}

#[test]
fn a_start_that_is_no_state_says_nothing_about_the_others() {
    let text = "package P { state def S { entry; then gone; state off; state on; } }";
    let report = lint_model("m", &sysml_lift::lift_sysml_source("m.sysml", text).model);
    assert!(
        report
            .findings
            .iter()
            .all(|f| f.code != "unreachable_state"),
        "{report:#?}"
    );
}

const LIMIT: &str = "requirement def <'R-1'> Limit { attribute x : Real = 1.0 [W]; attribute most : Real = 2.0 [W]; require constraint { x <= most } }";

/// A requirement whose `satisfy` says nothing of the design, wherever that stands.
#[test]
fn a_satisfy_without_a_value() {
    for place in [
        "part def A { satisfy Limit; }",
        "part a { satisfy Limit; }",
        "part a { part b { satisfy Limit; } }",
        "part a { snapshot now { part b { satisfy Limit; } } }",
        "part a; satisfy Limit by a;",
        "part a; requirement lim : Limit; satisfy lim by a;",
        "part a; requirement both { requirement lim : Limit; satisfy lim by a; }",
        "part a { requirement lim : Limit; satisfy lim; }",
        "package In { part def A { satisfy Limit; } }",
        "package In { requirement lim : Limit; } package Other { part def A { satisfy lim; } }",
    ] {
        let model = format!("package P {{ {LIMIT} {place} }}");
        let found = told(&model, "paper_satisfy");
        assert!(
            found.len() == 1 && found[0].starts_with("info P Limit:"),
            "{place}: {found:?}"
        );
    }
    let inner = format!("package P {{ package In {{ {LIMIT} part def A {{ satisfy Limit; }} }} }}");
    assert_eq!(told(&inner, "paper_satisfy").len(), 1);
    for fine in [
        "part def A;",
        "part def A { attribute w : Real = 1.0 [W]; satisfy Limit { :>> x = w; } }",
        "part def A { satisfy Limit; } verification def V { objective { verify Limit; } }",
    ] {
        let model = format!("package P {{ {LIMIT} {fine} }}");
        assert_eq!(told(&model, "paper_satisfy"), NONE, "{fine}");
    }
}

#[test]
fn actions_and_calculations_that_nothing_uses() {
    let action = "unperformed_action";
    let model = |more: &str| {
        told(
            &format!("package P {{ package In {{ action def Boil; }} {more} }}"),
            action,
        )
    };
    assert_eq!(
        model(""),
        ["info In Boil: `action def Boil` is never performed by any part or state machine."]
    );
    for used in [
        "part def A { perform action b : Boil; }",
        "part a { perform action b : Boil; }",
        "part a { part b { perform action b : Boil; } }",
        "part a { snapshot now { perform action b : Boil; } }",
        "part a { snapshot now { part b { perform action b : Boil; } } }",
        "abstract action def All { action b : Boil; }",
        "state def S { state off { entry Boil; } }",
        "package Other { part def A { perform action b : Boil; } }",
    ] {
        assert_eq!(model(used), NONE, "{used}");
    }
    let calc = "calc def heat { in t : Real; return : Real; t }";
    let model = |more: &str| {
        told(
            &format!("package P {{ package In {{ {calc} }} {more} }}"),
            "unused_calc",
        )
    };
    assert_eq!(model("").len(), 1);
    assert_eq!(
        model("part def A { attribute x : Real = heat(2.0); }"),
        NONE
    );
}

/// The products of a product line are all roots.
#[test]
fn several_products_are_no_orphans() {
    let text = "package P { part def A; part def B; }";
    let mut model = sysml_lift::lift_sysml_source("m.sysml", text).model;
    let orphans = |model: &sysml_ir::Model| {
        let report = lint_model("m", model);
        report
            .findings
            .iter()
            .filter(|f| f.code == "orphan_part_def")
            .count()
    };
    assert_eq!(orphans(&model), 1);
    for member in &mut model.packages[0].members {
        if let sysml_ir::PackageMember::PartDef(p) = member {
            p.pl = Some(sysml_ir::PlMark::new(sysml_ir::PlRole::Product));
        }
    }
    assert_eq!(orphans(&model), 0);
}

#[test]
fn what_the_summary_counts() {
    let wires = "abstract interface def W; interface def A :> W; interface def B :> W;";
    let library = "package SysmlStdX { part def Cell { attribute u : Real = 1.0 [V]; } }";
    let report = lint(&format!("{library} package P {{ {wires} part def L; part def C :> Cell {{ part a : L; }} part def D {{ part a : L; }} }}"));
    let s = &report.summary;
    assert_eq!(
        (
            s.total_interfaces,
            s.classified_interfaces,
            s.inherited_std_default_count
        ),
        (3, 2, 1)
    );
    // The first of the widest.
    assert_eq!(
        (
            s.readability.max_fanout,
            s.readability.max_fanout_part.as_str()
        ),
        (1, "C")
    );
}
