-- The last `main` the builder made or accepted (E09c-04). It lives in the
-- database, not the site repo, so writing to the repo can't grant trust.
-- One row; every change is audited (`builder.trusted_main`).
CREATE TABLE builder_trusted_main (
  id          boolean PRIMARY KEY DEFAULT true CHECK (id),
  sha         text NOT NULL,
  reason      text NOT NULL,
  updated_by  uuid,
  updated_at  timestamptz NOT NULL DEFAULT now()
);
