# builder

The `builder` service (E11): the only writer of the site repo (`data/site`).
It consumes `builder.*` jobs from the core job queue and, per change request:

- creates a `cr/<id>` branch and a worktree under `data/site/.worktrees/`, with
  an edit API confined to the allow-listed paths;
- runs every build, test and lint as a **sandbox job** — the builder itself never
  executes repo code (ADR-008);
- runs the checks gate and records the report. For a schema change with a
  backfill, the gate also tries it on a copy of production (`clone.rs`, E11-12):
  a scratch `clone_*` schema the sandbox can't reach (`BUILDER_CLONE_DATABASE_URL`,
  default the production database; never the preview database), dropped
  afterwards, with a report of counts, timings and error codes only, checked
  against `cms-core/src/ops/clone-report.schema.json`. `BUILDER_CLONE_DRY_RUN=0`
  turns it off; `BUILDER_CLONE_MAX_BYTES` caps the size;
- provisions a preview schema with synthetic data and writes a preview build
  that `cms` serves at `/preview/<id>/`;
- merges an approved, green change request into `main` with trailers;
- records a theme switch made in Appearance (`builder.theme.commit`, `theme.rs`):
  `site.toml [theme] active` on `main`, vendoring a bundled theme from the
  installed release, so later releases keep it
  (`docs/module-theme-formats.md` §4.7);
- runs the AI agent (`agent/`, E12) when `CMS_LLM_PROVIDER` is set: chat →
  plan → implement loop with constrained tools → checks → preview → ready for
  a human to approve. See `docs/ai-agent.md` §13;
- writes a new module's `Cargo.toml` and `module.toml` from an approved plan
  (`scaffold.rs`; the agent's tools can't), and regenerates `site-types/` from
  the schemas before every sandbox run. `BUILDER_SANDBOX_SDK_PATH` is where
  sandbox jobs find `cms-sdk` (default `/opt/wordrust/crates/cms-sdk`);
- pushes `main` to the site's Git remote and pulls from it
  (`builder.remote.push`, `builder.remote.pull`, `remote.rs`, E09c-03), with
  the credential `cms` seals for it with the handoff key in `.git/wordrust/`;
- turns commits it didn't make (pulled, or found on `main` beyond
  `refs/wordrust/main`) into external change requests and runs them through
  the checks gate and the review with its capability diff
  (`builder.external.review`, `review.rs`, E09c-04). See
  `docs/ops/git-remote.md`.

Binaries: `builder` (`builder serve`, `builder checks`, `builder mirror-sync`,
`builder eval run`, `builder sandbox-agent`). `eval run` scores a model on the
ten agent-eval tasks in `eval/tasks/` and stores the score (`eval/`, E12-15;
see `docs/ai-agent.md` §10.1). It refuses a hosted provider without
`--i-approve-spend`.
`sandbox-agent` is what runs inside the `sandbox` container: it executes jobs the
builder sends over the internal sandbox network.
