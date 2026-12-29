//! State machines and actions keep everything they say from SysML to the model and back.

mod common;

use sysml_emit::emit_model;
use sysml_ir::{ActionList, PackageMember};
use sysml_lift::{
    compare_sysml_roundtrip, generate_rust_dsl_with_drops, lift_sysml_units, CodegenOptions,
    RoundTripDiff, RustDropped,
};

/// Written as the emitter writes, so that the whole text can be compared.
const BEHAVIOR: &str = include_str!("canonical/oven.sysml");

fn compare(a: &str, b: &str) -> RoundTripDiff {
    let unit = |text: &str| [("oven.sysml".to_string(), text.to_string())];
    compare_sysml_roundtrip(&unit(a), &unit(b))
}

#[test]
fn behavior_is_written_back_as_it_was_read() {
    let lifted = lift_sysml_units(&[("oven.sysml".into(), BEHAVIOR.into())]);
    assert!(lifted.unsupported.is_empty(), "{:#?}", lifted.unsupported);
    assert_eq!(emit_model(&lifted.model), BEHAVIOR);
    assert!(compare(BEHAVIOR, BEHAVIOR).fidelity_ok);
}

/// Actions in an order, in no order, and both.
#[test]
fn the_order_of_actions_is_kept() {
    for body in [
        "first start; then action a; action b; then action c; then done;",
        "action a; then action b;",
        "action z; first start; then action b; then done;",
        "first start; then action a[2] : S; then done;",
        "action z { first start; then action b; then done; } first start; then action b; then done;",
        "action a; action b : S { in x = 1; }",
        "action a { first start; then action b; then done; }",
    ] {
        let text =
            format!("package P {{ action def S {{ in x : Real; }} action def A {{ {body} }} }}");
        let model = lift_sysml_units(&[("m.sysml".into(), text)]).model;
        let again: Vec<_> = emit_model(&model)
            .split_whitespace()
            .map(String::from)
            .collect();
        let again = again.join(" ");
        assert!(again.contains(body), "{body} is not in\n{again}");
    }
}

/// What a transition does can be a name alone. With a name of its own, a type or an argument it is an action.
#[test]
fn an_effect_keeps_everything_beside_its_reference() {
    for (effect, written) in [
        ("halt", "halt"),
        ("action ::> halt", "halt"),
        ("action stop", "action stop"),
        ("action stop : Stop", "action stop : Stop"),
        ("action stop ::> halt", "action stop ::> halt"),
        ("action stop : Stop ::> halt", "action stop : Stop ::> halt"),
        (
            "action stop ::> halt { in x = 1; }",
            "action stop ::> halt { in x = 1; }",
        ),
        ("action ::> halt { in x = 1; }", "halt { in x = 1; }"),
        ("action ::> halt[2]", "halt[2]"),
    ] {
        let text = format!(
            "package P {{ action def Stop {{ in x : Real; }} part def Q {{ perform action halt : Stop; }}
             state def S {{ state a; state b; transition t first a do {effect} then b; }} }}"
        );
        let model = lift_sysml_units(&[("m.sysml".into(), text)]).model;
        let again = emit_model(&model);
        let again = again.split_whitespace().collect::<Vec<_>>().join(" ");
        let whole = format!("transition t first a do {written} then b;");
        assert!(again.contains(&whole), "{whole} is not in\n{again}");
    }
}

/// An action that is one call stays a function that can run.
#[test]
fn one_call_is_a_function() {
    let (rust, dropped) = to_rust(
        "package P { part def Oven { attribute power : Real = 1.0; }
        action def Heat { inout oven : Oven; assign oven.power := 2.0; }
        action def Start { inout oven : Oven; action heat : Heat { inout oven = oven; } } }",
    );
    assert!(dropped.is_empty(), "{dropped:?}");
    assert!(rust.contains("pub fn start(oven: &mut Oven)"), "{rust}");
}

