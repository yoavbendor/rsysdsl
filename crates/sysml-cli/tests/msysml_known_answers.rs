//! `.msysml` models with results worked out by hand. Each has a limit that must fail, or an option that
//! must not be passed over: a check that says `ok` for them has looked at nothing.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// Two heaters: 100 W and, as a subtype, 200 W. 100 J/K each, so in 4 s one is 4 K warmer, one 8 K.
const HEATERS: &str = r#"
pkg M {
  item Start { attr level = 1.0 [1] }
  part Heater {
    attr rated = 100.0 [W]
    attr power = 0.0 [W] @role(power)
    attr temp = 300.0 [K]
    attr cap = 100.0 [J/K]
    attr least = 0.5 [1]
    exhibit Mode
  }
  part Strong :> Heater { attr :>> rated = 200.0 [W] }
  action TurnOn(h: &mut Heater) { h.power = h.rated }
  action TurnOff(h: &mut Heater) { h.power = 0.0 [W] }
  state Mode on Heater {
    initial Idle
    mode Idle entry: TurnOff
    mode Run entry: TurnOn
    on Start from Idle -> Run when event.level >= least
  }
  calc warm(power: W, cap: J/K) -> K/s (rate_of: Heater::temp) { power / cap }
  req Cool "T-1" {
    attr t = 0.0 [K]
    attr lim = 306.0 [K]
    require t <= lim
  }
  req Power "P-1" {
    attr total = 0.0 [W]
    attr lim = 250.0 [W]
    require total <= lim
  }
  part Unit { UNIT }
}
"#;

struct Case(tempfile::TempDir);

impl Case {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn file(&self, name: &str, text: &str) -> String {
        let path: PathBuf = self.0.path().join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().into()
    }
}

/// Whether the command says that all is well, what it prints, and its errors.
fn rsysdsl(args: &[&str]) -> (bool, Value, String) {
    let library = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/omg/sysml.library");
    let mut command = Command::new(env!("CARGO_BIN_EXE_rsysdsl"));
    let out = command.args(args).env("SYSML_LIBRARY_DIR", library);
    let out = out.output().unwrap();
    let json = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    let errors = String::from_utf8(out.stderr).unwrap();
    (out.status.success(), json, errors)
}

fn run(model: &str, args: &[&str]) -> (bool, Value) {
    let case = Case::new();
    let file = case.file("m.msysml", model);
    let mut all = vec!["run", &file, "--no-stdlib"];
    all.extend(args);
    let (ok, json, errors) = rsysdsl(&all);
    assert!(json.is_object(), "{errors}");
    assert_eq!(json["ok"], ok);

    // The same model as SysML, which is what one in Rust gives, comes to the same.
    let sysml = case.0.path().join("m.sysml");
    let sysml = sysml.to_str().unwrap();
    let (is_written, _, errors) = rsysdsl(&["emit", &file, "-o", sysml]);
    assert!(is_written, "{errors}");
    all[1] = sysml;
    let (_, converted, errors) = rsysdsl(&all);
    for key in ["ok", "requirements", "not_linked", "states", "history"] {
        assert_eq!(converted[key], json[key], "{key}: {converted:#} {errors}");
    }
    for (key, value) in json["attrs"].as_object().unwrap() {
        let other = &converted["attrs"][key];
        let is_same = match (value.as_f64(), other.as_f64()) {
            (Some(a), Some(b)) => (a - b).abs() <= 1e-9 * a.abs(),
            _ => value == other,
        };
        assert!(is_same, "{key}: {value}, and {other} in SysML");
    }
    (ok, json)
}

const FOUR_SECONDS: [&str; 6] = ["--steps", "40", "--dt", "0.1", "--event", "0:Start"];

/// The model with a limit for the power that is never reached.
fn with_much_power(unit: &str) -> String {
    let unit = format!("{unit}\n satisfy Power id: \"P-1\" (bind total = budget(power))");
    let model = HEATERS.replace("lim = 250.0", "lim = 9999.0");
    model.replace("UNIT", &unit)
}

fn heaters(unit: &str) -> (bool, Value) {
    run(&HEATERS.replace("UNIT", unit), &FOUR_SECONDS)
}

fn near(value: &Value, expected: f64) {
    let value = value.as_f64().unwrap();
    assert!((value - expected).abs() < 1e-6, "{value}, not {expected}");
}

#[test]
fn a_subtype_runs_the_states_that_it_inherits() {
    let (ok, run) = heaters(
        "part b : Strong
         satisfy Cool id: \"T-1\" by b (bind t = b.temp)",
    );
    near(&run["attrs"]["Strong::temp"], 308.0);
    assert!(!ok, "{run:#}");
    assert_eq!(run["requirements"]["Cool"], false);
    assert_eq!(run["states"]["Mode"], "Run");
}

