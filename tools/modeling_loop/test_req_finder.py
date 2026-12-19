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

    def test_a_req_decision_closes_its_passage_whatever_the_item_text(self):
        """The modeler logs a passage with --path/--line and its own --item words (`should`, a fragment of the
        sentence), not req_finder's key: the decision must still close the candidate, or the ratchet keeps
        counting it open and rejects every round."""
        with tempfile.TemporaryDirectory() as td:
            tmp = Path(td)
            model_path, wiki = self._setup(tmp, POLARION_WIKI, EMPTY_MODEL)
            log = tmp / "gap_decisions.jsonl"
            before = req_finder.find(model_path, wiki)
            qual = next(it for it in before["items"] if "safety supervisor" in it["text"])
            r = subprocess.run(
                [sys.executable, str(HERE / "harvest.py"), "decide", "--log", str(log), "--model", str(model_path),
                 "--wiki", str(wiki), "--path", qual["path"], "--line", str(qual["line"]), "--kind", "req",
                 "--item", "safety", "--decision", "not_a_requirement", "--about", "background"],
                capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr)
            after = req_finder.find(model_path, wiki, log_path=log)
            self.assertNotIn(qual["key"], {it["key"] for it in after["items"]})
            self.assertEqual(after["summary"]["decided"], 1)
            self.assertEqual(after["summary"]["open"], before["summary"]["open"] - 1)
            # reopening the decision opens the passage again
            d = next(v for k, v in harvest.read_log(log).items() if k.startswith("reqat:"))
            with log.open("a", encoding="utf-8") as f:
                f.write(json.dumps({"id": d["id"], "decision": "reopened"}) + "\n")
            self.assertEqual(req_finder.find(model_path, wiki, log_path=log)["summary"]["open"],
                             before["summary"]["open"])

    def test_the_month_may_is_not_the_modal_verb(self):
        self.assertIsNone(req_finder.OBLIGATION_SENT.search("It was deployed on May 27th, 2024."))
        self.assertIsNone(req_finder.OBLIGATION_SENT.search("Launch slipped to May 2025."))
        self.assertIsNotNone(req_finder.OBLIGATION_SENT.search("The radio may transmit only above 400 km."))
        self.assertIsNotNone(req_finder.OBLIGATION_SENT.search("The card may not exceed 2 W."))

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

    def test_short_ids_and_wide_wording(self):
        self.assertEqual(req_finder.extract_work_ids("REQ-7: If no results are found it will display a message."),
                         ["REQ-7"])
        self.assertEqual(req_finder.extract_work_ids("FR-1 and NFR3, but not MP-3"), ["FR-1", "NFR3"])
        pages = {"Spec.md": (
            "# Spec\n\n"
            "At the main title screen, the user will be able to view a general help screen.\n\n"
            "Users should be able to filter acquisitions by date and by supplier name.\n\n"
            "Changes to calculated ratings are prohibited except for privileged users.\n\n"
            "The tool needs to export every report as a comma separated file.\n\n"
            "The bridge was built in 1932 and carries two lanes of traffic.\n"
        )}
        with tempfile.TemporaryDirectory() as td:
            model, wiki = self._setup(Path(td), pages, EMPTY_MODEL)
            items = req_finder.find(model, wiki, top=None)["items"]
            texts = " | ".join(it["text"] for it in items)
            self.assertEqual(len(items), 4, texts)
            self.assertNotIn("1932", texts)

    def test_strength_hints(self):
        hint = req_finder.strength_hint
        # a tag or priority field on the item wins over the verb
        self.assertEqual(hint("(O) 6.3.4 The weight of the radio should not exceed 250g.")[0], "option")
        self.assertEqual(hint("(M) 7.5.7 The radio user shall be protected against hazards.")[0], "required")
        self.assertEqual(hint("Program the vehicles with mission data prior to launch. Threshold")[0], "required")
        self.assertEqual(hint("Priority: Medium. The system shall log every login.")[0], "goal")
        self.assertEqual(hint("As a goal, the interfaces shall allow a second sensor.")[0], "goal")
        # then what the page says its verbs mean
        npac = req_finder.page_definitions(
            'Use of the terms "is," "will," or "should" in this document is intended to identify guidance or '
            'preference. Statements annotated in this manner are to be treated as informative.')
        self.assertEqual(npac.get("will"), "goal")
        self.assertEqual(hint("The system will log every login.", npac), ("goal", "this page defines `will` as goal"))
        cds = req_finder.page_definitions(
            "1.6.1 Shall is used to denote requirements that must be met and will need formal verification. "
            "1.6.3 Will is used to denote a situation that is going to happen regardless of inputs from the developer.")
        self.assertEqual(cds, {"shall": "required", "will": "assumption"})
        rfc = req_finder.page_definitions('The key words "MUST" and "MAY" are to be interpreted as in RFC 2119.')
        self.assertEqual(rfc["may"], "option")
        # then the verb; `may not` and no verb are for the modeler
        self.assertEqual(hint("The display will show the time.")[0], "required")
        self.assertIn("subject", hint("The display will show the time.")[1])
        self.assertEqual(hint("The operator may export the log.")[0], "option")
        self.assertEqual(hint("Users with status-only level may not issue commands.")[0], "ambiguous")
        self.assertEqual(hint("REQ-33: When a TAN is used, it expires automatically.")[0], "unknown")

    def test_survey_counts_strengths_definitions_and_design_material(self):
        pages = {"Spec.md": (
            "# Spec\n\n## Language\n\n"
            'Use of the terms "is," "will," or "should" in this document is intended to identify guidance.\n\n'
            "## Requirements\n\n"
            "The gateway shall forward every message within 2 s.\n\n"
            "The gateway will retry a failed message once.\n\n"
            "## Design\n\n"
            "The gateway consists of a receiver, a queue and a sender, each running as its own process.\n\n"
            "| Decision | Choice |\n|---|---|\n| Queue | persistent, on local disk |\n"
        )}
        with tempfile.TemporaryDirectory() as td:
            model, wiki = self._setup(Path(td), pages, EMPTY_MODEL)
            sv = req_finder.survey(wiki)
            pg = sv["pages"][0]
            self.assertEqual(pg["definitions"], {"is": "goal", "will": "goal", "should": "goal"})
            self.assertEqual(sv["strength_hints"], {"required": 1, "goal": 1})
            self.assertGreaterEqual(pg["design"], 2)

    def test_unconnected_requirements(self):
        model_text = """package P {
    part def Gateway {
        doc /* G. */
        satisfy requirement : Forward;
    }
    part def Sender {
        doc /* S. */
        satisfy requirement : Reqs::Order;
        satisfy requirement r5 : Reqs::Ack;
    }
    part def Queue {
        doc /* TBD: abstract until the design section describes it. */
    }
    requirement def <'R-1'> Forward {
        doc /* Source: Spec.md (line 5): "shall forward" */
    }
    requirement def <'R-2'> Persist {
        doc /* Source: Spec.md (line 7): "shall persist" */
    }
    requirement def <'R-3'> Retry {
        doc /* Source: Spec.md (line 9): "will retry"
Strength: info (this page defines `will` as info) */
    }
    requirement def <R-5> Ack {
        doc /* Source: Spec.md (line 13): "shall acknowledge" */
    }
    requirement def <'R-4'> Order {
        doc /* Source: Spec.md (line 11): "shall keep order" */
        subject q : Queue;
    }
}
"""
        loose = req_finder.unconnected(model_text)
        self.assertEqual([r["name"] for r in loose], ["Persist"])
        reqs = req_finder.parse_requirements(model_text)
        self.assertEqual({r["name"]: r["strength"] for r in reqs}["Retry"], "info")

    def test_logic_summary(self):
        src = '''
#[sysml::package(name = "P")]
#[sysml::logic_rule(id = "one_successor", "next(C, F, A) && next(C, F, B) && A != B => false")]
#[sysml::logic_fact(id = "F1", "config(quadruplex)")]
pub mod p {
    #[sysml::requirement(id = "R1")]
    #[sysml::require_logic("next(quadruplex, fcp_fault, triplex)")]
    pub struct A;
    #[sysml::requirement(id = "R2")]
    #[sysml::require_logic(
        "halts_on_mpe_failure(mpcc)"
    )]
    pub struct B;
    #[sysml::requirement(id = "R3")]
    #[sysml::require_logic("degraded(X) => alarm(X)")]
    pub struct C;
    #[sysml::requirement(id = "R4")]
    #[sysml::require_logic("provides_api(scheduler, install_task)")]
    pub struct D;
    #[sysml::requirement(id = "R5")]
    #[sysml::require_logic("mode(ne, isync)")]
    pub struct E;
}
#[sysml::logic_rule(id = "rename", "provides_api(X, Y) => provides(X, Y)")]
#[sysml::logic_rule(id = "via", "in_mode(P, M) => mode(P, M)")]
#[sysml::logic_rule(id = "one_mode", "mode(P, A) && mode(P, B) && A != B => false")]
'''
        lg = req_finder.logic_summary(src)
        self.assertEqual((lg["statements"], lg["rules"], lg["facts"], lg["relations"]), (5, 5, 1, 6))
        # a renaming rule checks nothing; a constraint (or a rule feeding one) does
        self.assertEqual(lg["unchecked"], ["halts_on_mpe_failure(mpcc)", "provides_api(scheduler, install_task)"])

    def test_propose_constraints(self):
        src = '''
#[sysml::package(name = "P")]
#[sysml::logic_rule(id = "one_mode", "mode(P, A) && mode(P, B) && A != B => false")]
pub mod p {
    #[sysml::requirement(id = "R1")]
    #[sysml::require_logic("executes_on(cbit, fcp_group)")]
    pub struct A;
    #[sysml::requirement(id = "R2")]
    #[sysml::require_logic("executes_on(ftss, powerpc)")]
    pub struct B;
    #[sysml::requirement(id = "R3")]
    #[sysml::require_logic("provides_api(scheduler, install_task)")]
    pub struct C;
    #[sysml::requirement(id = "R4")]
    #[sysml::require_logic("provides_api(scheduler, mode_change_alert)")]
    pub struct D;
    #[sysml::requirement(id = "R5")]
    #[sysml::require_logic("provides(time_services, utility_timer)")]
    pub struct E;
    #[sysml::requirement(id = "R6")]
    #[sysml::require_logic("mode(ne, isync)")]
    pub struct F;
}
'''
        pr = req_finder.propose_constraints(src)
        by = {c["relation"]: c for c in pr["single_valued"]}
        self.assertEqual(set(by), {"executes_on", "provides_api"})  # mode is constrained; provides used once
        self.assertEqual(by["executes_on"]["rule"], "executes_on(X1, A) && executes_on(X1, B) && A != B => false")
        self.assertEqual(by["executes_on"]["checks"], ["R1", "R2"])
        self.assertEqual(by["executes_on"]["clashes"], [])
        # two values for one subject: shown, so the modeler sees the rule is false (or a real contradiction)
        self.assertEqual(by["provides_api"]["clashes"],
                         [{"subject": "scheduler", "values": {"install_task": ["R3"], "mode_change_alert": ["R4"]}}])
        self.assertEqual(pr["merge"], [{"stem": "provides", "relations": ["provides", "provides_api"]}])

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