/// What a comparison of two models must not overlook.
/// The names of transitions and the steps of a plain list of actions: what a comparison of two texts
/// does not miss, when reading loses it both times.
#[test]
fn names_and_plain_steps_are_read() {
    let text = "package P {
    state def Mode { state A; state B; transition go first A then B; }
    part def Lamp { perform action glow : On :>> old { in x = 1; } perform a.b { in y = 2; } perform action blink { first start; then action on : On; action off; then done; } }
}";
    let model = lift_sysml_units(&[("m.sysml".into(), text.into())]).model;
    let again = emit_model(&model);
    for line in [
        "transition go",
        "first start;",
        "then action on : On;",
        " action off;",
        "then done;",
        "glow : On :>> old {",
        "in x = 1;",
        "perform a.b {",
    ] {
        assert!(again.contains(line), "{line} is not in\n{again}");
    }
    assert!(!again.contains("then action off"), "{again}");
    // A list of actions is known as such, whatever else there is makes it a body.
    let blink = |text: &str| {
        let model = lift_sysml_units(&[("m.sysml".into(), text.into())]).model;
        let Some(PackageMember::PartDef(lamp)) = model.packages[0].members.last() else {
            panic!("no Lamp");
        };
        lamp.performs.last().unwrap().detail.clone().unwrap()
    };
    let plain = blink(&text.replace("blink {", "blink { doc /* why */ /* and how */"));
    let list = ActionList::steps(&plain.body).unwrap();
    assert!(list.has_start && list.steps.len() == 2 && list.has_done);
    assert_eq!(plain.doc.as_deref(), Some("why\nand how"));
    for other in [
        "assign x := 1;",
        "first other;",
        "action b { in x = 1; }",
        "action b = c;",
        "first on then off;",
        "first on then done;",
        "then off;",
    ] {
        let full = blink(&text.replace(
            "blink {",
            &format!("blink {{ doc /* why */ /* and how */ {other}"),
        ));
        assert_eq!(full.body.len(), 5, "{other}");
        assert_eq!(ActionList::steps(&full.body), None, "{other}");
        assert_eq!(full.doc.as_deref(), Some("why\nand how"));
    }
    let without_end = text.replace(" then done;", "");
    let model = lift_sysml_units(&[("m.sysml".into(), without_end)]).model;
    assert!(!emit_model(&model).contains("done"));
    let (_, dropped) = to_rust(text);
    assert!(dropped.is_empty(), "{dropped:?}");
}

/// Each line is written back as it stands.
#[test]
fn rare_steps_are_read() {
    let text = "\
package P {
    action def Go {
        inout x : Real;
        then merge again;
        then if x > 2.0 {
            assign x := 1.0;
        } else {
            if x > 1.0 {
                assign x := 0.0;
            }
        }
        attribute y : Real = 1.0;
        else again;
    }

    action def Nest {
        action outer {
            action inner;
        }
    }

    state def Mode {
        entry action twice[2] : Go;
        state a {
            @TbdMetadata::TBD {
                category = \"value\";
                reason = \"how long?\";
                resolveBy = \"detailed\";
            }
        }
        state b;
        transition first a then b {
            @TbdMetadata::TBD {
                category = \"value\";
                reason = \"when?\";
                resolveBy = \"detailed\";
            }
        }
        transition first b accept Real do action : Go then a;
    }
}
";
    let read = |text: &str| {
        let report = lift_sysml_units(&[("m.sysml".into(), text.into())]);
        let lost: Vec<String> = report.unsupported.iter().map(|u| u.kind.clone()).collect();
        (emit_model(&report.model), lost)
    };
    let (again, lost) = read(text);
    for line in text.lines() {
        assert!(again.contains(line.trim()), "{line} is not in\n{again}");
    }
    assert_eq!(lost, [""; 0]);
    // `else if` is an `if` in the `else`.
    let written_out = "else {\n            if x > 1.0 {\n                assign x := 0.0;\n            }\n        }";
    assert!(text.contains(written_out));
    let short = text.replace(written_out, "else if x > 1.0 { assign x := 0.0; }");
    assert_eq!(read(&short).0, again);
    let twice = "then action twice[2] : Go;";
    let (again, lost) =
        read(&text.replace("then merge again;", &format!("then merge again; {twice}")));
    assert!(
        again.contains(twice) && lost.is_empty(),
        "{lost:?}\n{again}"
    );
    // What has no place in the model is reported.
    for (rare, name) in [
        ("attribute z : Real { doc /* why */ }", "usage:Attribute"),
        ("transition first again then again;", "usage:Transition"),
        ("transition then again;", "usage:Transition"),
    ] {
        let (_, lost) =
            read(&text.replace("then merge again;", &format!("then merge again; {rare}")));
        assert_eq!(lost, [name], "{rare}");
    }
}

#[test]
fn a_changed_behavior_is_seen() {
    for (from, to) in [
        ("after 1.5 [s]", "after 2.5 [s]"),
        ("lit parallel {", "lit {"),
        ("entry Beep;", ""),
        ("if d.angle > 0.1 ", ""),
        ("then off;", "then on;"),
        ("oven.power - 0.1", "oven.power - 0.2"),
    ] {
        let changed = BEHAVIOR.replacen(from, to, 1);
        assert_ne!(changed, BEHAVIOR, "{from}");
        let diff = compare(BEHAVIOR, &changed);
        assert!(!diff.fidelity_ok, "{from} -> {to} went unnoticed");
    }
}

