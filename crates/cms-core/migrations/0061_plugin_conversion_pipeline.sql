-- E16c-12: the change request converting a plugin, and the goldens recorded
-- for it with the oracle (`{"<id>.json": golden, "setup.json": …}`), which
-- the builder writes into the new module's tests/goldens/.
ALTER TABLE plugin_conversions ADD COLUMN change_request text;
ALTER TABLE plugin_conversions ADD COLUMN goldens jsonb NOT NULL DEFAULT '{}';
