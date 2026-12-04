-- WordPress import bookkeeping (content slice, E14).
-- imported_version: the object's version after the importer last wrote it; a
--   different current version means someone edited it since.
-- input_hash: hash of the last imported input, so an unchanged re-run writes nothing.
ALTER TABLE import_id_map ADD COLUMN imported_version integer;
ALTER TABLE import_id_map ADD COLUMN input_hash text;
ALTER TABLE import_runs ADD COLUMN error text;