/// Everything here has a Rust form that runs.
const RUNS: &str = "\
package Oven {
    private import ScalarValues::*;
    private import SI::*;

    item def Start {
        attribute level : Real;
    }

    item def Beep {
        attribute volume : Real;
    }

    part def Oven {
        attribute temperature : Real default 20.0;
        attribute power : Real default 0.0;
        attribute starts : Integer default 0;
        attribute warmUp : ISQ::DurationValue default 1.5 [s];
        exhibit state baking : Baking;
        exhibit state light {
            entry;
            then off;
            state off;
            state on;
            transition first off accept Start if payload.level > 0 then on;
            transition first on accept after 30 [s] then off;
        }
    }

    calc def limited {
        in x : Real;
        in highest : Real;
        return result : Real = if x > highest ? highest else x;
    }

    action def Regulate {
        inout oven : Oven;
        in level : Real;
        attribute full = limited(level, 1.0);
        then if oven.temperature < 200 and not (level == 0) {
            assign oven.power := full;
        } else {
            assign oven.power := RealFunctions::max(full * 0.1, 0.01);
        }
    }

    action def Extend {
        inout oven : Oven;
        in more : ISQ::DurationValue default 30.0 [s] {
            doc /* How much longer. */
        }
        assign oven.warmUp := oven.warmUp + more;
    }

    action def Coast {
        inout oven : Oven;
        in time : ISQ::DurationValue;
        attribute lost = time * 0.5;
        attribute left = oven.temperature - lost;
        then assign oven.temperature := left;
    }

    action def SwitchOff {
        inout oven : Oven;
        assign oven.power := 0;
        then assign oven.starts := oven.starts + 1;
    }

    action def Preheat {
        inout oven : Oven;
        in extra : Real;
        assign oven.warmUp := oven.warmUp + 0.5 [s] - (extra * 2.0) [s];
        then if oven.warmUp > 3.0 [s] {
            assign oven.warmUp := 3.0 [s];
        }
        then assign oven.warmUp := oven.warmUp * 2.0;
        then assign oven.warmUp := (oven.warmUp + 0.5 [s]) / (extra + 1.0);
        then assign oven.warmUp := oven.warmUp * oven.starts;
    }

    action def Finish {
        inout oven : Oven;
        inout speaker : Occurrences::Occurrence;
        for i in 1 .. 3 {
            send new Beep(volume = i * 0.5) to speaker;
        }
        then while oven.temperature > 100.0 {
            assign oven.temperature := oven.temperature - 30.0;
        }
        then action switchOff : SwitchOff {
            inout oven = Finish::oven;
        }
        then action switchOff2 : SwitchOff {
            inout oven = Finish::oven;
        }
    }

    state def Baking {
        ref part target : Oven;
        entry;
        then idle;
        state idle {
            entry action switchOff : SwitchOff {
                inout oven = target;
            }
        }
        state warmUp;
        state hot {
            do action regulate : Regulate {
                inout oven = target;
                in level = 1.0;
            }
        }
        transition first idle accept s : Start if RealFunctions::abs(s.level) > 0.0 do action regulate : Regulate {
            inout oven = target;
            in level = s.level;
        } then warmUp;
        transition first warmUp accept after target.warmUp then hot;
        transition first hot accept when target.temperature >= 250.0 then idle;
        transition first hot accept after 60.0 [s] then idle;
    }
}
";

fn to_rust(text: &str) -> (String, Vec<RustDropped>) {
    let lifted = lift_sysml_units(&[("oven.sysml".into(), text.into())]);
    assert!(lifted.unsupported.is_empty(), "{:#?}", lifted.unsupported);
    let options = CodegenOptions {
        emit_model_fn: true,
        emit_main_emitter: true,
    };
    generate_rust_dsl_with_drops(&lifted.model, &options)
}

#[test]
fn behavior_becomes_rust_and_comes_back() {
    let (rust, dropped) = to_rust(RUNS);
    assert!(dropped.is_empty(), "{dropped:#?}");
    for line in [
        "pub fn finish(oven: &mut Oven, speaker: &mut (impl Receives<Beep> + ?Sized)) {",
        "for i in 1..=3 {",
        "/// How much longer.",
        "guard = event.level.abs() > 0.0",
        "#[sysml::attr(ty = \"ISQ::DurationValue\")]\n        time: f64,",
        "speaker.send(Beep { volume: i as f64 * 0.5 });",
        "let full = crate::oven::limited(level, 1.0);",
        r#"oven.warm_up = oven.warm_up + Quantity::new(0.5, "s") - Quantity::new(extra * 2.0, "s");"#,
        r#"if oven.warm_up > Quantity::new(3.0, "s") {"#,
        "oven.warm_up = oven.warm_up * 2.0;",
        r#"oven.warm_up = (oven.warm_up + Quantity::new(0.5, "s")) / (extra + 1.0);"#,
        "oven.warm_up = oven.warm_up * oven.starts as f64;",
        "#[sysml::entry(crate::oven::switch_off(subject))]",
        "#[sysml::transition(after = subject.warm_up, to = Hot)]",
    ] {
        assert!(rust.contains(line), "{line}\nis not in\n{rust}");
    }
    let back = common::run_generated("behavior-roundtrip", &rust);
    let diff = compare(RUNS, &back);
    let lost: Vec<_> = (diff.categories.iter())
        .filter(|c| !c.missing.is_empty() || !c.extra.is_empty())
        .collect();
    assert!(diff.fidelity_ok, "{lost:#?}\n{back}\n{rust}");
}

