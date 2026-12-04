-- Module lifecycle (E08-06): which modules are installed at which version, so
-- the deployer knows when to run `install` (first activation) and `migrate`
-- (a new version), and what to do with a removed module's data (`retention`,
-- chosen by an admin before the release that removes it; `keep` by default).
CREATE TABLE module_installs (
  module        text PRIMARY KEY,
  version       text NOT NULL,
  status        text NOT NULL DEFAULT 'installed'
                CHECK (status IN ('installed', 'uninstalled')),
  retention     text NOT NULL DEFAULT 'keep'
                CHECK (retention IN ('keep', 'purge')),
  installed_at  timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now()
);
