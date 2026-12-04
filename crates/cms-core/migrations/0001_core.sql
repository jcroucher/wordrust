-- Core system tables (docs/data-model.md §5.4, docs/slices/content-slice.md).
-- Expand-only: later migrations add, never drop.

CREATE TABLE settings (
  key        text PRIMARY KEY,
  value      jsonb NOT NULL,
  updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE object_types (
  id         text PRIMARY KEY,
  version    integer NOT NULL,
  hash       text NOT NULL,
  -- The applied schema, so the next change can be diffed and classified.
  schema     jsonb NOT NULL,
  applied_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE users (
  id            uuid PRIMARY KEY,
  email         text NOT NULL,
  display_name  text NOT NULL,
  role          text NOT NULL CHECK (role IN ('admin', 'editor', 'author')),
  -- NULL means the account has no usable password (e.g. imported authors).
  password_hash text,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX users_email_key ON users (lower(email));

CREATE TABLE sessions (
  -- SHA-256 (hex) of the cookie token; the token itself is never stored.
  id          text PRIMARY KEY,
  user_id     uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  csrf_token  text NOT NULL,
  expires_at  timestamptz NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX sessions_user_id_idx ON sessions (user_id);

CREATE TABLE media (
  id         uuid PRIMARY KEY,
  sha256     text NOT NULL UNIQUE,
  filename   text NOT NULL,
  mime       text NOT NULL,
  bytes      bigint NOT NULL,
  width      integer,
  height     integer,
  alt        text NOT NULL DEFAULT '',
  caption    text NOT NULL DEFAULT '',
  title      text NOT NULL DEFAULT '',
  author_id  uuid REFERENCES users(id) ON DELETE SET NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX media_created_at_idx ON media (created_at DESC, id DESC);

CREATE TABLE routes (
  path        text NOT NULL,
  locale      text NOT NULL DEFAULT 'en',
  target_type text,
  target_id   uuid,
  -- 'object': the canonical route of target_id.
  -- 'redirect': 301 to the target's canonical route, or to `location` when set.
  kind        text NOT NULL CHECK (kind IN ('object', 'redirect')),
  status_code integer NOT NULL DEFAULT 200,
  location    text,
  created_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (locale, path),
  CHECK (kind = 'redirect' OR (target_type IS NOT NULL AND target_id IS NOT NULL)),
  CHECK (kind = 'object' OR location IS NOT NULL OR target_id IS NOT NULL)
);
CREATE INDEX routes_target_idx ON routes (target_type, target_id);
CREATE UNIQUE INDEX routes_canonical_key ON routes (target_type, target_id, locale) WHERE kind = 'object';

CREATE TABLE taxonomies (
  id           text PRIMARY KEY,
  hierarchical boolean NOT NULL,
  label        jsonb NOT NULL
);

CREATE TABLE terms (
  id          uuid PRIMARY KEY,
  taxonomy    text NOT NULL REFERENCES taxonomies(id),
  slug        text NOT NULL,
  name        text NOT NULL,
  description text NOT NULL DEFAULT '',
  parent_id   uuid REFERENCES terms(id) ON DELETE SET NULL,
  locale      text NOT NULL DEFAULT 'en',
  ext         jsonb NOT NULL DEFAULT '{}'::jsonb,
  UNIQUE (taxonomy, locale, slug)
);

CREATE TABLE term_assignments (
  term_id   uuid NOT NULL REFERENCES terms(id) ON DELETE CASCADE,
  type      text NOT NULL,
  object_id uuid NOT NULL,
  field     text NOT NULL,
  position  integer NOT NULL DEFAULT 0,
  PRIMARY KEY (term_id, type, object_id, field)
);
CREATE INDEX term_assignments_object_idx ON term_assignments (type, object_id);

CREATE TABLE revisions (
  type       text NOT NULL,
  object_id  uuid NOT NULL,
  rev        integer NOT NULL,
  data       jsonb NOT NULL,
  author_id  uuid REFERENCES users(id) ON DELETE SET NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (type, object_id, rev)
);

CREATE TABLE audit_log (
  id      bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  at      timestamptz NOT NULL DEFAULT now(),
  actor   uuid,
  action  text NOT NULL,
  target  text,
  details jsonb NOT NULL DEFAULT '{}'::jsonb
);
CREATE INDEX audit_log_at_idx ON audit_log (at DESC);

CREATE TABLE import_runs (
  id          uuid PRIMARY KEY,
  source      text NOT NULL,
  status      text NOT NULL CHECK (status IN ('queued', 'running', 'done', 'failed')),
  progress    jsonb NOT NULL DEFAULT '{}'::jsonb,
  options     jsonb NOT NULL DEFAULT '{}'::jsonb,
  started_at  timestamptz NOT NULL DEFAULT now(),
  finished_at timestamptz,
  report      jsonb NOT NULL DEFAULT '{}'::jsonb,
  actor       uuid REFERENCES users(id) ON DELETE SET NULL
);

CREATE TABLE import_id_map (
  source      text NOT NULL,
  wp_type     text NOT NULL,
  wp_id       bigint NOT NULL,
  target_type text NOT NULL,
  target_id   uuid NOT NULL,
  run_id      uuid REFERENCES import_runs(id) ON DELETE SET NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (source, wp_type, wp_id)
);

INSERT INTO settings (key, value) VALUES
  ('site.title', '"My Site"'),
  ('site.tagline', '""'),
  ('site.permalinks', '"/{yyyy}/{mm}/{slug}"');
