#!/usr/bin/env python3
"""Builds report.{json,md} from the harness's raw oha output (E15-01).

  report.py --dir target/perf [--baseline old/report.json] [--regression-pct 15]
            [--enforce-targets] [--workers 2 --duration 60s --runs 3 --oha "oha 1.16.0"]
  report.py --line raw/x-1.json         one-line summary of one oha run

Per scenario: the median run (by p95) of req/s, p50/p95/p99, errors, and the
server's max RSS; checks against the PLAN §7 targets; and, with a baseline,
the change in p95 and req/s. Exit status: 1 when a baseline comparison finds
a regression above the threshold, or (with --enforce-targets) a target is
missed or the error rate is 0.1 % or more; else 0.
"""
import argparse
import json
import os
import statistics
import sys

TARGETS = {  # docs/performance.md §1
    "cached_anonymous": {"label": "P1 Cached anonymous page", "rps": 15000, "p99_ms": 5},
    "uncached_article": {"label": "P2 Uncached article page", "rps": 2000, "p95_ms": 15, "p99_ms": 40},
    "logged_in_dynamic": {"label": "P3 Logged-in dynamic page", "rps": 1500, "p95_ms": 20},
    # M9 DoD 9.5: checkout meets the dynamic-page target.
    "cart_page": {"label": "Checkout: cart page", "rps": 1500, "p95_ms": 20},
    "checkout_page": {"label": "Checkout: checkout page", "rps": 1500, "p95_ms": 20},
    "cart_update": {"label": "Checkout: cart update", "rps": 1500, "p95_ms": 20},
    "rest_query_20": {"label": "P4 REST typed query (20 rows)", "p95_ms": 10},
    "mcp_query_20": {"label": "P4 MCP tool call (20 rows)", "p95_ms": 10},
}
RSS_TARGET_MB = 200  # P6, sampled during every scenario
MAX_ERROR_RATE = 0.001


def read(path, default=None):
    try:
        with open(path) as f:
            return f.read().strip()
    except OSError:
        return default


def run_stats(d):
    p = d["latencyPercentiles"]
    status = d.get("statusCodeDistribution", {})
    requests = sum(status.values())
    errors = sum(v for k, v in status.items() if not (k.startswith("2") or k.startswith("3")))
    # oha cancels the requests in flight when -z runs out; they aren't errors.
    errors += sum(v for k, v in d.get("errorDistribution", {}).items() if k != "aborted due to deadline")
    return {
        "rps": d["summary"]["requestsPerSec"],
        "p50_ms": (p.get("p50") or 0) * 1e3,
        "p95_ms": (p.get("p95") or 0) * 1e3,
        "p99_ms": (p.get("p99") or 0) * 1e3,
        "requests": requests,
        "errors": errors,
    }


