# S6 baseline

- Machine: Apple M1 Pro / 8 / 34359738368
- Server: 2 tokio worker threads; Postgres and oha on the same host; tier-3 rich-text cache on
- oha 1.16.0, 10s per run × 3 runs (+3 s warm-up per scenario)
- Load before: `18:47  up 12 days,  8:47, 5 users, load averages: 51.36 74.27 80.65`
- Load after: `18:50  up 12 days,  8:51, 5 users, load averages: 125.45 102.41 91.23`

| Scenario | req/s (median) | p50 ms | p95 ms | p99 ms | p95 run-to-run variance | non-2xx | server RSS max MB | Target check |
|---|---|---|---|---|---|---|---|---|
| Cached anonymous page | 41086 | 1.30 | 3.05 | 6.26 | 48.3% | 0/1167955 | 22 | req/s 41085.8 >= 15000: **pass**; p99 ms 6.3 <= 5: **FAIL** |
| Uncached article page (5 sections, 2 declared queries) | 1198 | 46.18 | 102.67 | 140.69 | 42.0% | 0/44109 | 32 | req/s 1197.7 >= 2000: **FAIL**; p95 ms 102.7 <= 15: **FAIL**; p99 ms 140.7 <= 40: **FAIL** |
| Logged-in dynamic page (personal section + 1 module filter) | 2072 | 26.95 | 62.04 | 85.22 | 17.4% | 12/61603 | 37 | req/s 2072.2 >= 1500: **pass**; p95 ms 62.0 <= 20: **FAIL** |
| REST typed query (20 rows) | 3285 | 6.83 | 26.31 | 50.48 | 52.9% | 0/89915 | 27 | p95 ms 26.3 <= 10: **FAIL** |
| Module invocation (in-process, host → guest → host) | 6183 | 3.60 | 16.17 | 30.06 | 4.6% | 91/185591 | 14 | module p99 µs 1204.2 <= 100: **FAIL** |

Core RSS under load: max **37 MB** vs ≤ 200 MB: **pass**

Module filter latency measured in-process (instantiate from `InstancePre` + call + drop):

| Scenario | calls | p50 µs | p99 µs |
|---|---|---|---|
| Logged-in dynamic page (personal section + 1 module filter) | 61780 | 99.2 | 1914.9 |
| Module invocation (in-process, host → guest → host) | 185563 | 96.7 | 1204.2 |

Per run:

| Scenario | run | req/s | p95 ms | p99 ms | success | RSS MB |
|---|---|---|---|---|---|---|
| cached_anonymous | 1 | 41086 | 3.05 | 6.26 | 100.0% | 22 |
| cached_anonymous | 2 | 33095 | 4.70 | 11.95 | 100.0% | 21 |
| cached_anonymous | 3 | 42563 | 2.97 | 6.03 | 100.0% | 21 |
| uncached_article | 1 | 2084 | 68.05 | 91.76 | 100.0% | 32 |
| uncached_article | 2 | 1146 | 102.67 | 140.69 | 100.0% | 29 |
| uncached_article | 3 | 1198 | 106.95 | 195.07 | 100.0% | 32 |
| logged_in_dynamic | 1 | 1926 | 67.52 | 85.22 | 100.0% | 37 |
| logged_in_dynamic | 2 | 2177 | 56.74 | 86.33 | 100.0% | 36 |
| logged_in_dynamic | 3 | 2072 | 62.04 | 81.90 | 100.0% | 36 |
| rest_query_20 | 1 | 3285 | 26.31 | 50.48 | 100.0% | 27 |
| rest_query_20 | 2 | 2184 | 39.63 | 157.06 | 100.0% | 22 |
| rest_query_20 | 3 | 3528 | 23.82 | 45.86 | 100.0% | 18 |
| module_invocation | 1 | 6183 | 16.17 | 29.34 | 100.0% | 14 |
| module_invocation | 2 | 6305 | 15.82 | 30.06 | 100.0% | 14 |
| module_invocation | 3 | 6073 | 16.56 | 31.24 | 100.0% | 11 |
