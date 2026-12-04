-- E11-09 / E12-14: crates a human approved for site modules, beyond the SDK's
-- own dependency closure (built into the builder). The builder's crate mirror
-- syncs only these; the agent can propose a crate but never add one.
CREATE TABLE crate_allowlist (
  name            text PRIMARY KEY CHECK (name ~ '^[a-z][a-z0-9_-]{0,63}$'),
  reason          text NOT NULL DEFAULT '',
  approved_by     uuid REFERENCES users (id) ON DELETE SET NULL,
  change_request  text,
  created_at      timestamptz NOT NULL DEFAULT now()
);
