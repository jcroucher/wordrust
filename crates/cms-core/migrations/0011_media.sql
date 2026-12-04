-- E05 media (M1): re-encoded uploads, private media, focal points, and the
-- nightly integrity report (E09d-05). Expand-only.

-- sha256 of the bytes as uploaded. `sha256` is the stored (re-encoded) file, so
-- a second upload of the same camera file is found before it is re-encoded.
ALTER TABLE media ADD COLUMN source_sha256 text;
CREATE INDEX media_source_sha256_idx ON media (source_sha256);

-- Private files are never served on the public path (E05-05).
ALTER TABLE media ADD COLUMN private boolean NOT NULL DEFAULT false;

-- Focal point as fractions of width and height (0 = left/top, 1 = right/bottom).
ALTER TABLE media ADD COLUMN focal_x real CHECK (focal_x >= 0 AND focal_x <= 1);
ALTER TABLE media ADD COLUMN focal_y real CHECK (focal_y >= 0 AND focal_y <= 1);

-- One row per integrity run: DB rows reconciled against `uploads/originals`.
CREATE TABLE media_integrity_reports (
  id               uuid PRIMARY KEY,
  started_at       timestamptz NOT NULL,
  finished_at      timestamptz NOT NULL,
  rows_checked     bigint NOT NULL,
  files_checked    bigint NOT NULL,
  missing_count    bigint NOT NULL,
  orphan_count     bigint NOT NULL,
  -- [{id, sha256, path}], capped at 1000 entries (the counts are exact).
  missing          jsonb NOT NULL DEFAULT '[]',
  -- ["originals/ab/abcd….jpg"], capped at 1000 entries.
  orphans          jsonb NOT NULL DEFAULT '[]',
  incoming_removed bigint NOT NULL DEFAULT 0
);
CREATE INDEX media_integrity_reports_started_idx ON media_integrity_reports (started_at DESC);
