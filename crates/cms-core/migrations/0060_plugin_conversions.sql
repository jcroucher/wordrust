-- E16c-08/09: a WordPress plugin uploaded for conversion, what its intake
-- found (licence, static inventory, proposed tier), and the licensing gate's
-- decision. The zip is kept for the conversion that follows (the oracle and
-- the agent read it in the sandbox, never here).
CREATE TABLE plugin_conversions (
  id          uuid PRIMARY KEY,
  filename    text NOT NULL,
  sha256      text NOT NULL,
  bytes       bytea NOT NULL,
  name        text NOT NULL,
  version     text,
  -- cms_plugconv::Intake parts.
  header      jsonb NOT NULL,
  licence     jsonb NOT NULL,
  inventory   jsonb NOT NULL,
  tier        jsonb NOT NULL,
  -- The gate: `source-informed`, `spec-only` or `declined`, who attested and
  -- when, and the `origin` a converted module will carry.
  decision    text CHECK (decision IN ('source-informed', 'spec-only', 'declined')),
  attested_by uuid REFERENCES users (id) ON DELETE SET NULL,
  attested_at timestamptz,
  origin      jsonb,
  created_by  uuid REFERENCES users (id) ON DELETE SET NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX plugin_conversions_created ON plugin_conversions (created_at DESC);
