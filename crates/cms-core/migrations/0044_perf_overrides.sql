-- E11-11: an admin accepted a change request's perf regression, with a
-- step-up, for exactly one checked commit. The builder treats a report whose
-- only failed step is `perf` as green when this row exists for its commit.
CREATE TABLE perf_overrides (
  change_request  text NOT NULL,
  sha             text NOT NULL,
  approved_by     uuid NOT NULL REFERENCES users (id),
  reason          text NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (change_request, sha)
);