#[test]
fn a_part_and_its_subtype_run_side_by_side() {
    let (ok, run) = heaters(
        "part a : Heater
         part b : Strong
         satisfy Power id: \"P-1\" (bind total = budget(power))",
    );
    near(&run["attrs"]["Heater::temp"], 304.0);
    near(&run["attrs"]["Strong::temp"], 308.0);
    assert!(!ok, "300 W are more than 250 W: {run:#}");
    assert_eq!(run["requirements"]["Power"], false);
}

#[test]
fn two_of_the_subtype_and_one_of_the_base_all_run() {
    let (_, run) = heaters(
        "part a : Heater
         part b : Strong
         part c : Strong",
    );
    near(&run["attrs"]["Heater::temp"], 304.0);
    near(&run["attrs"]["Unit::b::temp"], 308.0);
    near(&run["attrs"]["Unit::c::temp"], 308.0);
    let states = run["states"].as_object().unwrap();
    assert_eq!(states.len(), 3, "{states:?}");
    assert!(states.contains_key("Unit_b_Mode"), "{states:?}");
    assert!(states.values().all(|mode| mode == "Run"), "{states:?}");
}

/// `Unit::b` is the only `Strong`, so its values are `Strong::...`. Both names set them.
#[test]
fn the_only_one_of_its_kind_can_be_named_by_its_place() {
    let model = HEATERS.replace("UNIT", "part a : Heater\n part b : Strong");
    for name in ["Strong::rated", "Unit::b::rated"] {
        let mut args = FOUR_SECONDS.to_vec();
        let set = format!("{name}=300");
        args.extend(["--set", &set]);
        let (_, run) = run(&model, &args);
        near(&run["attrs"]["Strong::temp"], 312.0);
        near(&run["attrs"]["Heater::temp"], 304.0);
    }
}

/// Its values are those of the base, so its states are too: once, not twice in each step.
#[test]
fn a_subtype_that_changes_nothing_counts_once() {
    let model = HEATERS
        .replace("{ attr :>> rated = 200.0 [W] }", "{}")
        .replace("h.power = h.rated", "h.power = h.power + h.rated")
        .replace("UNIT", "part a : Heater\n part b : Strong");
    let (_, run) = run(&model, &FOUR_SECONDS);
    near(&run["attrs"]["Heater::power"], 100.0);
}

/// Three alike, in a part that is there twice.
#[test]
fn parts_in_parts_and_several_of_one_kind_add_up() {
    let model = HEATERS
        .replace(
            "UNIT",
            "part left : Row
             part right : Row
             satisfy Cool id: \"T-1\" (bind t = heat)
             attr heat = 0.0 [K]
             satisfy Power id: \"P-1\" (bind total = budget(power))",
        )
        .replace("part Unit", "part Row { part h : Strong[3] }\n part Unit")
        .replace("attr lim = 250.0 [W]", "attr lim = LIMIT [W]");
    let at = |limit| run(&model.replace("LIMIT", limit), &FOUR_SECONDS).0;
    assert!(at("1200.0"), "6 x 200 W are 1200 W");
    assert!(!at("1199.0"));
}

/// A limit that the part itself satisfies is about each of them, not about the definition alone.
#[test]
fn a_limit_in_a_definition_is_checked_for_each_part() {
    let of = |unit: &str| {
        let model = with_much_power(unit);
        let satisfy = "    exhibit Mode\n    satisfy Cool id: \"T-1\" (bind t = temp)\n";
        run(&model.replace("    exhibit Mode\n", satisfy), &FOUR_SECONDS)
    };
    let (ok, one) = of("part a : Heater");
    assert!(ok, "304 K are below 306 K: {one:#}");
    assert!(!of("part a : Heater\n part b : Strong").0, "308 K are not");
}

/// `Heater` is only what the two have in common, and no part: its value must not decide.
#[test]
fn a_goal_is_not_missed_by_a_definition_that_is_no_part() {
    let satisfy = "    exhibit Mode\n    satisfy Cool id: \"T-1\" (bind t = temp)\n";
    let model = with_much_power("part a : Strong\n part b : Strong")
        .replace("    exhibit Mode\n", satisfy)
        .replace("require t <= lim", "require t >= lim");
    let (ok, run) = run(&model, &FOUR_SECONDS);
    assert!(ok, "both have 308 K, more than 306 K: {run:#}");
}

