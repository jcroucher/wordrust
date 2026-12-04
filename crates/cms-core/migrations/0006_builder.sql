-- E11: builder state. The builder service owns these rows; cms reads them to
-- show a change request's worktree, preview and checks (no FK to
-- change_requests, which the release/agent epics own).

-- One row per change request the builder has a worktree for.
CREATE TABLE builder_worktrees (
  change_request  text PRIMARY KEY,
  branch          text NOT NULL,           -- cr/<id>
  path            text NOT NULL,           -- data/site/.worktrees/<id>
  base_sha        text NOT NULL,           -- main when the worktree was created
  head_sha        text NOT NULL,           -- last commit on the branch
  preview_schema  text,                    -- schema in the preview database
  status          text NOT NULL DEFAULT 'open'
                  CHECK (status IN ('open', 'merged', 'discarded')),
  merged_sha      text,
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now()
);

-- One row per checks-gate run (E11-07). A merge needs a green run for the
-- exact commit being merged.
CREATE TABLE builder_checks (
  id              uuid PRIMARY KEY,
  change_request  text NOT NULL,
  sha             text NOT NULL,
  ok              boolean NOT NULL,
  report          jsonb NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX builder_checks_cr ON builder_checks (change_request, created_at DESC);
