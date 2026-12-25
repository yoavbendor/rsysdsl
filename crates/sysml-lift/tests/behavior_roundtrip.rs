//! State machines and actions keep everything they say from SysML to the model and back.

mod common;

use sysml_emit::emit_model;
use sysml_ir::PackageMember;
use sysml_lift::{
    compare_sysml_roundtrip, generate_rust_dsl_with_drops, lift_sysml_units, CodegenOptions,
    RoundTripDiff, RustDropped,
};

/// Written as the emitter writes, so that the whole text can be compared.
const BEHAVIOR: &str = "\
package Oven {
    private import ScalarValues::*;
    private import SI::*;
    private import ISQ::*;

    item def DoorOpened {
        attribute angle : Real;
    }

    part def Oven {
        attribute temperature : Real default 20.0;
        attribute power : Real default 0.0;
    }

    action def Heat {
        inout oven : Oven;
        attribute step : Real = 0.5;
        then assign oven.power := 1.0 - step;
        then if oven.temperature > 200.0 {
            assign oven.power := 0.0;
            then send DoorOpened() to oven;
        } else {
            action more : Heat {
                inout oven = oven;
            }
        }
        then while oven.power > 0.0 {
            assign oven.power := oven.power - 0.1;
        } until oven.temperature > 250.0;
        then for i in 1 .. 3 {
            accept after 1.0 [s];
        }
        then accept d : DoorOpened;
    }

    action def Prepare {
        first start;
        then fork both;
        then heat;
        then light;
        action heat : Heat;
        action light;
        first heat then sync;
        join sync;
        then decide warm;
        if oven.temperature > 100.0 then done;
        else heat;
    }

    action def Beep;

    state def Baking {
        entry action {
            assign oven.power := 0.0;
        }
        then idle;
        state idle;
        state heating {
            entry Beep;
            do action heat : Heat;
            exit action {
                assign oven.power := 0.0;
                then action beep : Beep;
            }
        }
        state lit parallel {
            state lamp {
                entry;
                then off;
                state off;
                state on;
            }
            state fan;
        }
        transition first idle accept after 1.5 [s] then heating;
        transition first heating accept when oven.temperature > 220.0 if oven.power > 0.0 do Beep then idle;
        transition first heating accept at tEnd then idle;
        transition first heating accept d : DoorOpened if d.angle > 0.1 do action beep : Beep then idle;
        transition first lit accept DoorOpened do action {
            assign oven.power := 0.0;
        } then idle;
    }
}
";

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
    // A list of actions is kept as such, anything else as a body.
    let blink = |text: &str| {
        let model = lift_sysml_units(&[("m.sysml".into(), text.into())]).model;
        let Some(PackageMember::PartDef(lamp)) = model.packages[0].members.last() else {
            panic!("no Lamp");
        };
        lamp.performs.last().unwrap().detail.clone().unwrap()
    };
    let plain = blink(&text.replace("blink {", "blink { doc /* why */ /* and how */"));
    assert_eq!((plain.steps.len(), plain.body.len()), (2, 0));
    assert!(plain.has_initial_start && plain.has_done);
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
        assert_eq!((full.steps.len(), full.body.len()), (0, 5), "{other}");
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
        state a;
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
        transition first idle accept s : Start if s.level > 0.0 do action regulate : Regulate {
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
        "speaker.send(Beep { volume: i as f64 * 0.5 });",
        "let full = crate::oven::limited(level, 1.0);",
        r#"oven.warm_up = oven.warm_up + Quantity::new(0.5, "s") - Quantity::new(extra * 2.0, "s");"#,
        r#"if oven.warm_up > Quantity::new(3.0, "s") {"#,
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
