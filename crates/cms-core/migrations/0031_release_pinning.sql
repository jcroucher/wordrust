-- E10-09: jobs and events record the release they were created under, so the
-- worker runs them against that release's modules (N or N-1, both loaded).
-- The active release in the database is the one whose code is writing; a
-- caller that knows better (a guest enqueueing a job) passes its own.
CREATE FUNCTION cms_active_release() RETURNS uuid
  LANGUAGE sql STABLE
  AS $$ SELECT id FROM releases WHERE status = 'active' $$;

ALTER TABLE event_outbox ADD COLUMN release_id uuid DEFAULT cms_active_release();
ALTER TABLE jobs ALTER COLUMN release_id SET DEFAULT cms_active_release()::text;
