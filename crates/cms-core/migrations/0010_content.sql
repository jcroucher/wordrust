-- Content features (M1): autosave and restore (E03-11), menus (E04-09),
-- manual redirects (E04-10) and the trash retention setting (E04-07).
-- Expand-only.

-- E03-11 autosave: one scratch copy per item and user. Writing it never touches
-- the item or its revisions; a real save by that user clears it.
CREATE TABLE autosaves (
  type         text NOT NULL,
  object_id    uuid NOT NULL,
  user_id      uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  -- The item version the autosave was edited from.
  base_version integer NOT NULL,
  data         jsonb NOT NULL,
  updated_at   timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (type, object_id, user_id)
);

-- A restore is a new revision; it records which revision it copied.
ALTER TABLE revisions ADD COLUMN restored_from integer;

-- E04-09 menus. `items` is the nested item tree (see `menus.rs`); references
-- are resolved at render time, so a trashed or deleted target drops out.
CREATE TABLE menus (
  id         uuid PRIMARY KEY,
  name       text NOT NULL,
  items      jsonb NOT NULL DEFAULT '[]'::jsonb,
  version    integer NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now()
);

-- Which menu fills each theme location (locations are declared by the theme).
CREATE TABLE menu_locations (
  location   text PRIMARY KEY,
  menu_id    uuid NOT NULL REFERENCES menus(id) ON DELETE CASCADE,
  updated_at timestamptz NOT NULL DEFAULT now()
);

-- E04-10 manual redirect rules. Consulted only when the route table has no
-- entry for the path, so a real page always wins over a rule.
CREATE TABLE redirect_rules (
  id          uuid PRIMARY KEY,
  locale      text NOT NULL DEFAULT 'en',
  -- Normalised path; for `prefix`, the rule matches it and everything below it.
  source      text NOT NULL,
  match       text NOT NULL CHECK (match IN ('exact', 'prefix')),
  -- A site path or an absolute http(s) URL.
  target      text NOT NULL,
  status_code integer NOT NULL DEFAULT 301 CHECK (status_code IN (301, 302)),
  note        text NOT NULL DEFAULT '',
  created_by  uuid REFERENCES users(id) ON DELETE SET NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  UNIQUE (locale, source, match)
);

-- E04-07: days an item stays in the trash before the purge job deletes it.
-- 0 turns purging off.
INSERT INTO settings (key, value) VALUES ('content.trash_days', '30')
  ON CONFLICT (key) DO NOTHING;
