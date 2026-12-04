-- Remote Git push/pull (E09c-03) and the external-commit gate (E09c-04).
--
-- The remote itself (URL, branch, push after release) is the `git.remote`
-- setting and its credential the sealed `git.remote.credential` setting; this
-- table records what each push and pull did, for the admin and the audit.
CREATE TABLE builder_remote_runs (
  id              uuid PRIMARY KEY,
  kind            text NOT NULL CHECK (kind IN ('push', 'pull')),
  status          text NOT NULL DEFAULT 'queued'
                  CHECK (status IN ('queued', 'done', 'failed')),
  -- The remote URL as configured (never with credentials in it).
  url             text NOT NULL,
  branch          text NOT NULL,
  -- push: the commit pushed; pull: the commit fetched.
  commit_sha      text,
  -- pull: the external change request opened for the fetched commits, if any.
  change_request  text,
  detail          text,
  requested_by    uuid,
  created_at      timestamptz NOT NULL DEFAULT now(),
  finished_at     timestamptz
);
CREATE INDEX builder_remote_runs_created ON builder_remote_runs (created_at DESC);