NUMERIC_SRC = """
/// Source: Spec.md (line 10): "The FTPP shall (3.1.16) remove a faulty computer within 60 milliseconds."
#[sysml::requirement(id = "FTPP 3.1.16", strength = "required", strength_evidence = "shall")]
#[sysml::tbd(reason = "prose")]
#[sysml::rationale("Source: Spec.md (line 10): The FTPP shall (3.1.16) remove a faulty computer within 60 milliseconds.")]
pub struct Ftpp3_1_16 {}
#[sysml::requirement(id = "FTPP 3.4.1.2.8", strength = "required", strength_evidence = "shall")]
#[sysml::tbd(reason = "prose")]
#[sysml::rationale("Source: Spec.md (line 12): The FCP shall wait at least 2.5 seconds; it reports at 50 Hz.")]
pub struct Ftpp3_4_1_2_8 {}
#[sysml::requirement(id = "FTPP 3.3.10.7", strength = "required", strength_evidence = "shall")]
#[sysml::tbd(reason = "prose")]
#[sysml::rationale("Source: Spec.md (line 14): The MET shall have a resolution of 20 msec.")]
pub struct Ftpp3_3_10_7 {}
#[sysml::requirement(id = "FTPP 3.9", strength = "required", strength_evidence = "shall")]
#[sysml::tbd(reason = "prose")]
#[sysml::rationale("Source: Spec.md (line 16): The FCP shall log every fault.")]
pub struct Ftpp3_9 {}
#[sysml::requirement(id = "SRS208", strength = "required", strength_evidence = "shall")]
#[sysml::rationale("Source: Spec.md (line 18): within 60 milliseconds.")]
#[sysml::require_constraint(measured <= limit)]
pub struct Srs208 {}
"""