#[test]
fn a_value_of_one_event_is_not_there_for_the_next() {
    let model = HEATERS.replace("UNIT", "part a : Heater");
    let events = ["--steps", "40", "--dt", "0.1"];
    let mut args = events.to_vec();
    args.extend(["--event", "1:Start(level=0.1)", "--event", "2:Start"]);
    let (_, run) = run(&model, &args);
    assert_eq!(run["states"]["Mode"], "Run", "level is 1.0 again: {run:#}");
    near(&run["attrs"]["Heater::temp"], 302.0);
}

const LIMIT: &str = r#"
pkg Z {
  part Big {
    attr m = 9.0 [kg]
    attr z = 1.0 [kg]
    attr q = m / z [1]
    SATISFY
  }
  req L "L-1" {
    attr t = 0.0 [UNIT]
    attr lim = 3.0 [UNIT]
    require CONDITION
  }
}
"#;

fn limit(satisfy: &str, unit: &str, condition: &str) -> String {
    let model = LIMIT.replace("SATISFY", satisfy).replace("UNIT", unit);
    model.replace("CONDITION", condition)
}

#[test]
fn a_limit_that_no_value_of_the_design_reaches_does_not_hold() {
    let model = limit("satisfy L id: \"L-1\"", "kg", "t <= lim");
    let (ok, run) = run(&model, &["--steps", "1"]);
    assert!(!ok, "{run:#}");
    assert_eq!(run["not_linked"], serde_json::json!(["L"]));
    let case = Case::new();
    let (_, check, _) = rsysdsl(&["check", &case.file("m.msysml", &model)]);
    let found = check["diagnostics"].as_array().unwrap();
    let found = found.iter().find(|d| d["code"] == "not_linked");
    let found = found.unwrap_or_else(|| panic!("{check:#}"));
    assert_eq!(found["line"], 7);
    assert!(found["fix"].as_str().unwrap().contains("bind t ="));
}

/// What was measured on the design is stated where the limit is.
#[test]
fn a_limit_on_what_was_measured_is_checked() {
    for (measured, holds) in [("2.0", true), ("4.0", false)] {
        let model = limit("satisfy L id: \"L-1\"", "kg", "t <= lim");
        let evidence = format!("attr t = {measured} [kg] @evidence");
        let model = model.replace("attr t = 0.0 [kg]", &evidence);
        let (ok, run) = run(&model, &["--steps", "1"]);
        assert_eq!((ok, &run["requirements"]["L"]), (holds, &holds.into()));
        assert!(run["not_linked"].is_null(), "{run:#}");
    }
}

#[test]
fn a_division_by_zero_holds_no_limit() {
    let conditions = [
        "t >= lim",
        "t <= lim",
        "t != lim",
        "not (t <= lim)",
        "not (t >= lim)",
        "not (t <= lim and t >= lim)",
    ];
    for condition in conditions {
        let model = limit("satisfy L id: \"L-1\" (bind t = q)", "1", condition);
        let (ok, run) = run(&model, &["--steps", "1", "--set", "Big::z=0"]);
        assert!(!ok, "{condition}: {run:#}");
        assert_eq!(run["not_a_number"], serde_json::json!(["Big::q"]));
    }
}

#[test]
fn check_finds_a_division_by_zero() {
    let model = limit("satisfy L id: \"L-1\" (bind t = q)", "1", "t >= lim");
    let case = Case::new();
    assert!(rsysdsl(&["check", &case.file("m.msysml", &model)]).0);
    let wrong = model.replace("z = 1.0", "z = 0.0");
    let (ok, check, _) = rsysdsl(&["check", &case.file("m.msysml", &wrong)]);
    assert!(!ok, "{check:#}");
    assert_eq!(check["diagnostics"][0]["code"], "not_a_number");
    assert_eq!(check["diagnostics"][0]["line"], 6);
    let open = model.replace("z = 1.0", "z = TBD(\"not known\")");
    let (ok, check, _) = rsysdsl(&["check", &case.file("m.msysml", &open)]);
    assert!(ok, "nobody knows yet what it is divided by: {check:#}");
}

const LOCKED: &str = "pkg Req {\n  req L \"L-1\" {\n    attr t = 0.0 [kg]\n    attr lim = 3.0 [kg]\n    require t <= lim\n  }\n}\npkg Design {\n  part P {\n    attr m = 1.0 [kg]\n    satisfy L id: \"L-1\" (bind t = m)\n  }\n}\n";

