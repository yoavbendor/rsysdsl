//! Executes `.msysml`-compiled raw WebAssembly 1.0 modules directly in-process via `wasmi`.
//! Verifies init_defaults, calc_* accuracy, guarded state transitions + action mutations,
//! and 5,000-step RK4 ODE integration with live requirement monitoring.

use sysml_micro::MicroSession;

const THERMAL_WASM_MODEL: &str = r#"
pkg ThermalWasm {
  item StartCmd {}
  item DoorEvent {}

  part Heater {
    attr temp = 300.0 [K]
    attr power = 500.0 [W]
    attr cap = 100.0 [J/K]
    attr hv_on = 0.0 [1]
    attr door_closed = 1.0 [1]
    attr door_open = 0.0 [1]
  }

  req MaxTemp "T-01" on Heater {
    attr limit = 330.0 [K]
    attr actual = 300.0 [K]
    require actual <= limit
  }

  calc warming(temp: K, power: W, cap: J/K) -> K/s (rate_of: Heater::temp) {
    (power - (temp - 293.15) * 20.0 [W/K]) / cap
  }

  calc double_power(power: W) -> W {
    power * 2.0
  }

  action TurnOn(h: &mut Heater) {
    h.hv_on = 1.0
  }
  action TurnOff(h: &mut Heater) {
    h.hv_on = 0.0
  }

  state Mode on Heater {
    initial Standby
    mode Standby entry: TurnOff
    mode Heating entry: TurnOn
    mode Cutoff entry: TurnOff
    on StartCmd from Standby -> Heating when door_closed > 0.5
    on DoorEvent from Heating -> Cutoff when door_open > 0.5
    on DoorEvent from Cutoff -> Standby when door_closed > 0.5
  }

  part Sys {
    part heater : Heater
    satisfy MaxTemp id: "T-01" by heater (bind actual = heater.temp)
  }
}
"#;

#[test]
fn compiled_wasm_runs_calcs_states_actions_and_rk4_in_v8() {
    let mut session = MicroSession::new();
    let report = session.apply_patch(THERMAL_WASM_MODEL, false);
    assert!(report.ok, "unexpected errors: {:#?}", report.diagnostics);

    let compiled = session.emit_wasm();
    assert_eq!(&compiled.bytes[..4], b"\0asm");
    assert_eq!(&compiled.bytes[4..8], &[1, 0, 0, 0]);

    let mut vm = sysml_micro::WasmRunner::new(&compiled.bytes, 50_000_000).expect("wasmi init");
    vm.call_void("init_defaults").unwrap();
    let temp_off = compiled.layout.attrs["Heater::temp"];
    let power_off = compiled.layout.attrs["Heater::power"];
    let hv_off = compiled.layout.attrs["Heater::hv_on"];
    let closed_off = compiled.layout.attrs["Heater::door_closed"];
    let open_off = compiled.layout.attrs["Heater::door_open"];
    let state_off = compiled.layout.states["Mode"];

    // 1. Defaults & calc accuracy
    assert_eq!(vm.read_f64(temp_off).unwrap(), 300.0);
    assert_eq!(
        vm.read_i32(state_off).unwrap(),
        compiled.layout.state_modes["Mode"]["Standby"]
    );
    assert!((vm.call_f64_n("calc_double_power", &[450.0]).unwrap() - 900.0).abs() < 1e-9);
    assert!(
        (vm.call_f64_n("calc_warming", &[300.0, 500.0, 100.0])
            .unwrap()
            - 3.63)
            .abs()
            < 1e-9
    );

    // 2. Guarded state transitions + action mutations
    vm.write_f64(closed_off, 0.0).unwrap();
    assert_eq!(
        vm.call_i32_i32("step_state_Mode", compiled.layout.events["StartCmd"])
            .unwrap(),
        compiled.layout.state_modes["Mode"]["Standby"]
    );
    assert_eq!(vm.read_f64(hv_off).unwrap(), 0.0);

    vm.write_f64(closed_off, 1.0).unwrap();
    assert_eq!(
        vm.call_i32_i32("step_state_Mode", compiled.layout.events["StartCmd"])
            .unwrap(),
        compiled.layout.state_modes["Mode"]["Heating"]
    );
    assert_eq!(vm.read_f64(hv_off).unwrap(), 1.0);

    vm.write_f64(open_off, 1.0).unwrap();
    assert_eq!(
        vm.call_i32_i32("step_state_Mode", compiled.layout.events["DoorEvent"])
            .unwrap(),
        compiled.layout.state_modes["Mode"]["Cutoff"]
    );
    assert_eq!(vm.read_f64(hv_off).unwrap(), 0.0);

    // 3. 5000-step RK4 ODE integration (steady state = 293.15 + 500/20 = 318.15 K <= 330 K -> PASS)
    vm.call_void("init_defaults").unwrap();
    for _ in 0..5000 {
        vm.call_f64_void("rk4_step", 0.01).unwrap();
    }
    assert_eq!(vm.call_i32("check_all_reqs").unwrap(), 1);
    let safe_t = vm.read_f64(temp_off).unwrap();
    assert!(
        (safe_t - 318.15).abs() < 1e-3,
        "expected ~318.15 K, got {safe_t}"
    );

    // 4. Fault trajectory (power = 900 W -> steady state 338.15 K > 330 K -> FAIL)
    vm.call_void("init_defaults").unwrap();
    vm.write_f64(power_off, 900.0).unwrap();
    for _ in 0..5000 {
        vm.call_f64_void("rk4_step", 0.01).unwrap();
    }
    assert_eq!(vm.call_i32("check_all_reqs").unwrap(), 0);
    assert!(vm.read_f64(temp_off).unwrap() > 330.0);
}

