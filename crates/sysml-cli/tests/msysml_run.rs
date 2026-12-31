//! `rsysdsl run m.msysml`: events, values, and limits over the time of the run.
// The expected numbers come from other functions than the ones under test.
#![allow(clippy::disallowed_methods)]

use std::fs;
use std::process::Command;

const LAMP: &str = r#"
pkg P {
  item Press {}
  part Lamp { attr lit = 0.0 [1]; attr hold = 1.0 [s] }
  action On(l: &mut Lamp) { l.lit = 1.0 }
  action Off(l: &mut Lamp) { l.lit = 0.0 }
  state Light on Lamp {
    initial Dark
    mode Dark
    mode Lit entry: On exit: Off
    on Press from Dark -> Lit
    after 1.0 [s] from Lit -> Dark
  }
}
"#;

fn run_lamp(args: &[&str]) -> (bool, serde_json::Value, String) {
    run_text(LAMP, args)
}

fn run_text(model: &str, args: &[&str]) -> (bool, serde_json::Value, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lamp.msysml");
    fs::write(&path, model).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rsysdsl"));
    command.arg("run").arg(&path).arg("--no-stdlib").args(args);
    let out = command.output().unwrap();
    let result = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.success(), result, errors)
}

/// A state machine can be tried from the command line: events go in, and the modes come out.
#[test]
fn run_sends_events_and_tells_the_modes() {
    let (is_ok, result, errors) =
        run_lamp(&["--steps", "30", "--dt", "0.1", "--event", "0.5:Press"]);
    assert!(is_ok, "{errors}");
    assert_eq!(result["states"]["Light"], "Dark");
    let history = serde_json::json!([
        {"t": 0.0, "state": "Light", "mode": "Dark"},
        {"t": 0.5, "state": "Light", "mode": "Lit"},
        {"t": 1.5, "state": "Light", "mode": "Dark"},
    ]);
    assert_eq!(result["history"], history);
}

#[test]
fn run_sets_values_and_names_what_it_does_not_know() {
    let (is_ok, result, _) = run_lamp(&["--set", "Lamp::hold=7.5"]);
    assert!(is_ok);
    assert_eq!(result["attrs"]["Lamp::hold"], 7.5);
    for (args, word) in [
        (["--set", "Lamp::nope=1"], "Lamp::hold"),
        (["--event", "0.1:Nope"], "Press"),
        (["--event", "99:Press"], "after the end"),
        (["--event", "Press"], "usage"),
        (["--steps", "many"], "many"),
        (["--set", "Lamp::hold"], "usage"),
    ] {
        let (is_ok, _, errors) = run_lamp(&args);
        assert!(!is_ok && errors.contains(word), "{args:?}: {errors}");
    }
}

/// A limit that is passed in the middle of the run is missed, also when all is well at the end.
#[test]
fn a_limit_passed_during_the_run_is_missed() {
    let limited = LAMP.replace(
        "action On(",
        "req Dim \"R-1\" on Lamp { attr limit = 0.5 [1]; attr actual = 0.0 [1] @evidence
            require actual <= limit }
        action On(",
    );
    let limited = limited.replace(
        "attr hold = 1.0 [s]",
        "attr hold = 1.0 [s]; satisfy Dim id: \"R-1\" (bind actual = lit)",
    );
    let press = ["--steps", "30", "--dt", "0.1", "--event", "0.5:Press"];
    let (is_ok, result, errors) = run_text(&limited, &press);
    assert_eq!(result["states"]["Light"], "Dark", "{errors}");
    assert_eq!(result["attrs"]["Lamp::lit"], 0.0);
    assert_eq!(result["requirements"]["Dim"], false);
    assert_eq!(result["missed_first_at_s"]["Dim"], 0.5);
    assert!(!is_ok);
    // Without the event nothing is missed.
    let (is_ok, result, _) = run_text(&limited, &[]);
    assert!(is_ok && result["missed_first_at_s"].is_null());
}

/// What has yet to be reached is not missed: it counts at the end.
#[test]
fn a_goal_may_be_reached_later() {
    let goal = LAMP.replace(
        "action On(",
        "req Bright \"R-1\" on Lamp { attr least = 0.5 [1]; attr actual = 0.0 [1] @evidence
            require actual >= least }
        action On(",
    );
    let goal = goal.replace(
        "attr hold = 1.0 [s]",
        "attr hold = 1.0 [s]; satisfy Bright id: \"R-1\" (bind actual = lit)",
    );
    let press = |steps| ["--steps", steps, "--dt", "0.1", "--event", "0.5:Press"];
    assert!(run_text(&goal, &press("10")).0);
    assert!(!run_text(&goal, &press("4")).0);
    assert!(!run_text(&goal, &press("30")).0, "reached, then lost");
}

/// The fuel is there to end a step that never does, not a run that is long.
#[test]
fn a_step_without_enough_fuel_fails_and_a_long_run_does_not() {
    let (is_ok, result, errors) = run_lamp(&["--steps", "5000", "--fuel", "20000"]);
    assert!(is_ok, "{errors}");
    assert!(result["fuel_consumed"].as_u64().unwrap() > 20000);
    let (is_ok, _, errors) = run_lamp(&["--steps", "50", "--fuel", "10"]);
    assert!(!is_ok && errors.contains("fuel"), "{errors}");
}

