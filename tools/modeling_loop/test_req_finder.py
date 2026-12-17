"""Tests for req_finder.py and requirement dispositions in harvest.py.

Compatible with pytest, `python3 -m unittest`, and direct `python3 test_req_finder.py`.
"""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import gap_report as gr  # noqa: E402
import harvest  # noqa: E402
import req_finder  # noqa: E402

CORPORATE_WIKI = HERE / "fixtures" / "corporate_wiki"


POLARION_WIKI = {
    "Current.md": (
        "# System Requirements\n\n"
        "### Power Regulation\n\n"
        "NVWK-10054: The controller shall regulate bus voltage at 24 V. "
        "It shall monitor current continuously. "
        "It shall not exceed 50 W dissipation.\n\n"
        "The safety supervisor is responsible for isolating faulty power rails before downstream damage occurs.\n\n"
        "The enclosure shall withstand an ambient temperature of 65 °C during continuous operation.\n\n"
        "Compliance references: ISO-9001, IEC-61508, IEEE-802, SAE-J1939, MIL-810, RFC-2119, UTF-16, SHA-256, REV-02.\n"
    ),
    "Archive/OldSpec.md": (
        "# Archived Spec\n\n"
        "NVWK-00012: The legacy converter shall deliver 12 V output.\n"
    ),
    "Drafts/DraftSpec.md": (
        "# Draft Spec\n\n"
        "NVWK-00013: The candidate relay must trip within 10 ms.\n"
    ),
}

EMPTY_MODEL = """package P {
    part def Controller {
        doc /* Basic controller. */
    }
}
"""


