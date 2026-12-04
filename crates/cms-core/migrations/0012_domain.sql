-- E04-13: site domain changes. One row per change; the rewrite job keeps its
-- cursor here so a killed job resumes where it stopped.
CREATE TABLE domain_changes (
  id              uuid PRIMARY KEY,
  old_host        text NOT NULL,          -- lowercase host[:port] that now redirects
  new_base        text NOT NULL,          -- the base URL links were rewritten to
  status          text NOT NULL DEFAULT 'queued'
                    CHECK (status IN ('queued', 'running', 'done')),
  -- Progress: the type being rewritten and the last id done in it ('~' = past the end).
  cursor_type     text,
  cursor_id       uuid,
  items_scanned   bigint NOT NULL DEFAULT 0,
  items_rewritten bigint NOT NULL DEFAULT 0,
  links_rewritten bigint NOT NULL DEFAULT 0,
  created_by      uuid REFERENCES users(id) ON DELETE SET NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  finished_at     timestamptz
);
