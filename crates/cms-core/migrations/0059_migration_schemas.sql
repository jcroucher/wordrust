-- E16c: the change request that adds the CPT UI types a migration found.
ALTER TABLE migrations ADD COLUMN schema_change_request text;
