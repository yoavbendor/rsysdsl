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


if __name__ == "__main__":
    unittest.main()