def summarise(dir_, runs):
    raw = os.path.join(dir_, "raw")
    out = {}
    for name, target in TARGETS.items():
        rs = []
        for r in range(1, runs + 1):
            path = os.path.join(raw, f"{name}-{r}.json")
            if not os.path.exists(path):
                continue
            s = run_stats(json.load(open(path)))
            s["rss_mb"] = int(read(os.path.join(raw, f"{name}-{r}.rss"), "0") or 0) / 1024
            rs.append(s)
        if not rs:
            continue
        # The median run by p95 (§8: "report the median run").
        median = sorted(rs, key=lambda s: s["p95_ms"])[len(rs) // 2]
        p95s = [s["p95_ms"] for s in rs]
        mean = statistics.mean(p95s)
        s = dict(median)
        s.update({
            "label": target["label"],
            "runs": rs,
            "rss_mb_max": max(r["rss_mb"] for r in rs),
            "error_rate": sum(r["errors"] for r in rs) / max(1, sum(r["requests"] for r in rs)),
            "p95_variance_pct": (max(p95s) - min(p95s)) / mean * 100 if mean else 0.0,
        })
        s["checks"] = check_targets(s, target)
        out[name] = s
    return out


def check_targets(s, t):
    checks = []
    if "rps" in t:
        checks.append(("req/s", s["rps"], ">=", t["rps"], s["rps"] >= t["rps"]))
    for k, label in (("p95_ms", "p95 ms"), ("p99_ms", "p99 ms")):
        if k in t:
            checks.append((label, s[k], "<=", t[k], s[k] <= t[k]))
    checks.append(("error rate", s["error_rate"], "<", MAX_ERROR_RATE, s["error_rate"] < MAX_ERROR_RATE))
    return [{"metric": c[0], "value": c[1], "op": c[2], "target": c[3], "pass": c[4]} for c in checks]


def compare(current, baseline, pct):
    """Regressions of more than `pct` % in p95 (or a drop of more than `pct` %
    in req/s) per scenario present in both reports."""
    out = []
    for name, s in current.items():
        b = baseline.get("scenarios", {}).get(name)
        if not b:
            continue
        for metric, worse in (("p95_ms", lambda new, old: new > old), ("rps", lambda new, old: new < old)):
            old, new = b.get(metric), s.get(metric)
            if not old or new is None:
                continue
            change = (new - old) / old * 100
            regressed = worse(new, old) and abs(change) > pct
            out.append({"scenario": name, "metric": metric, "baseline": old, "current": new,
                        "change_pct": change, "regression": regressed})
    return out


def markdown(rep):
    L = ["# Perf report", "",
         f"- Machine: {' / '.join(x for x in rep['machine'] if x)}",
         f"- Server: {rep['workers']} Tokio worker threads; {rep['oha']}; {rep['duration']} × {rep['runs']} runs after a warm-up",
         f"- Load before: `{rep['load_before']}`; after: `{rep['load_after']}`", "",
         "| Scenario | req/s | p50 ms | p95 ms | p99 ms | p95 run spread | errors | RSS max MB | Targets |",
         "|---|---|---|---|---|---|---|---|---|"]
    for s in rep["scenarios"].values():
        checks = "; ".join(f"{c['metric']} {c['value']:.4g} {c['op']} {c['target']}: **{'pass' if c['pass'] else 'FAIL'}**"
                           for c in s["checks"])
        L.append(f"| {s['label']} | {s['rps']:.0f} | {s['p50_ms']:.2f} | {s['p95_ms']:.2f} | {s['p99_ms']:.2f} | "
                 f"{s['p95_variance_pct']:.1f}% | {s['error_rate'] * 100:.2f}% | {s['rss_mb_max']:.0f} | {checks} |")
    L += ["", f"P6 core RSS under load: max **{rep['rss_mb_max']:.0f} MB** vs ≤ {RSS_TARGET_MB} MB: "
              f"**{'pass' if rep['rss_pass'] else 'FAIL'}** (idle after start: {rep.get('rss_idle_mb', 0):.0f} MB)",
          "", "P5 (module invocation) isn't measured by this harness yet."]
    if rep.get("comparison") is not None:
        L += ["", f"Against the baseline (threshold {rep['regression_pct']} %):", "",
              "| Scenario | metric | baseline | current | change | |", "|---|---|---|---|---|---|"]
        for c in rep["comparison"]:
            L.append(f"| {c['scenario']} | {c['metric']} | {c['baseline']:.2f} | {c['current']:.2f} | "
                     f"{c['change_pct']:+.1f}% | {'**REGRESSION**' if c['regression'] else 'ok'} |")
    return "\n".join(L) + "\n"


def build(args):
    raw = os.path.join(args.dir, "raw")
    scenarios = summarise(args.dir, args.runs)
    idle = [int(read(os.path.join(raw, f), "0") or 0) for f in ("rss-idle-cached.kib", "rss-idle-uncached.kib")]
    rep = {
        "workers": args.workers, "duration": args.duration, "runs": args.runs, "oha": args.oha,
        "machine": (read(os.path.join(raw, "machine.txt"), "") or "").split("\n"),
        "load_before": read(os.path.join(raw, "load-before.txt")),
        "load_after": read(os.path.join(raw, "load-after.txt")),
        "scenarios": scenarios,
        "rss_mb_max": max([s["rss_mb_max"] for s in scenarios.values()] or [0]),
        "rss_idle_mb": max(idle) / 1024,
    }
    rep["rss_pass"] = rep["rss_mb_max"] <= RSS_TARGET_MB
    failed = False
    if args.baseline:
        rep["regression_pct"] = args.regression_pct
        rep["comparison"] = compare(scenarios, json.load(open(args.baseline)), args.regression_pct)
        failed |= any(c["regression"] for c in rep["comparison"])
    rep["targets_pass"] = rep["rss_pass"] and all(c["pass"] for s in scenarios.values() for c in s["checks"])
    if args.enforce_targets:
        failed |= not rep["targets_pass"]
    rep["failed"] = failed
    return rep


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--dir", default="target/perf")
    ap.add_argument("--line")
    ap.add_argument("--baseline")
    ap.add_argument("--regression-pct", type=float, default=15.0)
    ap.add_argument("--enforce-targets", action="store_true")
    ap.add_argument("--workers", default="2")
    ap.add_argument("--duration", default="")
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--oha", default="")
    args = ap.parse_args(argv)
    if args.line:
        s = run_stats(json.load(open(args.line)))
        print(f"   {os.path.basename(args.line)}: {s['rps']:.0f} req/s  p50 {s['p50_ms']:.2f} ms  "
              f"p95 {s['p95_ms']:.2f} ms  p99 {s['p99_ms']:.2f} ms  errors {s['errors']}/{s['requests']}")
        return 0
    rep = build(args)
    os.makedirs(args.dir, exist_ok=True)
    with open(os.path.join(args.dir, "report.json"), "w") as f:
        json.dump(rep, f, indent=2)
    md = markdown(rep)
    with open(os.path.join(args.dir, "report.md"), "w") as f:
        f.write(md)
    print(md)
    return 1 if rep["failed"] else 0


if __name__ == "__main__":
    sys.exit(main())
