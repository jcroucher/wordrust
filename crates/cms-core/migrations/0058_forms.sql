-- E16c-06 forms: a form's definition, and what visitors sent with it.
CREATE TABLE forms (
  id             uuid PRIMARY KEY,
  slug           text NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9][a-z0-9-]{0,63}$'),
  title          text NOT NULL,
  -- [{name, type, label, required, options, multiple, min, max, minlength,
  --   maxlength, placeholder, default, max_bytes, file_types}]
  fields         jsonb NOT NULL DEFAULT '[]',
  submit_label   text NOT NULL DEFAULT 'Send',
  -- [{to, subject, body, html}]: minijinja templates (crate::forms).
  mail           jsonb NOT NULL DEFAULT '[]',
  -- {sent, invalid}: what the visitor is told.
  messages       jsonb NOT NULL DEFAULT '{}',
  -- Submissions older than this are deleted (0 keeps them).
  retention_days integer NOT NULL DEFAULT 365 CHECK (retention_days >= 0),
  -- Where an imported form came from (`cf7:<post id>`).
  origin         text,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now()
);

-- Pages that show a form are tagged `forms`.
CREATE TRIGGER cms_cache AFTER INSERT OR UPDATE OR DELETE ON forms
  FOR EACH ROW EXECUTE FUNCTION cms_cache_shared('forms');

-- Personal data. Append-only: rows are never changed, only deleted (by an
-- editor, or by the retention purge). Imported messages whose form didn't
-- come over have no form.
CREATE TABLE form_submissions (
  id         uuid PRIMARY KEY,
  form_id    uuid REFERENCES forms (id) ON DELETE SET NULL,
  form_title text NOT NULL,
  data       jsonb NOT NULL,
  -- {field: media id} of private uploads.
  files      jsonb NOT NULL DEFAULT '{}',
  remote_ip  text,
  -- `flamingo:<post id>` for imported messages.
  origin     text UNIQUE,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX form_submissions_form_idx ON form_submissions (form_id, created_at DESC, id DESC);
CREATE INDEX form_submissions_created_idx ON form_submissions (created_at);
