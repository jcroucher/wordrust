-- E16b-06: an uploaded WordPress theme waiting for the builder to convert it
-- into its change request's worktree. In the database rather than under
-- data/imports/ (which only cms can read) so the builder, another user, can
-- read it; the builder deletes the row once the import is done.

CREATE TABLE theme_uploads (
  change_request  text PRIMARY KEY REFERENCES change_requests (id) ON DELETE CASCADE,
  filename        text NOT NULL,
  bytes           bytea NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now()
);
