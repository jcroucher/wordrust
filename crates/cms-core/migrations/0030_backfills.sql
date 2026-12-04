-- E10-08: resumable backfills (data-model §12.3). A migration's backfill
-- steps are journalled with it, in the transaction that records the new
-- schema, so a process killed mid-backfill can finish them after a restart.
ALTER TABLE migration_runs
  ADD COLUMN backfill jsonb,   -- [{"sql": "...", "batched": true}, …]; NULL: none
  ADD COLUMN progress jsonb;   -- {"step": 0, "last_id": "…", "rows": 0, "batches": 0}

CREATE INDEX migration_runs_unfinished ON migration_runs (started_at)
  WHERE status = 'running';
