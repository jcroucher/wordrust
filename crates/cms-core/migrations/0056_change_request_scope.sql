-- E16a-11: a change request asked from the visual editor's "Ask AI about
-- this" is scoped to the selection: {theme, template, cms_id, section, label,
-- files}. The checks gate fails changes outside `files` until the user
-- widens the scope (sets it to NULL).

ALTER TABLE change_requests ADD COLUMN scope jsonb;
