-- E12-13: warnings and errors, as the log view captured them (redacted), kept
-- across restarts and readable by the builder's diagnose tools. A ring: the
-- writer keeps the newest 10,000 rows.
CREATE TABLE log_events (
  id       bigserial PRIMARY KEY,
  at       timestamptz NOT NULL,
  level    text NOT NULL,
  target   text NOT NULL,
  module   text,
  message  text NOT NULL,
  fields   text NOT NULL DEFAULT ''
);
CREATE INDEX log_events_at ON log_events (at DESC);
