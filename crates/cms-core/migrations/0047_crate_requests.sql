-- E12-14: crates the agent asked for that aren't on the allow-list yet. An
-- admin approves (adding it to crate_allowlist) or declines; the agent never
-- can.
CREATE TABLE crate_requests (
  name            text NOT NULL CHECK (name ~ '^[a-z][a-z0-9_-]{0,63}$'),
  change_request  text NOT NULL REFERENCES change_requests (id) ON DELETE CASCADE,
  version         text NOT NULL DEFAULT '',
  reason          text NOT NULL,
  status          text NOT NULL DEFAULT 'pending'
                  CHECK (status IN ('pending', 'approved', 'declined')),
  requested_at    timestamptz NOT NULL DEFAULT now(),
  decided_by      uuid REFERENCES users (id) ON DELETE SET NULL,
  decided_at      timestamptz,
  PRIMARY KEY (name, change_request)
);
