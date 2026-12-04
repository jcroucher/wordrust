-- E16a-04: visual-editor drafts. One per (user, theme): the declared-data
-- files the user changed (tokens.json, overrides.json, templates/*.json →
-- contents) and the live release the draft started from. The builder also
-- commits each draft to `drafts/<user>` in the site repo (E16a-08), so a
-- draft is never only in the browser (PLAN §14).

CREATE TABLE theme_drafts (
  user_id       uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
  theme         text NOT NULL,
  -- The live release's commit when the draft started ('boot' without one).
  base_release  text NOT NULL,
  files         jsonb NOT NULL,
  revision      integer NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, theme)
);
