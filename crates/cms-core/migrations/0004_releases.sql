-- Releases (M0.5 group E): change requests (minimal; group G extends them),
-- step-up sessions, approval tokens, the release pointer and its state machine,
-- and the schema-migration journal. Expand-only.

-- E02-04: a session that re-entered its password recently may approve.
ALTER TABLE sessions ADD COLUMN stepped_up_at timestamptz;

-- A change request: one proposed change to the site. Group G (the agent) adds
-- the plan, transcript and checks; releases only need what the approval binds.
CREATE TABLE change_requests (
  id             text PRIMARY KEY,                -- cr_<uuid v7, hex>
  title          text NOT NULL,
  status         text NOT NULL DEFAULT 'open',    -- open | approved | deployed | discarded (G adds more)
  branch         text,                            -- cr/<id>
  commit_sha     text,                            -- the commit to release
  artifact_hash  text,                            -- SHA-256 of the artifact's manifest.json
  created_by     uuid REFERENCES users(id) ON DELETE SET NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now()
);

-- E10-02: one row per minted approval token. The token itself is never stored;
-- the nonce makes it single-use.
CREATE TABLE approvals (
  nonce              text PRIMARY KEY,
  change_request_id  text NOT NULL REFERENCES change_requests(id) ON DELETE CASCADE,
  commit_sha         text NOT NULL,
  artifact_hash      text NOT NULL,
  approved_by        uuid NOT NULL REFERENCES users(id),
  expires_at         timestamptz NOT NULL,
  used_at            timestamptz,
  created_at         timestamptz NOT NULL DEFAULT now()
);

-- E10-03: the deployer's state machine and the release pointer. Exactly one row
-- is `active` (or none: the site runs without a release).
CREATE TABLE releases (
  id                 uuid PRIMARY KEY,
  commit_sha         text NOT NULL,
  artifact_hash      text NOT NULL,
  change_request_id  text REFERENCES change_requests(id) ON DELETE SET NULL,
  approved_by        uuid REFERENCES users(id) ON DELETE SET NULL,
  status             text NOT NULL DEFAULT 'pending'
                     CHECK (status IN ('pending', 'migrating', 'compiling', 'verifying',
                                       'active', 'superseded', 'failed', 'rolled_back')),
  previous_id        uuid REFERENCES releases(id),
  modules            jsonb NOT NULL DEFAULT '[]',  -- [{id, version}] from the manifest
  failure            text,                         -- why it failed (status = failed)
  rollback_reason    text,                         -- why it was rolled back
  rolled_back_by     uuid REFERENCES users(id) ON DELETE SET NULL, -- NULL = automatic
  created_at         timestamptz NOT NULL DEFAULT now(),
  activated_at       timestamptz,
  deactivated_at     timestamptz,
  updated_at         timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX releases_one_active ON releases ((true)) WHERE status = 'active';
CREATE INDEX releases_created_at ON releases (created_at DESC);

-- E10-04: one row per object-type migration a release applied.
CREATE TABLE migration_runs (
  id            uuid PRIMARY KEY,
  release_id    uuid REFERENCES releases(id) ON DELETE CASCADE,
  type_id       text NOT NULL,
  from_version  integer,                     -- NULL: the type is new
  to_version    integer NOT NULL,
  class         text NOT NULL,               -- create | additive | backfill
  status        text NOT NULL DEFAULT 'running'
                CHECK (status IN ('running', 'done', 'failed')),
  error         text,
  started_at    timestamptz NOT NULL DEFAULT now(),
  finished_at   timestamptz
);
CREATE INDEX migration_runs_release ON migration_runs (release_id);
