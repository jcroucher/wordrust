-- E14-13: a migration's commit into the live site (a resumable job), and who
-- started it.
ALTER TABLE migrations
  ADD COLUMN commit_run_id uuid REFERENCES import_runs(id) ON DELETE SET NULL,
  ADD COLUMN committed_by  uuid REFERENCES users(id) ON DELETE SET NULL;
