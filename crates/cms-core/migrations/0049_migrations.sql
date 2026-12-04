-- E14-04: a WordPress migration in the wizard: the uploaded export (kept in
-- data/migrations/<id>/ for the dry run), its inventory and the editable
-- mapping plan.
CREATE TABLE migrations (
  id         uuid PRIMARY KEY,
  source     text NOT NULL,
  site_url   text NOT NULL,
  inventory  jsonb NOT NULL,
  plan       jsonb NOT NULL,
  actor      uuid REFERENCES users(id) ON DELETE SET NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX migrations_created ON migrations (created_at DESC);