#[test]
fn help_is_help_and_a_missing_file_is_named() {
    let rsysdsl = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_rsysdsl"))
            .args(args)
            .output();
        let out = out.unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8(text).unwrap())
    };
    let (is_ok, text) = rsysdsl(&["run", "--help"]);
    assert!(is_ok && text.contains("--event"), "{text}");
    for command in ["run", "check", "emit", "paint"] {
        let (is_ok, text) = rsysdsl(&[command, "nowhere.msysml"]);
        assert!(
            !is_ok && text.contains("nowhere.msysml"),
            "{command}: {text}"
        );
    }
}

/// The model that `new` writes passes the check, and converts to Rust as it is.
#[test]
fn a_new_model_is_checked_and_converted() {
    let dir = tempfile::tempdir().unwrap();
    let rsysdsl = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rsysdsl"));
        let out = command.current_dir(&dir).args(args).output().unwrap();
        let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        let errors = String::from_utf8_lossy(&out.stderr).into_owned();
        (out.status.success(), result, errors)
    };
    assert!(rsysdsl(&["new", "tea_boiler.msysml"]).0);
    let (is_ok, _, errors) = rsysdsl(&["new", "tea_boiler.msysml"]);
    assert!(!is_ok && errors.contains("overwrite"), "{errors}");
    assert!(!rsysdsl(&["new", "b.msysml", "--split"]).0);

    let (is_ok, check, _) = rsysdsl(&["check", "tea_boiler.msysml", "--no-stdlib"]);
    assert!(is_ok && check["ok"] == true, "{check:#}");
    let text = fs::read_to_string(dir.path().join("tea_boiler.msysml")).unwrap();
    assert!(text.starts_with("pkg TeaBoiler {"));

    let (is_ok, lifted, errors) = rsysdsl(&["lift", "tea_boiler.msysml"]);
    assert!(is_ok, "{errors}");
    assert_eq!(lifted["rust_dropped"], serde_json::json!([]));
    let (is_ok, trip, errors) = rsysdsl(&["roundtrip-check", "tea_boiler.msysml"]);
    assert!(is_ok, "{trip:#} {errors}");
}

/// The commands that `new` tells a user to go on with work: the full check, a simulation in WebAssembly
/// that computes what the model says, and the page.
#[test]
fn a_new_model_runs_with_the_commands_that_new_names() {
    let dir = tempfile::tempdir().unwrap();
    let rsysdsl = |line: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rsysdsl"));
        let out = command.current_dir(&dir).args(line.split(' ')).output();
        let out = out.unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{line}: {errors}");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap_or_default()
    };
    let new = rsysdsl("new tea_boiler.msysml");
    let next = new["next_steps"].as_array().unwrap().iter();
    let next: Vec<_> = next
        .map(|l| l.as_str().unwrap().strip_prefix("rsysdsl ").unwrap())
        .collect();
    let [check, run, paint] = next[..] else {
        panic!("{next:?}");
    };

    let checked = rsysdsl(check);
    assert_eq!(checked["ok"], true, "{checked:#}");
    assert_eq!(checked["stage_reached"], "model-check", "{checked:#}");

    // 10 s: the fan goes on, and off again after 5 s; the plate cools from 350 K to the air's 300 K.
    let ran = rsysdsl(run);
    assert_eq!(ran["requirements"]["PlateLimit"], true, "{ran:#}");
    assert_eq!(ran["requirements"]["PowerLimit"], true, "{ran:#}");
    let modes = ran["history"].as_array().unwrap().iter();
    let modes: Vec<_> = modes.map(|h| h["mode"].as_str().unwrap()).collect();
    assert_eq!(modes, ["Off", "On", "Off"], "{ran:#}");
    let temp = ran["attrs"]["Plate::temp"].as_f64().unwrap();
    let expected = 300.0 + 50.0 * (-1.0_f64).exp();
    assert!((temp - expected).abs() < 1e-4, "{temp}, not {expected}");

    rsysdsl(paint);
    let mut files = fs::read_dir(dir.path()).unwrap().flatten();
    let is_page = |f: fs::DirEntry| f.path().extension().is_some_and(|e| e == "html");
    assert!(files.any(is_page), "no page");
}

/// A step that only has a name does nothing in a run, and what comes after it still happens.
#[test]
fn a_run_goes_on_after_a_step_that_has_only_a_name() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("m.msysml");
    let model = "pkg P {
  part H { attr p = 1.0 [W]; exhibit S }
  action Do(h: &mut H) { step warmUp; h.p = h.p + 1.0; step glow; h.p = h.p * 3.0 }
  state S on H { initial A; mode A entry: Do }
}";
    std::fs::write(&file, model).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_rsysdsl"))
        .args(["run", file.to_str().unwrap(), "--steps", "2", "--dt", "0.1"])
        .output()
        .unwrap();
    let run: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(run["attrs"]["H::p"], 6.0, "{run}");
    let notes = run["not_simulated"].to_string();
    assert!(
        notes.contains("`warmUp`") && notes.contains("`glow`"),
        "{notes}"
    );
}
