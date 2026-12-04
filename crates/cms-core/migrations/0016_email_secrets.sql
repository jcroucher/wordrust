-- Security fixes to E09b/E02 (email and accounts). Expand-only.

-- Values a template needs but the log must not keep: single-use account links
-- carrying a live token. Merged into the template context at delivery, then
-- each value is overwritten with "[redacted]" (the keys stay, so the log can
-- tell the row carried a secret). `data` never holds them.
ALTER TABLE emails ADD COLUMN secret jsonb;

-- The status an account had before it was deactivated, so reactivating an
-- unverified account doesn't make it active.
ALTER TABLE users ADD COLUMN status_before_deactivation text
  CHECK (status_before_deactivation IN ('active', 'unverified'));
