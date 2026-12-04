#!/usr/bin/env python3
"""Self-test of the perf report (E15-01): a run with a sleep injected into
every request (each latency + 3 ms) must be flagged as a > 15 % p95
regression against the baseline; ordinary noise (+5 %) must not.

  python3 -I scripts/perf/test_report.py
"""
import importlib.util
import json
import os
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("report", os.path.join(HERE, "report.py"))
report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(report)


def oha(rps, p50, p95, p99, ok=1000, bad=0):
    """An oha 1.16 JSON summary (latencies in seconds)."""
    return {
        "summary": {"requestsPerSec": rps, "successRate": ok / (ok + bad)},
        "latencyPercentiles": {"p50": p50 / 1e3, "p95": p95 / 1e3, "p99": p99 / 1e3},
        "statusCodeDistribution": {"200": ok, **({"500": bad} if bad else {})},
        "errorDistribution": {"aborted due to deadline": 64},
    }


def write_run(dir_, scale=1.0, add_ms=0.0, rps_scale=1.0, bad=0):
    raw = os.path.join(dir_, "raw")
    os.makedirs(raw, exist_ok=True)
    base = {
        "cached_anonymous": (20000, 1.0, 2.0, 3.0),
        "uncached_article": (2500, 5.0, 12.0, 20.0),
        "logged_in_dynamic": (1800, 6.0, 15.0, 25.0),
        "rest_query_20": (5000, 2.0, 5.0, 8.0),
        "mcp_query_20": (4000, 2.5, 6.0, 9.0),
    }
    for name, (rps, p50, p95, p99) in base.items():
        for run in (1, 2, 3):
            d = oha(rps * rps_scale / (1 + add_ms / p50), p50 * scale + add_ms,
                    p95 * scale + add_ms, p99 * scale + add_ms, bad=bad)
            with open(os.path.join(raw, f"{name}-{run}.json"), "w") as f:
                json.dump(d, f)
            with open(os.path.join(raw, f"{name}-{run}.rss"), "w") as f:
                f.write(str(40 * 1024))


def build(dir_, *extra):
    args = ["--dir", dir_, "--runs", "3", *extra]
    code = report.main(args)
    with open(os.path.join(dir_, "report.json")) as f:
        return code, json.load(f)


class ReportTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.base = os.path.join(self.tmp.name, "base")
        write_run(self.base)
        code, self.baseline = build(self.base)
        self.assertEqual(code, 0)
        self.baseline_path = os.path.join(self.base, "report.json")

    def tearDown(self):
        self.tmp.cleanup()

    def test_targets_are_checked(self):
        self.assertTrue(self.baseline["targets_pass"])
        self.assertTrue(self.baseline["rss_pass"])
        slow = os.path.join(self.tmp.name, "slow")
        write_run(slow, scale=3.0)
        code, rep = build(slow, "--enforce-targets")
        self.assertEqual(code, 1)
        failed = [c["metric"] for c in rep["scenarios"]["uncached_article"]["checks"] if not c["pass"]]
        self.assertIn("p95 ms", failed)

    def test_an_injected_sleep_is_a_regression(self):
        cur = os.path.join(self.tmp.name, "sleep")
        write_run(cur, add_ms=3.0)
        code, rep = build(cur, "--baseline", self.baseline_path, "--regression-pct", "15")
        self.assertEqual(code, 1)
        flagged = {(c["scenario"], c["metric"]) for c in rep["comparison"] if c["regression"]}
        self.assertIn(("uncached_article", "p95_ms"), flagged)
        self.assertIn(("cached_anonymous", "p95_ms"), flagged)
        with open(os.path.join(cur, "report.md")) as f:
            self.assertIn("REGRESSION", f.read())

    def test_noise_is_not_a_regression(self):
        cur = os.path.join(self.tmp.name, "noise")
        write_run(cur, scale=1.05, rps_scale=0.97)
        code, rep = build(cur, "--baseline", self.baseline_path)
        self.assertEqual(code, 0)
        self.assertFalse(any(c["regression"] for c in rep["comparison"]))

    def test_errors_fail_the_targets(self):
        cur = os.path.join(self.tmp.name, "errors")
        write_run(cur, bad=5)
        code, rep = build(cur, "--enforce-targets")
        self.assertEqual(code, 1)
        self.assertFalse(rep["targets_pass"])


if __name__ == "__main__":
    unittest.main()
