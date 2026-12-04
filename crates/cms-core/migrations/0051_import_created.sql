-- E14-10: whether the importer created an id map row's target or matched one
-- that already existed. Only accounts an import created may later receive a
-- password hash from a WordPress dump.
ALTER TABLE import_id_map ADD COLUMN created_target boolean NOT NULL DEFAULT false;
