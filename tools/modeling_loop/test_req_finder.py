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

            # An Archive folder marks superseded; a draft is still the material
            self.assertTrue(by_key["NVWK-00012"]["superseded"])
            self.assertFalse(by_key["NVWK-00013"]["superseded"])

            # Ranking: non-superseded work-item IDs first, then obligation passages, then superseded last
            keys = [it["key"] for it in items]
            self.assertEqual(keys[0], "NVWK-10054")
            self.assertLess(keys.index("NVWK-00013"), keys.index(qual["key"]))
            self.assertLess(keys.index(qual["key"]), keys.index("NVWK-00012"))
            self.assertLess(keys.index(num["key"]), keys.index("NVWK-00012"))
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

            # not_a_requirement is refused for a passage that says `shall`, whatever --about says
            for about in ("informational background", "no model element yet", "qualitative"):
                err = harvest.check("not_a_requirement", "Current.md:9", parsed, wiki, about=about, kind="req",
                                    passage=harvest.item_passage(wiki, "Current.md:9"))
                self.assertIn("shall", err)
            # ... and allowed for a passage without `shall` (`is responsible for` alone does not oblige)
            self.assertEqual(harvest.check("not_a_requirement", "Current.md:7", parsed, wiki, kind="req",
                                           about="background",
                                           passage=harvest.item_passage(wiki, "Current.md:7")), "")
            # A missing component or no numbers is not a reason the tool polices: it needs the passage
            self.assertEqual(harvest.check("out_of_scope", "Current.md:9", parsed, wiki, kind="req",
                                           about="ground station enclosure"), "")
            # out_of_scope that names an element of the model is refused
            self.assertIn("in scope", harvest.check("out_of_scope", "Current.md:9", parsed, wiki, kind="req",
                                                    about="the lander enclosure"))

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

            r_shall = subprocess.run(
                cli + ["--path", "Current.md", "--line", "9", "--item", "Current.md:9", "--kind", "req",
                       "--decision", "not_a_requirement", "--about", "informational background"],
                capture_output=True, text=True,
            )
            self.assertNotEqual(r_shall.returncode, 0)
            self.assertIn("shall", r_shall.stderr)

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

    def test_default_and_project_id_patterns(self):
        ids = req_finder.extract_work_ids
        self.assertEqual(ids("[SRS015] The vehicle shall glide."), ["SRS015"])
        self.assertEqual(ids("FRS-13.2.2.3 and LSP-REQ-317.01"), ["FRS-13.2.2.3", "LSP-REQ-317.01"])
        self.assertEqual(ids("ISO-9001, MIL-STD-810, SAE-J1939"), [])
        self.assertEqual(ids("(3.1.16) The crew shall egress."), [])
        # a project's own scheme replaces the defaults; the first group is the ID
        self.assertEqual(ids("R157 5.2.3.3 The system shall warn.", [r"\b(R157 \d+(?:\.\d+)+)"]), ["R157 5.2.3.3"])
        self.assertEqual(ids("REQ-1-SRD-0150 shall hold.", [r"\b(REQ-\d+-[A-Z]+-\d+)\b"]), ["REQ-1-SRD-0150"])

    def test_superseded_needs_an_explicit_marker(self):
        pages = {
            "Draft_Interfaces.md": "# Interfaces\n\nIF-0101: The bus shall carry telemetry.\n",
            "ArchiveManager.md": "# Archive manager\n\nAM-0201: The archive manager shall keep logs.\n",
            "old/Archived/Spec.md": "# Spec\n\nOLD-0301: The pump shall start.\n",
            "Status.md": "# Spec\n\nStatus: Superseded\n\nST-0401: The valve shall close.\n",
        }
        with tempfile.TemporaryDirectory() as td:
            model, wiki = self._setup(Path(td), pages, EMPTY_MODEL)
            sup = {it["key"]: it["superseded"] for it in req_finder.find(model, wiki, top=None)["items"]}
            self.assertEqual(sup, {"IF-0101": False, "AM-0201": False, "OLD-0301": True, "ST-0401": True})

    def test_survey_and_section_batches(self):
        pages = {
            "Spec.md": (
                "# Spec\n\n## Flight\n\n[SRS015] The vehicle shall glide.\n\n[SRS016] The vehicle shall land.\n\n"
                "## Ground\n\n5.2.1 The ground crew shall tow the vehicle with a standard tug.\n\n"
                "5.2.2 The ground crew shall inspect the vehicle after each landing.\n"
            ),
            "Archive/Old.md": "# Old\n\nOLD-0001: The legacy unit shall draw 10 W.\n",
        }
        with tempfile.TemporaryDirectory() as td:
            model, wiki = self._setup(Path(td), pages, EMPTY_MODEL)
            sv = req_finder.survey(wiki)
            self.assertEqual((sv["total"], sv["with_id"], sv["obligation_only"], sv["superseded"]), (5, 3, 2, 1))
            self.assertEqual({p["prefix"]: p["count"] for p in sv["id_prefixes"]}, {"SRS": 2, "OLD": 1})
            # numbered clauses the ID patterns miss show up as a shape to give with --id-pattern
            self.assertEqual(sv["leading_tokens"][0], {"shape": "9.9.9", "count": 2})
            self.assertEqual(sv["obligation_words"]["shall"], 5)
            # ... and with that pattern they become IDs
            sv2 = req_finder.survey(wiki, [r"\[([A-Z]{2,8}\d{2,6})\]", r"^\s*(\d+(?:\.\d+){2,})\s"])
            self.assertEqual(sv2["with_id"], 4)
            # a batch: one section at a time
            flight = req_finder.find(model, wiki, top=None, section="Flight")["items"]
            self.assertEqual(sorted(it["key"] for it in flight), ["SRS015", "SRS016"])
            cli = subprocess.run([sys.executable, str(HERE / "req_finder.py"), "--survey", str(wiki)],
                                 capture_output=True, text=True)
            self.assertEqual(cli.returncode, 0, cli.stderr)
            self.assertIn("Spec.md: 2 / 2 / 0 / 2", cli.stdout)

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