#[test]
fn a_baseline_is_compared_with() {
    let case = Case::new();
    let base = case.file("base.msysml", LOCKED);
    let same = case.file("same.msysml", &LOCKED.replace("m = 1.0", "m = 2.0"));
    let other = case.file("other.msysml", &LOCKED.replace("lim = 3.0", "lim = 5.0"));
    let check = |file: &str| rsysdsl(&["check", file, "--baseline", &base, "--freeze", "Req"]);
    let (ok, report, _) = check(&same);
    assert!(ok, "{report:#}");
    let (ok, report, _) = check(&other);
    assert!(!ok);
    assert_eq!(report["stage_reached"], "freeze", "{report:#}");
    let (ok, _, errors) = rsysdsl(&["check", &same, "--baseline", "no.msysml", "--freeze", "Req"]);
    assert!(!ok && errors.contains("no.msysml"), "{errors}");
}

#[test]
fn a_lock_on_nothing_is_an_error() {
    let case = Case::new();
    let file = case.file("m.msysml", LOCKED);
    let patch = case.file(
        "p.msysml",
        "pkg Design {\n  part Q { attr m = 1.0 [kg] }\n}\n",
    );
    let of_patch = ["check", &file, "--patch", &patch, "--freeze", "Reqs"];
    let of_baseline = ["check", &file, "--baseline", &file, "--freeze", "Reqs"];
    for args in [&of_patch, &of_baseline] {
        let (ok, report, errors) = rsysdsl(args);
        assert!(!ok, "{report:#}");
        let said = format!("{report}{errors}");
        assert!(
            said.contains("Reqs") && said.contains("Req, Design"),
            "{said}"
        );
    }
    let (ok, _, errors) = rsysdsl(&["check", &file, "--freeze", "Req"]);
    assert!(!ok && errors.contains("--baseline"), "{errors}");
    let (ok, _, errors) = rsysdsl(&["check", &file, "--baseline", &file]);
    assert!(!ok && errors.contains("--freeze"), "{errors}");
}

#[test]
fn an_error_in_a_patch_is_told_with_the_name_of_the_patch() {
    let case = Case::new();
    let file = case.file("m.msysml", LOCKED);
    let patch = case.file(
        "p.msysml",
        "pkg Design {\n\n  part Q { attr m = 1.0 [kgg] }\n}\n",
    );
    let (ok, report, _) = rsysdsl(&["check", &file, "--patch", &patch]);
    assert!(!ok);
    let first = &report["diagnostics"][0];
    assert_eq!(first["file"], patch.as_str(), "{report:#}");
    assert_eq!(first["line"], 3);
}

#[test]
fn times_that_mean_nothing_are_refused() {
    let case = Case::new();
    let file = case.file("m.msysml", &HEATERS.replace("UNIT", "part a : Heater"));
    let wrong: [&[&str]; 7] = [
        &["--dt", "0"],
        &["--dt", "nan"],
        &["--dt=-0.1"],
        &["--dt", "inf"],
        &["--event=-1:Start"],
        &["--event", "nan:Start"],
        &["--set", "Heater::rated=nan"],
    ];
    for args in wrong {
        let mut all = vec!["run", &file, "--no-stdlib"];
        all.extend(args);
        let (ok, json, errors) = rsysdsl(&all);
        assert!(!ok && json.is_null(), "{args:?}: {json}");
        assert!(errors.contains("error"), "{errors}");
    }
}

#[test]
fn a_value_that_was_given_is_not_told_as_missing() {
    let model = "pkg A {\n  part Fan { attr mass = TBD(\"not weighed\") [kg] }\n}\n";
    let missing = "began_with_0_as_the_model_gives_no_value";
    let (_, without) = run(model, &["--steps", "1"]);
    assert_eq!(without[missing], serde_json::json!(["Fan::mass"]));
    let (_, with) = run(model, &["--steps", "1", "--set", "Fan::mass=3"]);
    assert!(with[missing].is_null(), "{with:#}");
}

#[test]
fn check_tells_what_is_still_open() {
    let model = "pkg A {\n  part Fan { attr mass = TBD(\"not weighed\") [kg] }\n}\n";
    let case = Case::new();
    let file = case.file("m.msysml", model);
    let (ok, report, _) = rsysdsl(&["check", &file]);
    assert!(ok, "a draft may have gaps: {report:#}");
    assert!(
        report["readiness"]["achieved_phase"].is_string(),
        "{report:#}"
    );
    assert_eq!(report["open_tbds"], 1, "{report:#}");
}

#[test]
fn an_empty_file_is_no_model() {
    let case = Case::new();
    for text in ["", "// later\n"] {
        let (ok, report, _) = rsysdsl(&["check", &case.file("m.msysml", text)]);
        assert!(!ok, "{report:#}");
    }
}
