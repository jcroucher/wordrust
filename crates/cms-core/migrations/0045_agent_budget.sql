-- E12-11: a change request's own AI budget (micro-dollars), when an admin
-- raised it past the builder's default. NULL means the default.
ALTER TABLE change_requests
  ADD COLUMN budget_micros bigint CHECK (budget_micros IS NULL OR budget_micros > 0);
