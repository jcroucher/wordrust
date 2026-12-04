-- E12-15: scores from the 10-task agent eval (`builder eval run`), one row per
-- run. The change-request card warns when its run's model scored low or was
-- never scored.
CREATE TABLE ai_eval_runs (
  id          uuid PRIMARY KEY,
  provider    text NOT NULL,
  model       text NOT NULL,
  suite       text NOT NULL,
  passed      integer NOT NULL CHECK (passed >= 0),
  total       integer NOT NULL CHECK (total > 0 AND passed <= total),
  score       double precision GENERATED ALWAYS AS (passed::double precision / total) STORED,
  cost_micros bigint,
  report      jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ai_eval_runs_model ON ai_eval_runs (model, created_at DESC);
