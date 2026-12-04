"""Stdlib-only unit tests for tools/trace_watch.py."""

from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import trace_watch  # noqa: E402


class TestTraceWatch(unittest.TestCase):
    def test_tracks_model_and_common_parts_ignores_target_and_records_diffs(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            model_dir = root / "my_model"
            common_dir = root / "common_parts"
            (model_dir / "src").mkdir(parents=True)
            (model_dir / "target").mkdir(parents=True)
            (common_dir / "src").mkdir(parents=True)

            m_file = model_dir / "src" / "lib.rs"
            c_file = common_dir / "src" / "bus.rs"
            ignored = model_dir / "target" / "generated.rs"

            m_file.write_text("pub struct Ecu {}\n", encoding="utf-8")
            ignored.write_text("// ignored\n", encoding="utf-8")

            s0 = trace_watch.scan_roots([model_dir, common_dir])
            self.assertEqual(len(s0), 1)
            self.assertIn(str(m_file.resolve()), s0)

            # No change -> zero events
            self.assertEqual(trace_watch.compute_diff_events(s0, trace_watch.scan_roots([model_dir, common_dir]), level=3), [])

            # Modify model file + create common-parts file + modify ignored target file
            m_file.write_text("pub struct Ecu { pub power_w: f64 }\n", encoding="utf-8")
            c_file.write_text("pub struct CanBus {}\n", encoding="utf-8")
            ignored.write_text("// changed but ignored\n", encoding="utf-8")

            s1 = trace_watch.scan_roots([model_dir, common_dir])
            evs = trace_watch.compute_diff_events(s0, s1, level=3)
            by_rel = {e["rel_path"]: e for e in evs}
            self.assertEqual(set(by_rel), {"src/lib.rs", "src/bus.rs"})
            self.assertEqual(by_rel["src/lib.rs"]["event"], "file_modified")
            self.assertIn("+pub struct Ecu { pub power_w: f64 }", by_rel["src/lib.rs"]["diff"])
            self.assertEqual(by_rel["src/bus.rs"]["event"], "file_created")
            self.assertEqual(by_rel["src/bus.rs"]["lines_added"], 1)

            # Delete common-parts file
            c_file.unlink()
            s2 = trace_watch.scan_roots([model_dir, common_dir])
            evs2 = trace_watch.compute_diff_events(s1, s2, level=3)
            self.assertEqual(len(evs2), 1)
            self.assertEqual(evs2[0]["event"], "file_deleted")
            self.assertEqual(evs2[0]["rel_path"], "src/bus.rs")


if __name__ == "__main__":
    unittest.main()
