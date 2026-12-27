from copy import deepcopy
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from golden import measure


class AnnotationTests(unittest.TestCase):
    def test_cli_regression_and_invalid_data_do_not_emit_private_fields(self):
        question = dict(number="c" * 64, stem="d" * 64,
                        pictures=[dict(field=0, page=1, rect=[80, 90, 430, 540])])
        data = dict(version=1, questions=[question])
        with TemporaryDirectory() as d:
            ref, run, base = [Path(d, directory) for directory in ("ref", "run", "base")]
            for folder in (ref, run, base):
                folder.mkdir()
                for n in range(10):
                    (folder / f"{n:02}.json").write_text(json.dumps(data), encoding="utf-8")

            def compare():
                return subprocess.run([sys.executable, str(Path(__file__).with_name("golden.py")),
                                       str(ref), str(run), "--baseline", str(base)],
                                      capture_output=True, text=True, timeout=15)

            result = compare()
            self.assertEqual(result.returncode, 0)
            self.assertFalse(json.loads(result.stdout)["regression"])
            path = run / "01.json"
            question["pictures"] = []
            path.write_text(json.dumps(data), encoding="utf-8")
            result = compare()
            self.assertEqual(result.returncode, 1)
            report = json.loads(result.stdout)
            self.assertTrue(report["regression"])
            self.assertEqual(report["candidate"]["miss_rate"], .1)
            self.assertEqual(report["baseline"]["first_pass"], 1.)
            question["answer"] = "mock-sensitive-answer"
            path.write_text(json.dumps(data), encoding="utf-8")
            result = compare()
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(result.stdout)
            self.assertNotIn(question["answer"], result.stderr)

    def test_ambiguous_numbers_and_invalid_geometry(self):
        q = dict(number="1" * 64, stem="2" * 64,
                 pictures=[dict(field=0, page=1, rect=[10, 10, 40, 50])])
        with TemporaryDirectory() as d:
            ref, run = [Path(d, directory) for directory in ("ref", "run")]
            ref.mkdir()
            run.mkdir()

            def save(folder, items, version=1):
                (folder / "test.json").write_text(
                    json.dumps(dict(version=version, questions=items)), encoding="utf-8")

            save(ref, [q])
            save(run, [q, q])
            self.assertEqual(measure(ref, run).numbered, 0)
            save(ref, [q, q])
            with self.assertRaises(ValueError):
                measure(ref, run)
            save(ref, [q])
            save(run, [q], version=True)
            with self.assertRaises(ValueError):
                measure(ref, run)
            for rect in ([1, 3, 5, 1001], [1, 3, 1, 8], [False, 1, 9, 94]):
                q["pictures"][0]["rect"] = rect
                save(run, [q])
                with self.assertRaises(ValueError):
                    measure(ref, run)

    def test_comparison_and_failure_detection(self):
        def picture(field, rect):
            return dict(field=field, rect=rect, page=1)

        question = dict(number="c" * 64, stem="d" * 64, pictures=[
            picture(1, [10, 100, 210, 300]), picture(1, [300, 100, 500, 300]),
            picture(2, [100, 500, 400, 800])])
        data = dict(version=1, questions=[question, dict(number="f" * 64, stem="a" * 64, pictures=[])])
        with TemporaryDirectory() as d:
            ref, run = [Path(d, directory) for directory in ("ref", "run")]
            for folder in (ref, run):
                folder.mkdir()
                (folder / "01.json").write_text(json.dumps(data), encoding="utf-8")
            perfect = measure(ref, run)
            self.assertEqual(perfect.report()["first_pass"], 1.)
            self.assertEqual(perfect.report()["additional_figures"], 0)
            changed = deepcopy(data)
            changed["questions"].pop()
            q = changed["questions"][0]
            q["stem"] = "0" * 64
            q["pictures"][1]["rect"][2] -= 40
            q["pictures"][2]["field"] = 1
            q["pictures"].reverse()
            path = run / "01.json"
            path.write_text(json.dumps(changed), encoding="utf-8")
            bad = measure(ref, run)
            self.assertEqual((bad.first, bad.clipped, bad.missed, bad.extra), (1, 1, 1, 1))
            self.assertEqual(bad.report()["number_coverage"], .5)
            self.assertTrue(bad.worse_than(perfect))
            self.assertFalse(perfect.worse_than(bad))
            q["rubric"] = "not part of this format"
            path.write_text(json.dumps(changed), encoding="utf-8")
            with self.assertRaises(ValueError):
                measure(ref, run)
            (ref / "02.json").write_text(json.dumps(data), encoding="utf-8")
            with self.assertRaises(ValueError):
                measure(ref, run)


if __name__ == "__main__":
    unittest.main()
