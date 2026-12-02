#!/usr/bin/env python3
"""Fast deterministic unit tests for spec_to_rsysdsl.py (no LLM required)."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import spec_to_rsysdsl as s2r


class TestSpecToRsysdsl(unittest.TestCase):
    def test_compiles_solar_pump_and_filters_reserved_names(self) -> None:
        spec = {
            "signals": [
                {"name": "PowerPort", "unit": "W", "default_value": 300.0},
                {"name": "CommandPort", "unit": "dimensionless"},
                {"name": "StatusPort", "unit": "dimensionless"},
            ],
            "requirements": [
                {
                    "id": "REQ-001",
                    "name": "max power <= 300 W",
                    "source": "SolarPump Spec §1",
                    "metric": "power",
                    "op": "<=",
                    "limit_value": 300.0,
                    "unit": "W",
                }
            ],
            "abstract_parts": [
                {"name": "PowerPort", "std_base": "PowerSource"},  # collides with port -> skipped
            ],
            "parts": [
                {"name": "SolarPanel", "satisfies": []},
                {"name": "PumpController", "satisfies": ["REQ-001"]},
                {"name": "DcPump", "satisfies": []},
                {"name": "SolarPumpSystem", "satisfies": []},  # top-level context -> skipped
            ],
            "connections": [
                {"name": "pwr", "signal": "PowerPort", "from_part": "SolarPanel", "to_part": "PumpController"},
                {"name": "cmd", "signal": "CommandPort", "from_part": "PumpController", "to_part": "DcPump"},
                {"name": "sts", "signal": "StatusPort", "from_part": "DcPump", "to_part": "PumpController"},
            ],
        }
        rust, errs = s2r.compile_spec_to_rust("solar_pump", spec)
        self.assertEqual(errs, [])
        self.assertIn("pub struct SolarPumpChannel {}", rust)
        self.assertIn("pub struct SolarPumpPowerPort", rust)
        self.assertIn("pub struct SolarPumpCommandPort", rust)
        self.assertIn('id = "REQ-001"', rust)
        self.assertIn("default = 300.0", rust)
        self.assertNotIn("pub solar_pump_system: SolarPumpSystem", rust)

    def test_catches_orphan_requirement_and_unknown_part(self) -> None:
        spec = {
            "signals": [{"name": "Temp", "unit": "K"}],
            "requirements": [
                {
                    "id": "REQ-999",
                    "name": "MaxTemp",
                    "source": "Spec §2",
                    "metric": "temp",
                    "op": "<=",
                    "limit_value": None,
                    "tbd_reason": "not yet given",
                    "unit": "K",
                }
            ],
            "abstract_parts": [],
            "parts": [{"name": "Sensor", "satisfies": []}],
            "connections": [
                {"name": "c1", "signal": "Temp", "from_part": "Sensor", "to_part": "MissingPart"}
            ],
        }
        _, errs = s2r.compile_spec_to_rust("demo", spec)
        self.assertTrue(any("orphan requirement `REQ-999`" in e for e in errs))
        self.assertTrue(any("unknown to_part `MissingPart`" in e for e in errs))

    def test_compiles_all_8_templates_and_stage2_enrichment(self) -> None:
        base_spec = {
            "signals": [{"name": "DriveCmd", "unit": "W", "default_value": 250.0}],
            "requirements": [
                {
                    "id": "REQ-001",
                    "name": "MaxPower",
                    "source": "Spec §1",
                    "metric": "power",
                    "op": "<=",
                    "limit_value": 500.0,
                    "unit": "W",
                }
            ],
            "abstract_parts": [
                {"name": "BatteryBase", "std_base": "PowerSource"},
            ],
            "parts": [
                {"name": "Pack2Ah", "specializes": "BatteryBase", "satisfies": []},
                {"name": "Pack5Ah", "specializes": "BatteryBase", "satisfies": []},
                {"name": "DriveController", "satisfies": ["REQ-001"]},
            ],
            "connections": [
                {"name": "packToCtrl", "signal": "DriveCmd", "from_part": "Pack2Ah", "to_part": "DriveController"},
                {"name": "pack5ToCtrl", "signal": "DriveCmd", "from_part": "Pack5Ah", "to_part": "DriveController"},
            ],
            "variations": [
                {
                    "name": "BatteryOption",
                    "base_part": "BatteryBase",
                    "variants": [
                        {"label": "Compact", "part": "Pack2Ah"},
                        {"label": "Extended", "part": "Pack5Ah"},
                    ],
                }
            ],
            "state_machines": [
                {
                    "name": "DriveMode",
                    "subject_part": "DriveController",
                    "initial_state": "Idle",
                    "states": ["Idle", "Running", "Fault"],
                    "transitions": [
                        {"from_state": "Idle", "on_event": "Start", "to_state": "Running"},
                        {"from_state": "Running", "on_event": "OverTemp", "to_state": "Fault"},
                    ],
                }
            ],
            "sw_hw": {
                "compute_nodes": [
                    {"name": "MainMcu", "cores": 2, "max_utilization": 0.8},
                ],
                "sw_tasks": [
                    {
                        "name": "ControlLoopTask",
                        "period_s": 0.02,
                        "deadline_s": 0.015,
                        "wcet_s": 0.005,
                        "allocated_to": "MainMcu",
                    }
                ],
            },
        }
        enrich = {
            "part_attrs": [
                {
                    "part_name": "Pack2Ah",
                    "attrs": [{"name": "mass", "unit": "kg", "value": 0.4, "budget_role": "mass"}],
                }
            ],
            "elevations": [],
        }
        merged = s2r.apply_enrichment(base_spec, enrich)
        rust, errs = s2r.compile_spec_to_rust("ebike_drive", merged)
        self.assertEqual(errs, [])
        for needle in [
            "#[sysml::variation(of = BatteryBase)]",
            "pub enum BatteryOption",
            "#[sysml::state(subject = DriveController)]",
            "pub struct StartEvent {}",
            "#[sysml::specializes(ComputeNode)]",
            "#[sysml::specializes(SwTask)]",
            "#[sysml::allocate(",
            'budget = "mass"',
        ]:
            self.assertIn(needle, rust)

    def test_compiles_all_15_templates_and_modular_router(self) -> None:
        # Modular router keeps simple tasks lean and activates safety/SW only when mentioned
        simple_schema = s2r.select_active_schema("Model a solar pump with controller and motor.")
        self.assertNotIn("safety_goals", simple_schema["properties"])
        self.assertNotIn("sw_hw", simple_schema["properties"])
        safety_schema = s2r.select_active_schema("Model an ASIL-D brake ECU with FMEA, tasks, and CAN bus.")
        self.assertIn("safety_goals", safety_schema["properties"])
        self.assertIn("asil_decompositions", safety_schema["properties"])
        self.assertIn("sw_hw", safety_schema["properties"])

        spec = {
            "signals": [{"name": "BrakeCmd", "unit": "N", "default_value": 100.0}],
            "enums": [{"name": "BrakeMode", "variants": ["Normal", "Emergency"]}],
            "actions": [{"name": "ApplyBrake", "doc": "Command caliper clamping force."}],
            "requirements": [
                {
                    "id": "REQ-MASS-01",
                    "name": "TotalBrakeMass",
                    "source": "Vehicle Spec §4",
                    "metric": "mass",
                    "op": "<=",
                    "limit_value": 25.0,
                    "unit": "kg",
                }
            ],
            "safety_goals": [
                {
                    "id": "SG-01",
                    "name": "PreventUnintendedBrakeLoss",
                    "source": "HARA §2.1",
                    "asil": "AsilD",
                    "safe_state": "MechanicalFallback",
                    "ftti_ms": 20,
                }
            ],
            "verifications": [
                {"name": "VerifyTotalMass", "verifies_req_id": "REQ-MASS-01", "doc": "Mass rollup check."}
            ],
            "abstract_parts": [],
            "parts": [
                {
                    "name": "WheelCaliper",
                    "attrs": [{"name": "mass", "unit": "kg", "value": 4.0, "budget_role": "mass"}],
                    "performs": ["ApplyBrake"],
                    "satisfies": [],
                },
                {
                    "name": "PrimaryBrakeCh",
                    "fmea": [
                        {
                            "failure_mode": "ValveStuckOpen",
                            "effect": "LossOfBrakePressure",
                            "severity": 10,
                            "occurrence": 2,
                            "detection": 3,
                        }
                    ],
                    "satisfies": ["SG-01"],
                },
                {
                    "name": "MonitorBrakeCh",
                    "satisfies": [],
                },
                {
                    "name": "BrakeAssembly",
                    "subparts": [
                        {"field_name": "calipers", "part_type": "WheelCaliper", "multiplicity": "4"},
                        {"field_name": "primary_ch", "part_type": "PrimaryBrakeCh"},
                    ],
                    "sub_connections": [
                        {
                            "name": "chToCaliper",
                            "signal": "BrakeCmd",
                            "from_subpart": "primary_ch",
                            "to_subpart": "calipers",
                        }
                    ],
                    "satisfies": [],
                    "satisfy_bindings": [
                        {"req_id": "REQ-MASS-01", "bindings": {"actual_mass": "budget(mass)"}}
                    ],
                },
            ],
            "connections": [
                {
                    "name": "monitorLink",
                    "signal": "BrakeCmd",
                    "from_part": "MonitorBrakeCh",
                    "to_part": "BrakeAssembly",
                    "tbd_reason": "redundancy bus protocol TBD",
                }
            ],
            "asil_decompositions": [
                {
                    "goal_id": "SG-01",
                    "left_part": "PrimaryBrakeCh",
                    "left_asil": "AsilB",
                    "right_part": "MonitorBrakeCh",
                    "right_asil": "AsilB",
                }
            ],
            "sw_hw": {
                "compute_nodes": [{"name": "BrakeEcu", "cores": 2, "max_utilization": 0.8}],
                "sw_tasks": [
                    {"name": "BrakeCtrlTask", "period_s": 0.01, "deadline_s": 0.008, "wcet_s": 0.002, "allocated_to": "BrakeEcu"}
                ],
                "bus_channels": [{"name": "CanFdBus", "latency_s": 0.002}],
            },
        }
        rust, errs = s2r.compile_spec_to_rust("brake_by_wire", spec)
        self.assertEqual(errs, [])
        for needle in [
            "#[sysml::enum_def]",
            "#[sysml::action]",
            "#[sysml::perform(apply_brake: ApplyBrake)]",
            "#[sysml::verification]",
            "#[sysml::verify(req = TotalBrakeMassReq)]",
            "#[sysml::safety_goal(asil = AsilD",
            "#[sysml::fmea(failure_mode = \"ValveStuckOpen\"",
            "#[sysml::independent(MonitorBrakeCh)]",
            "#[sysml::asil_decompose(goal = PreventUnintendedBrakeLossGoal",
            '#[sysml::part(mult = "4")]',
            "bind(actual_mass = budget(mass))",
            'tbd = "redundancy bus protocol TBD"',
            "#[sysml::specializes(BusChannel)]",
            "iso26262_metadata_package()",
        ]:
            self.assertIn(needle, rust)

    def test_deduplicates_abstract_vs_concrete_part_and_applies_tbd_extraction(self):
        spec = {
            "signals": [{"name": "TorqueCmd", "unit": "N"}],
            "requirements": [
                {"id": "REQ-MASS-01", "name": "TotalMass", "source": "Airframe Spec §2.1", "metric": "mass", "op": "<=", "limit_value": 1.2, "unit": "kg"}
            ],
            "abstract_parts": [
                {"name": "GimbalController", "std_base": "Microcontroller"}
            ],
            "parts": [
                {"name": "GimbalController", "satisfies": ["REQ-MASS-01"]},
                {"name": "PitchMotor", "satisfies": []},
            ],
            "connections": [
                {"name": "torqueLink", "signal": "TorqueCmd", "from_part": "GimbalController", "to_part": "PitchMotor"}
            ],
        }
        tbd_obj = {
            "tbd_attrs": [
                {"part_name": "PitchMotor", "name": "rated_power", "unit": "W", "tbd_reason": "motor power rating not decided", "budget_role": "power"},
                {"part_name": "GimbalController", "name": "bus_voltage", "unit": "V", "tbd_reason": "operating voltage TBD"},
            ],
            "tbd_connections": [
                {"name": "telemetryBus", "from_part": "GimbalController", "to_part": "PitchMotor", "tbd_reason": "bus protocol TBD"}
            ],
        }
        merged = s2r.apply_tbd_extraction(spec, tbd_obj)
        rust, errs = s2r.compile_spec_to_rust("drone_gimbal", merged)
        self.assertEqual(errs, [])
        # GimbalController must appear only ONCE as a concrete part specializing Microcontroller
        self.assertEqual(rust.count("pub struct GimbalController"), 1)
        self.assertIn("#[sysml::specializes(Microcontroller)]", rust)
        self.assertIn('tbd_value = "motor power rating not decided"', rust)
        self.assertIn('tbd_value = "operating voltage TBD"', rust)
        self.assertIn('tbd = "bus protocol TBD"', rust)

    def test_stitches_apollo_mini_multi_subsystem_manifest(self):
        import stitch_subsystems as st

        manifest = {
            "system_name": "apollo_mini",
            "shared_signals": [
                {"name": "StagingCmd", "unit": "dimensionless", "default_value": 1.0},
                {"name": "TelemetryLink", "unit": "Hz", "default_value": 2287.5},
            ],
            "top_requirements": [
                {
                    "id": "REQ-MISSION-01",
                    "name": "TotalLaunchMass",
                    "source": "Apollo Mission Spec §1",
                    "metric": "mass",
                    "op": "<=",
                    "limit_value": 3000000.0,
                    "unit": "kg",
                    "satisfied_by_subsystem": "saturn_v",
                }
            ],
            "subsystems": [
                {
                    "name": "saturn_v",
                    "spec": {
                        "signals": [{"name": "ThrustCmd", "unit": "N", "default_value": 34000000.0}],
                        "requirements": [{"id": "REQ-SV-01", "name": "FirstStageThrust", "source": "SV §2", "metric": "thrust", "op": ">=", "limit_value": 30000000.0, "unit": "N"}],
                        "abstract_parts": [],
                        "parts": [
                            {"name": "InstrumentUnit", "satisfies": []},
                            {"name": "F1Engine", "multiplicity": "5", "attrs": [{"name": "mass", "unit": "kg", "value": 8400.0, "budget_role": "mass"}], "satisfies": ["REQ-SV-01"]},
                        ],
                        "connections": [{"name": "thrustLink", "signal": "ThrustCmd", "from_part": "InstrumentUnit", "to_part": "F1Engine"}],
                    },
                },
                {
                    "name": "csm",
                    "spec": {
                        "signals": [{"name": "PowerBus", "unit": "W", "default_value": 2000.0}],
                        "requirements": [{"id": "REQ-CSM-01", "name": "CsmPower", "source": "CSM §3", "metric": "power", "op": ">=", "limit_value": 1500.0, "unit": "W"}],
                        "abstract_parts": [],
                        "parts": [
                            {"name": "ServiceModule", "satisfies": ["REQ-CSM-01"]},
                            {"name": "CommandModule", "satisfies": []},
                        ],
                        "connections": [{"name": "csmPwr", "signal": "PowerBus", "from_part": "ServiceModule", "to_part": "CommandModule"}],
                    },
                },
                {
                    "name": "lunar_module",
                    "spec": {
                        "signals": [{"name": "DescentCmd", "unit": "N", "default_value": 45000.0}],
                        "requirements": [{"id": "REQ-LM-01", "name": "LmMass", "source": "LM §1", "metric": "mass", "op": "<=", "limit_value": 15200.0, "unit": "kg"}],
                        "abstract_parts": [],
                        "parts": [
                            {"name": "AscentStage", "satisfies": []},
                            {"name": "DescentStage", "attrs": [{"name": "mass", "unit": "kg", "value": 10300.0, "budget_role": "mass"}], "satisfies": ["REQ-LM-01"]},
                        ],
                        "connections": [{"name": "descentLink", "signal": "DescentCmd", "from_part": "AscentStage", "to_part": "DescentStage"}],
                    },
                },
            ],
            "inter_connections": [
                {"name": "stageSeparation", "signal": "StagingCmd", "from_subsystem": "csm", "to_subsystem": "saturn_v"},
                {"name": "dockingTelemetry", "signal": "TelemetryLink", "from_subsystem": "csm", "to_subsystem": "lunar_module", "tbd_reason": "S-band modulation TBD"},
            ],
        }
        rust, errs = st.stitch_manifest_to_rust(manifest)
        self.assertEqual(errs, [])
        for needle in [
            '#[sysml::package(name = "ApolloMiniSharedTypes")]',
            '#[sysml::package(name = "ApolloMiniMissionRequirements")]',
            '#[sysml::package(name = "ApolloMiniMissionContext")]',
            "pub mod saturn_v {",
            "pub mod csm {",
            "pub mod lunar_module {",
            '#[sysml::part(mult = "5")]',
            "interface = ApolloMiniStagingCmdLink",
            'tbd = "S-band modulation TBD"',
            "pub struct ApolloMiniMissionSystem {",
        ]:
            self.assertIn(needle, rust)


if __name__ == "__main__":
    unittest.main()
