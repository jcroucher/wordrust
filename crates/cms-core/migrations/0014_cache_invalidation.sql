-- E15-04 cache invalidation (and E15-07 listing indexes, at the end): every write that can change a public page sends
-- the tags it touches on the `cms_cache:<schema>` channel (payload: one tag).
-- Triggers rather than calls in the write paths, so nothing that writes these
-- tables (the REST API, MCP, modules, the importer, the scheduler, raw SQL in
-- a job) can forget. NOTIFY is delivered on commit, never for a rollback, and
-- Postgres folds identical payloads within one transaction. Tags:
--
--   *                          everything (settings, domain, release changes)
--   obj:<type>:<id>            one item
--   type:<type>                lists of a type; only when a public row changes
--   path:<path>                a route (plus its target's obj: and type: tags)
--   term:<id>, terms           a term; any term (pages that list terms)
--   menus, redirects           menus and locations; manual redirect rules
--   media:<id>                 a media item changed or was deleted
--
-- Expand-only. Object tables get `cms_cache_object` from `db.rs` when they are
-- created or migrated; the block at the end covers tables that already exist.

-- Object tables. TG_ARGV[0] is the type id. Editorial rows without a public
-- status before or after the write (drafts) don't touch any list.
CREATE OR REPLACE FUNCTION cms_cache_object() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  type_id text := TG_ARGV[0];
  old_status text;
  new_status text;
  row_id text;
BEGIN
  IF TG_OP <> 'INSERT' THEN
    old_status := to_jsonb(OLD) ->> 'status';
    row_id := OLD.id::text;
  END IF;
  IF TG_OP <> 'DELETE' THEN
    new_status := to_jsonb(NEW) ->> 'status';
    row_id := NEW.id::text;
  END IF;
  PERFORM pg_notify('cms_cache:' || TG_TABLE_SCHEMA, 'obj:' || type_id || ':' || row_id);
  IF (old_status IS NULL AND new_status IS NULL)
     OR old_status IN ('published', 'scheduled')
     OR new_status IN ('published', 'scheduled') THEN
    PERFORM pg_notify('cms_cache:' || TG_TABLE_SCHEMA, 'type:' || type_id);
  END IF;
  RETURN NULL;
END;
$$;

-- Shared tables. TG_ARGV[0] says which.
CREATE OR REPLACE FUNCTION cms_cache_shared() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  chan text := 'cms_cache:' || TG_TABLE_SCHEMA;
  r jsonb;
BEGIN
  IF TG_LEVEL = 'STATEMENT' THEN
    PERFORM pg_notify(chan, TG_ARGV[0]);
    RETURN NULL;
  END IF;
  FOREACH r IN ARRAY ARRAY[
    CASE WHEN TG_OP <> 'INSERT' THEN to_jsonb(OLD) END,
    CASE WHEN TG_OP <> 'DELETE' THEN to_jsonb(NEW) END
  ] LOOP
    CONTINUE WHEN r IS NULL;
    CASE TG_ARGV[0]
      WHEN 'routes' THEN
        PERFORM pg_notify(chan, 'path:' || (r ->> 'path'));
        -- Lists and menus show their items' paths.
        IF r ->> 'target_id' IS NOT NULL THEN
          PERFORM pg_notify(chan, 'obj:' || (r ->> 'target_type') || ':' || (r ->> 'target_id'));
          PERFORM pg_notify(chan, 'type:' || (r ->> 'target_type'));
        END IF;
      WHEN 'terms' THEN
        PERFORM pg_notify(chan, 'term:' || (r ->> 'id'));
        PERFORM pg_notify(chan, 'terms');
      WHEN 'term_assignments' THEN
        PERFORM pg_notify(chan, 'obj:' || (r ->> 'type') || ':' || (r ->> 'object_id'));
        PERFORM pg_notify(chan, 'type:' || (r ->> 'type'));
        PERFORM pg_notify(chan, 'term:' || (r ->> 'term_id'));
      WHEN 'media' THEN
        PERFORM pg_notify(chan, 'media:' || (r ->> 'id'));
      ELSE
        PERFORM pg_notify(chan, TG_ARGV[0]);
    END CASE;
  END LOOP;
  RETURN NULL;
END;
$$;

CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON routes
  FOR EACH ROW EXECUTE FUNCTION cms_cache_shared('routes');
CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON terms
  FOR EACH ROW EXECUTE FUNCTION cms_cache_shared('terms');
CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON term_assignments
  FOR EACH ROW EXECUTE FUNCTION cms_cache_shared('term_assignments');
-- A new upload isn't on any page yet; only changes and deletions matter.
CREATE TRIGGER cms_cache AFTER UPDATE OR DELETE ON media
  FOR EACH ROW EXECUTE FUNCTION cms_cache_shared('media');
CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON menus
  FOR EACH ROW EXECUTE FUNCTION cms_cache_shared('menus');
CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON menu_locations
  FOR EACH ROW EXECUTE FUNCTION cms_cache_shared('menus');
CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON redirect_rules
  FOR EACH ROW EXECUTE FUNCTION cms_cache_shared('redirects');
CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON settings
  FOR EACH STATEMENT EXECUTE FUNCTION cms_cache_shared('*');
CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON domain_changes
  FOR EACH STATEMENT EXECUTE FUNCTION cms_cache_shared('*');
CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON releases
  FOR EACH STATEMENT EXECUTE FUNCTION cms_cache_shared('*');

-- Object tables that already exist: the trigger, and the listing indexes
-- the query-plan gate found missing (E15-07; `db::listing_index_sql` adds
-- them to tables created later). Without them every list page sorted every
-- public row. Plain CREATE INDEX: it blocks writes to the table while it
-- builds, which is short at MVP sizes.
DO $$
DECLARE
  t record;
BEGIN
  FOR t IN SELECT id, 'obj_' || replace(id, '.', '_') AS tbl, schema FROM object_types LOOP
    IF to_regclass(quote_ident(t.tbl)) IS NOT NULL THEN
      EXECUTE format(
        'CREATE OR REPLACE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON %I FOR EACH ROW EXECUTE FUNCTION cms_cache_object(%L)',
        t.tbl, t.id);
      EXECUTE format('CREATE INDEX IF NOT EXISTS %I ON %I (updated_at DESC, id DESC)',
        t.tbl || '_updated_idx', t.tbl);
      IF t.schema ->> 'class' = 'editorial' THEN
        EXECUTE format(
          'CREATE INDEX IF NOT EXISTS %I ON %I (published_at DESC NULLS LAST, id DESC) WHERE status IN (''published'', ''scheduled'')',
          t.tbl || '_public_listing_idx', t.tbl);
        IF (t.schema -> 'fields') ? 'sticky' THEN
          EXECUTE format(
            'CREATE INDEX IF NOT EXISTS %I ON %I ((sticky IS TRUE) DESC, published_at DESC NULLS LAST, id DESC) WHERE status IN (''published'', ''scheduled'')',
            t.tbl || '_sticky_listing_idx', t.tbl);
        END IF;
      END IF;
    END IF;
  END LOOP;
END;
$$;