class ReqFinderTests(unittest.TestCase):
    def _setup(self, tmp: Path, pages: dict[str, str], model_text: str) -> tuple[Path, Path]:
        wiki = tmp / "wiki"
        for rel, body in pages.items():
            p = wiki / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(body, encoding="utf-8")
        model = tmp / "model.sysml"
        model.write_text(model_text, encoding="utf-8")
        return model, wiki

    def test_polarion_multi_obligation_and_ranking(self):
        with tempfile.TemporaryDirectory() as td:
            model, wiki = self._setup(Path(td), POLARION_WIKI, EMPTY_MODEL)
            res = req_finder.find(model, wiki, top=50)
            s = res["summary"]
            items = res["items"]
            by_key = {it["key"]: it for it in items}

            # Standard/spec prefixes must be ignored
            for bad in ("ISO-9001", "IEC-61508", "IEEE-802", "SAE-J1939", "MIL-810",
                        "RFC-2119", "UTF-16", "SHA-256", "REV-02"):
                self.assertNotIn(bad, by_key)

            # NVWK-10054 has 3 obligation sentences and a number
            nvwk = by_key["NVWK-10054"]
            self.assertEqual(nvwk["obligations"], 3)
            self.assertTrue(nvwk["has_number"])
            self.assertFalse(nvwk["superseded"])
            self.assertEqual(nvwk["status"], "open")

            # Qualitative "is responsible for" passage with no number and no modeled component
            qual = next(it for it in items if "safety supervisor" in it["text"])
            self.assertIsNone(qual["id"])
            self.assertFalse(qual["has_number"])
            self.assertEqual(qual["obligations"], 1)
            self.assertFalse(qual["superseded"])

            # Numeric unnumbered passage
            num = next(it for it in items if "65 °C" in it["text"])
            self.assertIsNone(num["id"])
            self.assertTrue(num["has_number"])

            # Archive and Draft pages marked superseded
            self.assertTrue(by_key["NVWK-00012"]["superseded"])
            self.assertTrue(by_key["NVWK-00013"]["superseded"])

            # Ranking: non-superseded work-item IDs first, then obligation passages, then superseded last
            keys = [it["key"] for it in items]
            self.assertEqual(keys[0], "NVWK-10054")
            self.assertLess(keys.index(qual["key"]), keys.index("NVWK-00012"))
            self.assertLess(keys.index(num["key"]), keys.index("NVWK-00013"))
            self.assertEqual(s["open"], len(items))
            self.assertEqual(s["open_work_items"], 3)

    def test_heading_work_item_grouping_and_cited_boost(self):
        pages = {
            "Cited.md": (
                "# Cited\n\n"
                "Controller rated at 45 W.\n\n"
                "### SYS-101 Surge\n\n"
                "The unit shall survive 40 V.\n\n"
                "It shall recover within 100 ms.\n"
            ),
            "Uncited.md": (
                "# Uncited\n\n"
                "### SYS-102 Ripple\n\n"
                "The unit shall limit ripple to 50 mV.\n\n"
                "It shall filter switching noise.\n"
            ),
        }
        model_text = """package P {
    part def Controller {
        attribute power : Real default 45.0 [W] {
            doc /* Source: Cited.md (line 3): "Controller rated at 45 W." */
        }
    }
}
"""
        with tempfile.TemporaryDirectory() as td:
            model, wiki = self._setup(Path(td), pages, model_text)
            res = req_finder.find(model, wiki)
            keys = [it["key"] for it in res["items"]]
            self.assertEqual(keys, ["SYS-101", "SYS-102"])
            self.assertEqual(res["items"][0]["obligations"], 2)
            self.assertTrue(res["items"][0]["cited"])
            self.assertFalse(res["items"][1]["cited"])

    def test_modeled_exact_split_and_id_drift(self):
        with tempfile.TemporaryDirectory() as td:
            tmp = Path(td)
            # 1. Exact ID preserved
            exact_sysml = """package P {
    requirement def <'NVWK-10054'> PowerRegulation {
        doc /* Source: Current.md (line 5): "NVWK-10054: The controller shall regulate bus voltage at 24 V." */
    }
}
"""
            model, wiki = self._setup(tmp, POLARION_WIKI, exact_sysml)
            res = req_finder.find(model, wiki, include_all=True)
            nvwk = next(it for it in res["items"] if it["key"] == "NVWK-10054")
            self.assertEqual(nvwk["status"], "modeled")
            self.assertTrue(nvwk["modeled_original_id"])
            self.assertEqual(res["summary"]["modeled_original_id"], 1)
            self.assertEqual(res["summary"]["id_drifted"], 0)

            # 2. Split IDs NVWK-10054a / NVWK-10054b also count as preserving NVWK-10054;
            #    REQ-100 must NOT falsely match REQ-10.
            split_pages = {
                "Reqs.md": (
                    "# Reqs\n\n"
                    "NVWK-10054: The unit shall regulate 24 V and monitor current.\n\n"
                    "REQ-10: The sensor shall report every 10 ms.\n"
                )
            }
            split_sysml = """package P {
    requirement def <'NVWK-10054a'> VoltageReg {
        doc /* Part A */
    }
    requirement def <'NVWK-10054b'> CurrentMon {
        doc /* Part B */
    }
    requirement def <'REQ-100'> UnrelatedReq {
        doc /* Different ID */
    }
}
"""
            with tempfile.TemporaryDirectory() as td2:
                m2, w2 = self._setup(Path(td2), split_pages, split_sysml)
                res2 = req_finder.find(m2, w2, include_all=True)
                nvwk2 = next(it for it in res2["items"] if it["key"] == "NVWK-10054")
                req10 = next(it for it in res2["items"] if it["key"] == "REQ-10")
                self.assertEqual(nvwk2["status"], "modeled")
                self.assertTrue(nvwk2["modeled_original_id"])
                self.assertEqual(req10["status"], "open")

            # 3. ID-drift detection: cited under <'REQ-99'>
            drift_sysml = """package P {
    requirement def <'REQ-99'> RenamedPowerReq {
        doc /* Source: Current.md (line 5): "NVWK-10054: The controller shall regulate bus voltage at 24 V." */
    }
    requirement def QualitativeSafety {
        doc /* Source: Current.md (line 7): "The safety supervisor is responsible for isolating faulty power rails" */
    }
}
"""
            model.write_text(drift_sysml, encoding="utf-8")
            res3 = req_finder.find(model, wiki)
            self.assertEqual(res3["summary"]["id_drifted"], 1)
            self.assertEqual(len(res3["id_drifted_items"]), 1)
            drifted = res3["id_drifted_items"][0]
            self.assertEqual(drifted["id"], "NVWK-10054")
            self.assertEqual(drifted["status"], "id_drifted")
            self.assertIn("<'REQ-99'> RenamedPowerReq", drifted["drifted_to"])
            # Unnumbered qualitative requirement was matched by Source: (path, line) within +-2 lines
            self.assertFalse(any("safety supervisor" in it["text"] for it in res3["items"]))
            self.assertEqual(res3["summary"]["modeled"], 1)
            self.assertEqual(res3["summary"]["modeled_original_id"], 0)
            # Ranking: non-drifted open obligation (65 C) before id_drifted before superseded
            keys3 = [it["key"] for it in res3["items"]]
            num_key = next(it["key"] for it in res3["items"] if "65 °C" in it["text"])
            self.assertLess(keys3.index(num_key), keys3.index("NVWK-10054"))
            self.assertLess(keys3.index("NVWK-10054"), keys3.index("NVWK-00012"))

    def test_harvest_req_dispositions_and_suppression(self):
        model_text = """package P {
    part def Lander {
        attribute mass : Real default 15000.0 [kg] {
            doc /* Source: Current.md (line 1): "15000 kg" */
        }
    }
    requirement def <'NVWK-10054'> PowerRegulation {
        doc /* Source: Current.md (line 5): "NVWK-10054" */
    }
}
"""
        with tempfile.TemporaryDirectory() as td:
            tmp = Path(td)
            model_path, wiki = self._setup(tmp, POLARION_WIKI, model_text)
            parsed = gr.parse_model(model_text)
            log = tmp / "gap_decisions.jsonl"

            # Direct check(): modeled --req succeeds when present, fails when absent
            self.assertEqual(harvest.check("modeled", "NVWK-10054", parsed, wiki, req="NVWK-10054"), "")
            self.assertEqual(harvest.check("duplicate", "NVWK-10054", parsed, wiki, req="PowerRegulation"), "")
            self.assertNotEqual(harvest.check("modeled", "NVWK-99999", parsed, wiki, req="NVWK-99999"), "")

            # Excuses rejected for not_a_requirement and out_of_scope (kind="req")
            for bad_about in (
                "no model element yet",
                "qualitative, no numeric value",
                "missing component in architecture",
                "not in the model",
                "non-numeric wording",
            ):
                err1 = harvest.check("not_a_requirement", "NVWK-00012", parsed, wiki, about=bad_about)
                err2 = harvest.check("out_of_scope", "Current.md:7", parsed, wiki, about=bad_about, kind="req")
                self.assertIn("require_logic", err1)
                self.assertIn("require_logic", err2)

            # Backward-compat: value out_of_scope still works
            self.assertEqual(harvest.check("out_of_scope", "7.2 V", parsed, wiki, about="ground station dish"), "")
            self.assertNotEqual(harvest.check("out_of_scope", "7.2 V", parsed, wiki, about="the lander mass"), "")

            # CLI rejections
            cli = [sys.executable, str(HERE / "harvest.py"), "decide", "--log", str(log), "--model", str(model_path),
                   "--wiki", str(wiki)]
            r_absent = subprocess.run(
                cli + ["--id", "abc123", "--item", "NVWK-99999", "--decision", "modeled", "--req", "NVWK-99999"],
                capture_output=True, text=True,
            )
            self.assertNotEqual(r_absent.returncode, 0)

            r_excuse1 = subprocess.run(
                cli + ["--id", "abc123", "--item", "Current.md:7", "--decision", "not_a_requirement",
                       "--about", "no model element yet"],
                capture_output=True, text=True,
            )
            self.assertNotEqual(r_excuse1.returncode, 0)
            self.assertIn("require_logic", r_excuse1.stderr)

            r_excuse2 = subprocess.run(
                cli + ["--id", "abc124", "--item", "Current.md:7", "--decision", "out_of_scope",
                       "--kind", "req", "--about", "qualitative, no numeric value"],
                capture_output=True, text=True,
            )
            self.assertNotEqual(r_excuse2.returncode, 0)
            self.assertIn("require_logic", r_excuse2.stderr)

            # Valid CLI dispositions: not_a_requirement and superseded
            before = req_finder.find(model_path, wiki)
            qual = next(it for it in before["items"] if "safety supervisor" in it["text"])
            old_req = next(it for it in before["items"] if it["key"] == "NVWK-00012")

            r_ok1 = subprocess.run(
                cli + ["--path", qual["path"], "--line", str(qual["line"]), "--item", qual["key"],
                       "--decision", "not_a_requirement", "--about", "informational background heading"],
                capture_output=True, text=True,
            )
            self.assertEqual(r_ok1.returncode, 0, r_ok1.stderr)

            r_ok2 = subprocess.run(
                cli + ["--path", old_req["path"], "--line", str(old_req["line"]), "--item", old_req["key"],
                       "--decision", "superseded", "--source", "Current.md:3"],
                capture_output=True, text=True,
            )
            self.assertEqual(r_ok2.returncode, 0, r_ok2.stderr)

            # Both are suppressed from req_finder.find(..., log_path=log)
            after = req_finder.find(model_path, wiki, log_path=log)
            after_keys = {it["key"] for it in after["items"]}
            self.assertNotIn(qual["key"], after_keys)
            self.assertNotIn("NVWK-00012", after_keys)
            self.assertEqual(after["summary"]["decided"], 2)

            # Modeled req decision via CLI + recheck reopening when deleted from model
            r_mod = subprocess.run(
                cli + ["--item", "NVWK-00013", "--decision", "modeled", "--kind", "req", "--req", "NVWK-10054"],
                capture_output=True, text=True,
            )
            self.assertEqual(r_mod.returncode, 0, r_mod.stderr)
            self.assertIn("req:nvwk 00013", harvest.read_log(log))
            self.assertEqual(harvest.recheck(log, model_path, wiki), [])

            gone_model = tmp / "gone.sysml"
            gone_model.write_text(EMPTY_MODEL, encoding="utf-8")
            reopened = harvest.recheck(log, gone_model, wiki)
            self.assertEqual(len(reopened), 1)
            self.assertEqual(reopened[0]["item"], "NVWK-00013")
            self.assertNotIn("req:nvwk 00013", harvest.read_log(log))

    def test_corporate_wiki_requirements(self):
        with tempfile.TemporaryDirectory() as td:
            model = Path(td) / "empty.sysml"
            model.write_text(EMPTY_MODEL, encoding="utf-8")
            res = req_finder.find(model, CORPORATE_WIKI, top=50)
            keys = {it["key"] for it in res["items"]}
            for req_id in ("SKID-REQ-001", "SKID-REQ-002", "SKID-REQ-003"):
                self.assertIn(req_id, keys)
            # Also finds the unnumbered Thermal ICD cabinet temperature obligation
            self.assertTrue(any("55 °C" in it["text"] for it in res["items"]))
            # Wide BOM part/drawing numbers without obligations do not pollute requirements
            self.assertNotIn("CS-1001", keys)
            self.assertNotIn("DWG-1001", keys)

            # CLI JSON mode works cleanly
            run = subprocess.run(
                [sys.executable, str(HERE / "req_finder.py"), str(model), str(CORPORATE_WIKI), "--json"],
                capture_output=True, text=True,
            )
            self.assertEqual(run.returncode, 0, run.stderr)
            parsed = json.loads(run.stdout)
            self.assertGreaterEqual(parsed["summary"]["open_work_items"], 3)


if __name__ == "__main__":
    unittest.main()