/// What Rust cannot run is declared, and reported with the reason.
#[test]
fn behavior_without_a_rust_form_is_reported() {
    let (rust, dropped) = to_rust(BEHAVIOR);
    let machine = dropped.iter().find(|d| d.kind == "state_machine").unwrap();
    assert!(machine.reason.is_some(), "{dropped:#?}");
    assert!(
        dropped.iter().any(|d| d.kind == "action_steps"),
        "{dropped:#?}"
    );
    assert!(rust.contains("unsupported in Rust DSL"), "{rust}");
    // The rest still compiles.
    common::run_generated("behavior-declared", &rust);
}

#[test]
fn the_name_of_a_satisfy_is_kept() {
    let text = "package P { requirement def R; satisfy requirement a : R by x;
        part def Q { satisfy requirement b : R; } requirement whole { satisfy requirement c : R; } }";
    let again = emit_model(&lift_sysml_units(&[("m.sysml".into(), text.into())]).model);
    for name in ["a", "b", "c"] {
        assert!(
            again.contains(&format!("satisfy requirement {name} : R")),
            "{name}: {again}"
        );
    }
    let (_, dropped) = to_rust(text);
    assert!(dropped.is_empty(), "{dropped:?}");
}

/// `Ring` is called by a state machine and its two parts have no order: no function, but a type that
/// has both.
#[test]
fn an_action_that_is_called_keeps_its_parts() {
    let text = "package P {
    action def Hum;
    action def Ring { action low : Hum; action high : Hum; }
    state def Bell {
        entry; then off;
        state off;
        state on { do action ring : Ring; }
        transition first off accept after 1.0 [s] then on;
    }
}";
    let (rust, _) = to_rust(text);
    for part in ["low", "high"] {
        let line = format!("#[sysml::subaction(name = \"{part}\", action = Hum)]");
        assert!(rust.contains(&line), "{line} is not in\n{rust}");
    }
}

/// The second use of an action in a state has a number, which Rust gives it by itself.
#[test]
fn one_action_on_entry_and_exit_has_a_rust_form() {
    let machine = |exit: &str| {
        format!(
            "package P {{
    part def Valve {{ attribute shut : Boolean; }}
    action def Close {{ inout valve : Valve; assign valve.shut := true; }}
    state def Flow {{
        ref part target : Valve;
        entry; then off;
        state off {{
            entry action close : Close {{ inout valve = target; }}
            exit action {exit} : Close {{ inout valve = target; }}
        }}
        state on;
        transition first off accept after 1.0 [s] then on;
    }}
}}"
        )
    };
    // `close` twice is not valid, but older versions wrote it.
    for exit in ["close2", "close"] {
        let (rust, dropped) = to_rust(&machine(exit));
        assert!(dropped.is_empty(), "{dropped:#?}");
        let call = "#[sysml::exit(crate::p::close(subject))]";
        assert!(rust.contains(call), "{rust}");
    }
    let (_, dropped) = to_rust(&machine("shutAgain"));
    assert!(
        !dropped.is_empty(),
        "a name that Rust cannot keep is reported"
    );
}

/// Another tool may write a law on plain numbers. Rust has it on the part, by whose values it goes.
#[test]
fn a_law_on_numbers_becomes_one_on_the_part() {
    let (rust, dropped) = to_rust(
        "package P {
    part def Tank {
        attribute level : Real = 1.0;
        attribute inflow : Real = 0.5;
        attribute area : Real = 2.0;
    }
    calc def Rising {
        @RateOf { feature = \"Tank::level\"; }
        in inflow : Real;
        in area : Real;
        return result : Real = inflow / area;
    }
    metadata def RateOf { attribute feature : String; }
}",
    );
    assert!(dropped.is_empty(), "{dropped:#?}");
    assert!(rust.contains("(rate_of = Tank::level)"), "{rust}");
    assert!(rust.contains("tank: &Tank"), "{rust}");
    assert!(rust.contains("tank.inflow / tank.area"), "{rust}");
}