def test_numeric_tbds_find_stated_bounds_and_write_the_struct():
    items = {it["id"]: it for it in req_finder.numeric_tbds(NUMERIC_SRC)}
    # no quantity (3.9) and an already-constrained requirement (SRS208) are not listed
    assert set(items) == {"FTPP 3.1.16", "FTPP 3.4.1.2.8", "FTPP 3.3.10.7"}
    b = items["FTPP 3.1.16"]["bound"]
    assert (b["cmp"], b["default"], b["unit"], b["phrase"]) == ("<=", "60.0 * MS", "s", "within 60 milliseconds")
    two = items["FTPP 3.4.1.2.8"]
    assert [q["cmp"] for q in two["quantities"]] == [">=", "="] and two["bound"]["default"] == "2.5"
    assert two["quantities"][1]["unit"] == "Hz"
    assert items["FTPP 3.3.10.7"]["bound"]["cmp"] == "="
    us = req_finder._quantities("no longer than 200 microseconds, then 327.68 usecs")
    assert [q["default"] for q in us] == ["0.0002", "0.00032768"] and us[0]["cmp"] == "<="
    snip = req_finder.numeric_snippet(items["FTPP 3.1.16"])
    assert "#[sysml::require_constraint(measured <= limit)]" in snip and "pub struct Ftpp3_1_16 {" in snip
    assert '/// Source: Spec.md (line 10): "within 60 milliseconds"' in snip
    assert '#[sysml::attr(default = 60.0 * MS, unit = "s")]' in snip
    assert "measured >= minimum" in req_finder.numeric_snippet(two)
    assert "choose the comparison" in req_finder.numeric_snippet(items["FTPP 3.3.10.7"])


