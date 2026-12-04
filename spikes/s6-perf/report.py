#!/usr/bin/env python3
"""Builds results/report.{json,md} from results/raw (oha JSON, RSS samples, module stats)."""
import argparse, glob, json, os, statistics

TARGETS = {  # PLAN §7 / docs/performance.md
    "cached_anonymous": {"label": "Cached anonymous page", "rps": 15000, "p99_ms": 5},
    "uncached_article": {"label": "Uncached article page (5 sections, 2 declared queries)", "rps": 2000, "p95_ms": 15, "p99_ms": 40},
    "logged_in_dynamic": {"label": "Logged-in dynamic page (personal section + 1 module filter)", "rps": 1500, "p95_ms": 20},
    "rest_query_20": {"label": "REST typed query (20 rows)", "p95_ms": 10},
    "module_invocation": {"label": "Module invocation (in-process, host → guest → host)", "module_p99_us": 100},
}
RSS_TARGET_MB = 200

ap = argparse.ArgumentParser()
ap.add_argument("--dir", default="results"); ap.add_argument("--richtext-cache", default="1"); ap.add_argument("--workers"); ap.add_argument("--duration"); ap.add_argument("--runs", type=int); ap.add_argument("--oha")
a = ap.parse_args()
raw = f"{a.dir}/raw"

def read(path, default=None):
    try:
        with open(path) as f:
            return f.read().strip()
    except OSError:
        return default

out = {"richtext_cache": a.richtext_cache != "0", "workers": int(a.workers), "duration": a.duration, "runs": a.runs, "oha": a.oha,
       "machine": read(f"{raw}/machine.txt", "").split("\n"), "load_before": read(f"{raw}/load-before.txt"),
       "load_after": read(f"{raw}/load-after.txt"), "scenarios": {}}
max_rss_kib = 0
for name, t in TARGETS.items():
    runs = []
    for r in range(1, a.runs + 1):
        d = json.load(open(f"{raw}/{name}-{r}.json"))
        mod = json.loads(read(f"{raw}/{name}-{r}.module.json", "{}"))
        rss = int(read(f"{raw}/{name}-{r}.rss", "0") or 0)
        max_rss_kib = max(max_rss_kib, rss)
        p = d["latencyPercentiles"]
        runs.append({
            "rps": d["summary"]["requestsPerSec"], "success": d["summary"]["successRate"],
            "status": d.get("statusCodeDistribution", {}),
            "p50_ms": p["p50"] * 1e3, "p95_ms": p["p95"] * 1e3, "p99_ms": p["p99"] * 1e3,
            "rss_mb": rss / 1024, "module": mod,
            "non_2xx": sum(v for k, v in d.get("statusCodeDistribution", {}).items() if not k.startswith("2")),
            "requests": sum(d.get("statusCodeDistribution", {}).values()),
        })
    med = lambda k: statistics.median(r[k] for r in runs)
    p95s = [r["p95_ms"] for r in runs]
    s = {"label": t["label"], "runs": runs, "rps": med("rps"), "p50_ms": med("p50_ms"), "p95_ms": med("p95_ms"),
         "p99_ms": med("p99_ms"), "rss_mb_max": max(r["rss_mb"] for r in runs),
         "non_2xx": sum(r["non_2xx"] for r in runs), "requests": sum(r["requests"] for r in runs),
         "p95_variance_pct": (max(p95s) - min(p95s)) / statistics.mean(p95s) * 100 if statistics.mean(p95s) else 0}
    mods = [r["module"] for r in runs if r["module"].get("count")]
    if mods:
        s["module_p50_us"] = statistics.median(m["p50_us"] for m in mods)
        s["module_p99_us"] = statistics.median(m["p99_us"] for m in mods)
        s["module_calls"] = sum(m["count"] for m in mods)
    checks = []
    if "rps" in t: checks.append(("req/s", s["rps"], ">=", t["rps"], s["rps"] >= t["rps"]))
    if "p95_ms" in t: checks.append(("p95 ms", s["p95_ms"], "<=", t["p95_ms"], s["p95_ms"] <= t["p95_ms"]))
    if "p99_ms" in t: checks.append(("p99 ms", s["p99_ms"], "<=", t["p99_ms"], s["p99_ms"] <= t["p99_ms"]))
    if "module_p99_us" in t:
        v = s.get("module_p99_us", float("nan"))
        checks.append(("module p99 µs", v, "<=", t["module_p99_us"], v <= t["module_p99_us"]))
    s["checks"] = [{"metric": c[0], "value": c[1], "op": c[2], "target": c[3], "pass": c[4]} for c in checks]
    out["scenarios"][name] = s
out["rss_mb_max"] = max_rss_kib / 1024
out["rss_pass"] = out["rss_mb_max"] <= RSS_TARGET_MB

os.makedirs(a.dir, exist_ok=True)
json.dump(out, open(f"{a.dir}/report.json", "w"), indent=2)

L = [f"# S6 baseline", "",
     f"- Machine: {' / '.join(x for x in out['machine'] if x)}",
     f"- Server: {out['workers']} tokio worker threads; Postgres and oha on the same host; tier-3 rich-text cache {'on' if out['richtext_cache'] else 'OFF'}",
     f"- {out['oha']}, {out['duration']} per run × {out['runs']} runs (+3 s warm-up per scenario)",
     f"- Load before: `{out['load_before']}`", f"- Load after: `{out['load_after']}`", "",
     "| Scenario | req/s (median) | p50 ms | p95 ms | p99 ms | p95 run-to-run variance | non-2xx | server RSS max MB | Target check |",
     "|---|---|---|---|---|---|---|---|---|"]
for name, s in out["scenarios"].items():
    checks = "; ".join(f"{c['metric']} {c['value']:.1f} {c['op']} {c['target']}: **{'pass' if c['pass'] else 'FAIL'}**" for c in s["checks"])
    L.append(f"| {s['label']} | {s['rps']:.0f} | {s['p50_ms']:.2f} | {s['p95_ms']:.2f} | {s['p99_ms']:.2f} | {s['p95_variance_pct']:.1f}% | {s['non_2xx']}/{s['requests']} | {s['rss_mb_max']:.0f} | {checks} |")
L += ["", f"Core RSS under load: max **{out['rss_mb_max']:.0f} MB** vs ≤ {RSS_TARGET_MB} MB: **{'pass' if out['rss_pass'] else 'FAIL'}**", "",
      "Module filter latency measured in-process (instantiate from `InstancePre` + call + drop):", "",
      "| Scenario | calls | p50 µs | p99 µs |", "|---|---|---|---|"]
for name, s in out["scenarios"].items():
    if "module_p99_us" in s:
        L.append(f"| {s['label']} | {s['module_calls']} | {s['module_p50_us']:.1f} | {s['module_p99_us']:.1f} |")
L += ["", "Per run:", "", "| Scenario | run | req/s | p95 ms | p99 ms | success | RSS MB |", "|---|---|---|---|---|---|---|"]
for name, s in out["scenarios"].items():
    for i, r in enumerate(s["runs"], 1):
        L.append(f"| {name} | {i} | {r['rps']:.0f} | {r['p95_ms']:.2f} | {r['p99_ms']:.2f} | {r['success']*100:.1f}% | {r['rss_mb']:.0f} |")
open(f"{a.dir}/report.md", "w").write("\n".join(L) + "\n")
print("\n".join(L[:20 + len(out['scenarios'])]))