#[test]
fn coupled_harmonic_oscillator_proves_simultaneous_rk4() {
    let src = r#"
pkg Osc {
  part State {
    attr x = 1.0 [m]
    attr v = 0.0 [m/s]
  }
  calc dx(x: m, v: m/s) -> m/s (rate_of: State::x) {
    v
  }
  calc dv(v: m/s, x: m) -> m/s^2 (rate_of: State::v) {
    -x * 1.0 [1/s^2]
  }
}
"#;
    let mut session = MicroSession::new();
    let rep = session.apply_patch(src, false);
    assert!(rep.ok, "{:#?}", rep.diagnostics);
    let compiled = session.emit_wasm();
    sysml_micro::validate_wasm_bytes(&compiled.bytes).expect("valid wasm");

    let mut vm = sysml_micro::WasmRunner::new(&compiled.bytes, 10_000_000).expect("wasmi init");
    vm.call_void("init_defaults").unwrap();
    let x_off = compiled.layout.attrs["State::x"];
    let v_off = compiled.layout.attrs["State::v"];
    let dt = std::f64::consts::TAU / 1000.0;
    for _ in 0..1000 {
        vm.call_f64_void("rk4_step", dt).unwrap();
    }
    let x = vm.read_f64(x_off).unwrap();
    let v = vm.read_f64(v_off).unwrap();
    assert!((x - 1.0).abs() < 1e-7, "x(2pi)={x}");
    assert!(v.abs() < 1e-7, "v(2pi)={v}");
}

#[test]
fn multi_instance_slots_do_not_alias_and_calc_locals_work() {
    let src = r#"
pkg Dual {
  part Heater {
    attr temp = 300.0 [K]
  }
  req LeftMaxTemp "L-01" on Heater {
    attr limit = 330.0 [K]
    attr actual [K] @evidence
    require actual <= limit
  }
  req RightMaxTemp "R-01" on Heater {
    attr limit = 330.0 [K]
    attr actual [K] @evidence
    require actual <= limit
  }
  calc with_local(a: 1, b: 1) -> 1 {
    let sum = a + b
    let sq = sum * sum
    sq - a
  }
  part DualHeater {
    part left : Heater
    part right : Heater
    satisfy LeftMaxTemp id: "L-01" by left (bind actual = left.temp)
    satisfy RightMaxTemp id: "R-01" by right (bind actual = right.temp)
  }
}
"#;
    let mut session = MicroSession::new();
    let rep = session.apply_patch(src, false);
    assert!(rep.ok, "{:#?}", rep.diagnostics);
    let compiled = session.emit_wasm();
    sysml_micro::validate_wasm_bytes(&compiled.bytes).expect("valid wasm");
    assert!(compiled
        .layout
        .instances
        .contains_key("DualHeater::left::temp"));
    assert!(compiled
        .layout
        .instances
        .contains_key("DualHeater::right::temp"));
    assert_ne!(
        compiled.layout.instances["DualHeater::left::temp"],
        compiled.layout.instances["DualHeater::right::temp"]
    );

    let mut vm = sysml_micro::WasmRunner::new(&compiled.bytes, 1_000_000).expect("wasmi init");
    vm.call_void("init_defaults").unwrap();
    assert_eq!(vm.call_f64_n("calc_with_local", &[2.0, 3.0]).unwrap(), 23.0);
    assert_eq!(vm.call_i32("req_LeftMaxTemp").unwrap(), 1);
    assert_eq!(vm.call_i32("req_RightMaxTemp").unwrap(), 1);
    vm.write_f64(compiled.layout.instances["DualHeater::left::temp"], 350.0)
        .unwrap();
    assert_eq!(vm.call_i32("req_LeftMaxTemp").unwrap(), 0);
    assert_eq!(vm.call_i32("req_RightMaxTemp").unwrap(), 1);
}

#[test]
fn wasm_runner_byte_streaming_round_trip() {
    #[rustfmt::skip]
    let wasm: &[u8] = &[
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic + version
        0x05, 0x03, 0x01, 0x00, 0x01,                   // memory section: min 1 page
        0x07, 0x0a, 0x01,                               // export section (1 export)
        0x06, b'm', b'e', b'm', b'o', b'r', b'y', 0x02, 0x00,
    ];
    sysml_micro::validate_wasm_bytes(wasm).expect("valid wasm");
    let mut vm = sysml_micro::WasmRunner::new(wasm, 100_000).expect("wasmi init");
    let payload = b"PCAPNG_STREAM_CHUNK";
    vm.write_bytes(64, payload).unwrap();
    assert_eq!(vm.read_bytes(64, payload.len()).unwrap(), payload);
}
