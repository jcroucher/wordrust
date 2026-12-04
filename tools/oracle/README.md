# The oracle (E16c-10)

Records what a WordPress plugin does, as goldens a converted module must
match (`docs/migration/plugins.md` §3). Docker WordPress (the same pinned
images as the fixture sites), with one plugin and our recorder mu-plugin;
dev and CI only.

- `oracle-recorder.php`: captures mail (`pre_wp_mail`), refuses and logs
  outgoing HTTP (`pre_http_request`), seeds randomness.
- `runner.php`: plays `scenarios.json` (a request as anonymous or a role,
  or due cron events) and records, per scenario, the HTTP status, allowed
  headers and body (or the elements `select` names), the database diff,
  cron changes, mail and blocked egress.
- `run.sh <plugin.zip> <fixture-dir> <out-dir>`: one recording on fresh
  WordPress. A fixture directory has `scenarios.json` and optionally
  `setup.php` (content and settings, run after activation).
- `cargo run -p cms-plugconv --example goldens -- normalise|same …`:
  normalises (time, nonces, the site address, ids, HTML, email headers) and
  compares.
- `selftest.sh`: Hello Dolly and Table of Contents Plus (`plugins.txt`,
  checksummed), three recordings each; the normalised goldens must match
  each other and `fixtures/<plugin>/goldens`. Runs nightly.

Scenarios are JSON, not the YAML the plan sketches [I]: PHP reads JSON
without a library. The recorder and runner are GPL-2.0-or-later oracle
tooling, never shipped in core or modules.
