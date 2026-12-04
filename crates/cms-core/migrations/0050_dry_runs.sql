-- E14-05: the WordPress guid of every imported item (never rewritten), and a
-- migration's uploads copy and latest dry run into its staging schema.
ALTER TABLE import_id_map ADD COLUMN guid text;
ALTER TABLE migrations
  ADD COLUMN has_uploads  boolean NOT NULL DEFAULT false,
  ADD COLUMN dry_run_id   uuid REFERENCES import_runs(id) ON DELETE SET NULL,
  ADD COLUMN dry_run_plan text;
