# S6 baseline

- Machine: Apple M1 Pro / 8 / 34359738368
- Server: 2 tokio worker threads; Postgres and oha on the same host; tier-3 rich-text cache OFF
- oha 1.16.0, 10s per run × 3 runs (+3 s warm-up per scenario)
- Load before: `18:56  up 12 days,  8:57, 5 users, load averages: 113.54 132.82 111.83`
- Load after: `18:59  up 12 days, 9 hrs, 5 users, load averages: 89.54 115.48 108.88`

| Scenario | req/s (median) | p50 ms | p95 ms | p99 ms | p95 run-to-run variance | non-2xx | server RSS max MB | Target check |
|---|---|---|---|---|---|---|---|---|
| Cached anonymous page | 19617 | 1.97 | 10.15 | 23.73 | 123.7% | 0/825601 | 28 | req/s 19617.1 >= 15000: **pass**; p99 ms 23.7 <= 5: **FAIL** |
| Uncached article page (5 sections, 2 declared queries) | 549 | 113.79 | 216.19 | 255.92 | 19.2% | 0/15852 | 29 | req/s 548.8 >= 2000: **FAIL**; p95 ms 216.2 <= 15: **FAIL**; p99 ms 255.9 <= 40: **FAIL** |
| Logged-in dynamic page (personal section + 1 module filter) | 2027 | 26.00 | 65.92 | 103.76 | 3.5% | 9/61463 | 26 | req/s 2027.1 >= 1500: **pass**; p95 ms 65.9 <= 20: **FAIL** |
| REST typed query (20 rows) | 3197 | 6.84 | 26.16 | 44.67 | 13.6% | 0/98900 | 21 | p95 ms 26.2 <= 10: **FAIL** |
| Module invocation (in-process, host → guest → host) | 5491 | 3.85 | 17.11 | 35.37 | 22.5% | 78/162335 | 17 | module p99 µs 1374.2 <= 100: **FAIL** |

Core RSS under load: max **29 MB** vs ≤ 200 MB: **pass**

Module filter latency measured in-process (instantiate from `InstancePre` + call + drop):

| Scenario | calls | p50 µs | p99 µs |
|---|---|---|---|
| Logged-in dynamic page (personal section + 1 module filter) | 61641 | 99.7 | 2375.7 |
| Module invocation (in-process, host → guest → host) | 162281 | 98.9 | 1374.2 |

Per run:

| Scenario | run | req/s | p95 ms | p99 ms | success | RSS MB |
|---|---|---|---|---|---|---|
| cached_anonymous | 1 | 46697 | 2.78 | 9.44 | 100.0% | 28 |
| cached_anonymous | 2 | 19617 | 10.15 | 23.73 | 100.0% | 28 |
| cached_anonymous | 3 | 16229 | 13.80 | 25.53 | 100.0% | 28 |
| uncached_article | 1 | 565 | 216.19 | 255.92 | 100.0% | 29 |
| uncached_article | 2 | 490 | 221.15 | 294.70 | 100.0% | 29 |
| uncached_article | 3 | 549 | 181.62 | 210.33 | 100.0% | 21 |
| logged_in_dynamic | 1 | 2003 | 66.30 | 105.27 | 100.0% | 26 |
| logged_in_dynamic | 2 | 2027 | 64.02 | 100.20 | 100.0% | 25 |
| logged_in_dynamic | 3 | 2126 | 65.92 | 103.76 | 100.0% | 21 |
| rest_query_20 | 1 | 3528 | 23.64 | 40.50 | 100.0% | 21 |
| rest_query_20 | 2 | 3169 | 27.12 | 47.59 | 100.0% | 19 |
| rest_query_20 | 3 | 3197 | 26.16 | 44.67 | 100.0% | 16 |
| module_invocation | 1 | 5491 | 17.65 | 35.37 | 100.0% | 17 |
| module_invocation | 2 | 6160 | 13.99 | 30.11 | 100.0% | 17 |
| module_invocation | 3 | 4586 | 17.11 | 68.09 | 100.0% | 16 |
