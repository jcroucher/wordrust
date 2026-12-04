-- Extension system (M0.5 group C): job queue, event outbox, email outbox,
-- command idempotency. Expand-only.

-- E08-01 job queue. Workers claim with FOR UPDATE SKIP LOCKED and hold a lease
-- (locked_until); a crashed worker's job is reclaimed when its lease expires.
CREATE TABLE jobs (
  id            uuid PRIMARY KEY,
  name          text NOT NULL,
  module        text,                          -- NULL for core jobs
  payload       bytea NOT NULL DEFAULT '\x',   -- CBOR for module jobs, JSON for core jobs
  status        text NOT NULL DEFAULT 'queued' -- queued | running | done | dead
                CHECK (status IN ('queued', 'running', 'done', 'dead')),
  run_at        timestamptz NOT NULL DEFAULT now(),
  attempts      integer NOT NULL DEFAULT 0,
  max_attempts  integer NOT NULL DEFAULT 5,
  locked_until  timestamptz,
  locked_by     text,
  last_error    text,
  dedupe_key    text UNIQUE,                   -- cron occurrences, event deliveries
  release_id    text,
  created_at    timestamptz NOT NULL DEFAULT now(),
  finished_at   timestamptz
);
CREATE INDEX jobs_ready ON jobs (run_at) WHERE status = 'queued';
CREATE INDEX jobs_leased ON jobs (locked_until) WHERE status = 'running';

-- E08-05 event outbox: written in the same transaction as the domain write.
CREATE TABLE event_outbox (
  id             uuid PRIMARY KEY,
  name           text NOT NULL,
  payload        jsonb NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  dispatched_at  timestamptz
);
CREATE INDEX event_outbox_pending ON event_outbox (created_at) WHERE dispatched_at IS NULL;

-- E09-07 email outbox; a job per row delivers it through the configured transport.
CREATE TABLE emails (
  id          uuid PRIMARY KEY,
  module      text,
  template    text NOT NULL,
  to_addr     text NOT NULL,
  data        jsonb NOT NULL DEFAULT '{}',
  status      text NOT NULL DEFAULT 'queued'
              CHECK (status IN ('queued', 'sent', 'captured', 'failed')),
  transport   text,
  error       text,
  created_at  timestamptz NOT NULL DEFAULT now(),
  sent_at     timestamptz
);
CREATE INDEX emails_created ON emails (created_at DESC);

-- E08-03 Idempotency-Key replay for commands. caller is the user id, or '' for anonymous.
CREATE TABLE command_idempotency (
  command     text NOT NULL,
  caller      text NOT NULL,
  key         text NOT NULL,
  input_hash  text NOT NULL,
  status      integer NOT NULL,
  response    jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (command, caller, key)
);
