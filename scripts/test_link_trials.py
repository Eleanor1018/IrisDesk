"""Offline synthetic checks: python3 -B -m unittest scripts.test_link_trials"""
import csv
from pathlib import Path
import tempfile
import unittest

from scripts import link_trials as trials


class LinkTrialsTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "synthetic.csv"
        trials.init(self.path)
        with self.path.open(encoding="utf-8", newline="") as file:
            self.rows = list(csv.reader(file))

    def report(self, rows):
        with self.path.open("w", encoding="utf-8-sig", newline="") as file:
            csv.writer(file).writerows(rows)
        return trials.summary(self.path)

    def test_empty_sheet_has_four_groups_and_cannot_be_overwritten(self):
        with self.assertRaises(FileExistsError):
            trials.init(self.path)
        self.assertEqual(len(self.rows), 81)
        report = trials.summary(self.path)
        self.assertEqual(report.count("成功 0/0 (—)  缺测 20"), 4)
        self.assertEqual(report.count("需补直连 20"), 2)
        self.assertNotIn("P95", report)

    def test_fallback_failures_and_deleted_rows(self):
        self.rows[1][3:] = ["ipv6", "100", ""]
        self.rows[2][3:] = ["turn-tcp", "300", ""]
        self.rows[3][3:] = ["", "", "ice"]
        self.rows[4][3:] = ["ipv4", "", "first-frame"]
        report = self.report(self.rows[:5])
        self.assertIn("mac-win auto  成功 2/4 (50.0%)  缺测 16", report)
        self.assertIn("直连出画 1  需补直连 19", report)
        self.assertIn("turn-tcp  n=1  首帧中位 300 ms  P95 300 ms", report)
        self.assertIn("失败 first-frame=1 ice=1", report)

    def test_synthetic_samples_never_certify_real_devices(self):
        for row in self.rows[1:]:
            route = "ipv4" if row[1] == "auto" else "turn"
            row[3:] = [route, str(21 - int(row[2])), ""]
        self.rows[20][3] = "turn"
        self.rows.append(["mac-win", "auto", "21", "ipv6", "50", ""])
        report = self.report(self.rows)
        self.assertIn("模拟数据不计入实机验收", report)
        self.assertIn("成功 21/21 (100.0%)  缺测 0", report)
        self.assertEqual(report.count("直连出画 20  需补直连 0"), 2)
        self.assertEqual(report.count("首帧中位 10.5 ms  P95 19 ms"), 3)

    def test_reject_duplicate_invalid_or_private_input_without_echo(self):
        base = self.rows[1]
        invalid = [
            base, [*base, "private"], ["private", *base[1:]],
            [*base[:2], "01", *base[3:]], ["mac-win", "force-turn", "1", "ipv4", "1", ""],
        ]
        for result in (["", "100", ""], ["private", "100", ""], ["ipv4", "0", ""],
                       ["turn", "", ""], ["", "", "private"], ["ipv4", "5", "ice"]):
            invalid.append([*base[:2], "2", *result])
        for row in invalid:
            with self.subTest(row=row):
                with self.assertRaises(ValueError) as error:
                    self.report([self.rows[0], base, row])
                self.assertNotIn("private", str(error.exception))