def test_write_bounds_rewrites_the_judged_structs(tmp_path):
    (tmp_path / "src").mkdir()
    f = tmp_path / "src" / "requirements.rs"
    f.write_text(NUMERIC_SRC.replace("pub struct Ftpp3_1_16 {}", "#[derive(Debug, Clone, Copy)]\npub struct Ftpp3_1_16 {}"))
    res = req_finder.write_bounds(tmp_path, ["Ftpp3_1_16", "Ftpp3_3_10_7", "Ftpp3_4_1_2_8", "Ftpp3_9", "Ftpp3_3_10_7:=="])
    assert res["written"] == ["Ftpp3_1_16", "Ftpp3_4_1_2_8"]
    why = dict(res["refused"])
    assert "give the comparison" in why["Ftpp3_3_10_7"] and "states a bound" in why["Ftpp3_9"]
    assert "<= or >=" in why["Ftpp3_3_10_7:=="]
    assert req_finder.write_bounds(tmp_path, ["Ftpp3_3_10_7:<="])["written"] == ["Ftpp3_3_10_7:<="]
    src = f.read_text()
    assert src.count("sysml::tbd") == 1  # only the requirement with no number keeps its TBD
    blk = src[src.index('id = "FTPP 3.1.16"'):src.index('id = "FTPP 3.4.1.2.8"')]
    assert "#[sysml::require_constraint(measured <= limit)]" in blk and "#[derive(Debug, Clone, Copy)]\npub struct Ftpp3_1_16 {\n" in blk
    assert '#[sysml::attr(default = 60.0 * MS, unit = "s")]' in blk and "pub measured: Quantity<f64>," in blk
    assert "measured >= minimum" in src and "pub struct Ftpp3_3_10_7 {\n" in src
    assert req_finder.numeric_tbds(src) == []
