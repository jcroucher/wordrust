//! Schema diff v(n) -> v(n+1) and the expand-only classifier (data-model.md §12.2).
//! The strictest change decides the migration's class. Destructive changes are
//! rejected with the expand-only alternative in the message.

use std::fmt;

use crate::ddl::{Step, column_def, field_checks, ident, join_table};
use crate::model::{Class, Field, FieldType, ObjectType, Storage, column_name, storage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MigrationClass {
    /// Metadata or registry only.
    Metadata,
    Additive,
    Backfill,
    /// Not allowed in the MVP.
    Destructive,
}

impl fmt::Display for MigrationClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MigrationClass::Metadata => "metadata",
            MigrationClass::Additive => "additive",
            MigrationClass::Backfill => "backfill",
            MigrationClass::Destructive => "destructive",
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub what: String,
    pub class: MigrationClass,
    /// Why it's rejected and what to do instead (destructive only).
    pub reason: Option<String>,
    /// Needs a human step-up approval even though the class allows it.
    pub step_up: bool,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Migration {
    pub type_id: String,
    pub from: u32,
    pub to: u32,
    pub class: MigrationClass,
    pub changes: Vec<Change>,
}

impl Migration {
    pub fn rejected(&self) -> Vec<&Change> {
        self.changes
            .iter()
            .filter(|c| c.class == MigrationClass::Destructive)
            .collect()
    }

    /// Steps in execution order: transactional DDL, concurrent, post-concurrent, backfills.
    pub fn steps(&self) -> Vec<Step> {
        let all = self.changes.iter().flat_map(|c| c.steps.iter().cloned());
        let (mut tx, mut conc, mut post, mut back) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for s in all {
            match s {
                Step::Tx(_) => tx.push(s),
                Step::Concurrent(_) => conc.push(s),
                Step::Post(_) => post.push(s),
                Step::Backfill(_) => back.push(s),
            }
        }
        tx.extend(conc);
        tx.extend(post);
        tx.extend(back);
        tx
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DiffError {
    DifferentType,
    VersionNotBumped { from: u32, to: u32 },
}

impl fmt::Display for DiffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiffError::DifferentType => f.write_str("the schemas describe different types"),
            DiffError::VersionNotBumped { from, to } => write!(
                f,
                "the schema changed but its version didn't increase (v{from} → v{to}); bump `version`"
            ),
        }
    }
}

impl std::error::Error for DiffError {}

fn change(what: impl Into<String>, class: MigrationClass, steps: Vec<Step>) -> Change {
    Change {
        what: what.into(),
        class,
        reason: None,
        step_up: false,
        steps,
    }
}

fn reject(what: impl Into<String>, reason: impl Into<String>) -> Change {
    Change {
        what: what.into(),
        class: MigrationClass::Destructive,
        reason: Some(reason.into()),
        step_up: false,
        steps: vec![],
    }
}

pub fn diff(old: &ObjectType, new: &ObjectType) -> Result<Migration, DiffError> {
    if old.id != new.id {
        return Err(DiffError::DifferentType);
    }
    if new.version != old.version + 1 {
        return Err(DiffError::VersionNotBumped {
            from: old.version,
            to: new.version,
        });
    }
    let t = new.table();
    let mut changes = Vec::new();

    if old.class != new.class {
        changes.push(reject(
            "change class",
            "`class` is immutable; create a new type and backfill",
        ));
    }

    let renamed_from: Vec<&str> = new
        .fields
        .values()
        .filter_map(|f| f.renamed_from.as_deref())
        .collect();
    for (name, of) in &old.fields {
        if !new.fields.contains_key(name) && !renamed_from.contains(&name.as_str()) {
            changes.push(reject(
                format!("remove field `{name}`"),
                format!("fields are never removed in the MVP; set `deprecated = true, hidden = true` on `{name}` instead"),
            ));
            let _ = of;
        }
    }

    for (name, nf) in &new.fields {
        match (old.fields.get(name), &nf.renamed_from) {
            (None, Some(from)) => changes.push(rename(old, new, from, name, nf)),
            (None, None) => changes.push(add_field(new, name, nf)),
            (Some(of), _) => changes.extend(field_changes(new, &t, name, of, nf)),
        }
    }

    for cols in new.indexes.iter().filter(|c| !old.indexes.contains(c)) {
        let cols_sql: Vec<String> = cols.iter().filter_map(|c| column_name(new, c)).collect();
        let name = ident(&format!("{t}_{}_idx", cols_sql.join("_")));
        changes.push(change(
            format!("add index ({})", cols.join(", ")),
            MigrationClass::Additive,
            vec![Step::Concurrent(format!(
                "CREATE INDEX CONCURRENTLY IF NOT EXISTS {name} ON {t} ({});",
                cols_sql.join(", ")
            ))],
        ));
    }
    for cols in old.indexes.iter().filter(|c| !new.indexes.contains(c)) {
        // Dropping an index loses no data, but N-1 may rely on it for performance: keep it.
        changes.push(change(
            format!(
                "index ({}) no longer declared (kept until cleanup)",
                cols.join(", ")
            ),
            MigrationClass::Metadata,
            vec![],
        ));
    }
    for cols in new.unique.iter().filter(|c| !old.unique.contains(c)) {
        changes.push(add_unique(new, &t, cols));
    }

    if new.aliases != old.aliases {
        changes.push(change("aliases updated", MigrationClass::Metadata, vec![]));
    }

    let class = changes
        .iter()
        .map(|c| c.class)
        .max()
        .unwrap_or(MigrationClass::Metadata);
    Ok(Migration {
        type_id: new.id.clone(),
        from: old.version,
        to: new.version,
        class,
        changes,
    })
}

fn add_field(ty: &ObjectType, name: &str, f: &Field) -> Change {
    let t = ty.table();
    let what = format!("add field `{name}` ({:?})", f.ty).to_lowercase();
    if f.required
        && f.default.is_none()
        && !matches!(
            f.ty,
            FieldType::Bool | FieldType::Terms | FieldType::Json | FieldType::Refs
        )
    {
        return reject(
            what,
            "a new required field without a constant default can't be added to existing rows; add it optional, backfill, then make it required",
        );
    }
    match storage(ty, name, f) {
        Storage::Column { .. } => {
            let mut steps = vec![Step::Tx(format!(
                "ALTER TABLE {t} ADD COLUMN {};",
                column_def(ty, name, f).unwrap()
            ))];
            steps.extend(add_checks(ty, name, f));
            if f.index {
                steps.push(index_concurrently(&t, name));
            }
            if f.unique {
                return Change {
                    steps,
                    ..add_unique_field(ty, &t, name, f, &what)
                };
            }
            change(what, MigrationClass::Additive, steps)
        }
        Storage::Fk { column, references } => {
            // Add the column without the FK, then the FK as NOT VALID + VALIDATE so the
            // referenced table is not locked for a full scan (new column is all NULL anyway).
            let fk = ident(&format!("{t}_{column}_fkey"));
            let not_null = if f.required { " NOT NULL" } else { "" };
            change(
                what,
                MigrationClass::Additive,
                vec![
                    Step::Tx(format!(
                        "ALTER TABLE {t} ADD COLUMN {column} uuid{not_null};"
                    )),
                    Step::Tx(format!(
                        "ALTER TABLE {t} ADD CONSTRAINT {fk} FOREIGN KEY ({column}) REFERENCES {references}(id) ON DELETE {} NOT VALID;",
                        f.on_delete().sql()
                    )),
                    Step::Tx(format!("ALTER TABLE {t} VALIDATE CONSTRAINT {fk};")),
                    index_concurrently(&t, &column),
                ],
            )
        }
        Storage::Join { table, references } => change(
            what,
            MigrationClass::Additive,
            join_table(ty, &table, &references, f.ordered)
                .into_iter()
                .map(Step::Tx)
                .collect(),
        ),
        Storage::Terms | Storage::Ext => change(what, MigrationClass::Metadata, vec![]),
    }
}

fn add_checks(ty: &ObjectType, name: &str, f: &Field) -> Vec<Step> {
    let t = ty.table();
    field_checks(ty, name, f)
        .into_iter()
        .flat_map(|(c, e)| {
            [
                Step::Tx(format!(
                    "ALTER TABLE {t} ADD CONSTRAINT {c} CHECK ({e}) NOT VALID;"
                )),
                Step::Tx(format!("ALTER TABLE {t} VALIDATE CONSTRAINT {c};")),
            ]
        })
        .collect()
}

fn index_concurrently(t: &str, column: &str) -> Step {
    let name = ident(&format!("{t}_{column}_idx"));
    Step::Concurrent(format!(
        "CREATE INDEX CONCURRENTLY IF NOT EXISTS {name} ON {t} ({column});"
    ))
}

fn unique_columns(ty: &ObjectType, cols: &[String]) -> Vec<String> {
    let mut out: Vec<String> = cols.iter().filter_map(|c| column_name(ty, c)).collect();
    if ty.class == Class::Editorial && !out.iter().any(|c| c == "locale") {
        out.insert(0, "locale".into());
    }
    out
}

fn unique_steps(t: &str, cols: &[String]) -> Vec<Step> {
    let name = ident(&format!("{t}_{}_key", cols.join("_")));
    vec![
        Step::Concurrent(format!(
            "CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS {name} ON {t} ({});",
            cols.join(", ")
        )),
        Step::Post(format!(
            "ALTER TABLE {t} ADD CONSTRAINT {name} UNIQUE USING INDEX {name};"
        )),
    ]
}

fn add_unique(ty: &ObjectType, t: &str, cols: &[String]) -> Change {
    let cols_sql = unique_columns(ty, cols);
    // May fail on existing duplicates; the dry run reports them. Classed backfill.
    change(
        format!("add unique ({})", cols.join(", ")),
        MigrationClass::Backfill,
        unique_steps(t, &cols_sql),
    )
}

fn add_unique_field(ty: &ObjectType, t: &str, name: &str, _f: &Field, what: &str) -> Change {
    let mut c = add_unique(ty, t, &[name.to_string()]);
    c.what = what.to_string();
    // A brand-new column is all NULL, so uniqueness can't fail: additive.
    c.class = MigrationClass::Additive;
    c
}

fn rename(old: &ObjectType, new: &ObjectType, from: &str, to: &str, nf: &Field) -> Change {
    let what = format!("rename `{from}` -> `{to}`");
    let Some(of) = old.fields.get(from) else {
        return reject(
            what,
            format!(
                "`renamed_from = \"{from}\"` names a field that doesn't exist in v{}",
                old.version
            ),
        );
    };
    if of.ty != nf.ty {
        return reject(
            what,
            "a rename can't also change the type; rename first, then add a new field",
        );
    }
    if new.aliases.get(from).map(String::as_str) != Some(to) {
        // The builder writes this; a hand-edited schema without it is still classified.
    }
    let t = new.table();
    let (Some(old_col), Some(new_col)) = (column_name(old, from), column_name(new, to)) else {
        // ext/terms/join-backed: a key or row rewrite, no column.
        return change(what, MigrationClass::Backfill, vec![]);
    };
    let mut relaxed = nf.clone();
    relaxed.required = false; // NOT NULL comes later, after the backfill
    let mut steps = match storage(new, to, nf) {
        Storage::Fk { .. } => add_field(new, to, &relaxed).steps,
        _ => {
            let mut s = vec![Step::Tx(format!(
                "ALTER TABLE {t} ADD COLUMN {};",
                column_def(new, to, &relaxed).unwrap()
            ))];
            s.extend(add_checks(new, to, nf));
            s
        }
    };
    steps.push(Step::Tx(format!(
        "COMMENT ON COLUMN {t}.{old_col} IS 'cms:deprecated alias-of={new_col} since=v{}';",
        new.version
    )));
    steps.push(Step::Tx(rename_sync_trigger(&t, &old_col, &new_col)));
    // Batched on `id > $1` (the checkpoint), `$2` rows at a time; the runner
    // repeats it until it updates nothing (E10-08).
    steps.push(Step::Backfill(format!(
        "UPDATE {t} AS t SET {new_col} = t.{old_col}\n  FROM (SELECT id FROM {t} WHERE id > $1 AND {new_col} IS NULL AND {old_col} IS NOT NULL ORDER BY id LIMIT $2) AS b\n WHERE t.id = b.id RETURNING t.id;"
    )));
    steps.push(Step::Backfill(format!(
        "DO $cms$ BEGIN\n  IF EXISTS (SELECT 1 FROM {t} WHERE {old_col} IS NOT NULL AND {old_col} IS DISTINCT FROM {new_col}) THEN\n    RAISE EXCEPTION 'rename {old_col} -> {new_col}: rows still differ after the backfill';\n  END IF;\nEND $cms$;"
    )));
    change(what, MigrationClass::Backfill, steps)
}

/// Name of the trigger (and its function) that keeps a renamed field's old and
/// new columns equal until physical cleanup drops the old one.
pub fn rename_trigger_name(table: &str, new_col: &str) -> String {
    format!("cms_rename_{table}_{new_col}")
}

/// Dual write (data-model §13.2): whichever release writes the row, the old
/// code or the new, both columns end up equal. On insert the column that was
/// given fills the other; on update the column that changed wins.
pub fn rename_sync_trigger(t: &str, old_col: &str, new_col: &str) -> String {
    let name = rename_trigger_name(t, new_col);
    format!(
        "CREATE OR REPLACE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $cms$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.{new_col} IS NULL THEN NEW.{new_col} := NEW.{old_col};
    ELSIF NEW.{old_col} IS NULL THEN NEW.{old_col} := NEW.{new_col};
    END IF;
  ELSIF NEW.{new_col} IS DISTINCT FROM OLD.{new_col} THEN
    NEW.{old_col} := NEW.{new_col};
  ELSIF NEW.{old_col} IS DISTINCT FROM OLD.{old_col} THEN
    NEW.{new_col} := NEW.{old_col};
  END IF;
  RETURN NEW;
END $cms$;
CREATE OR REPLACE TRIGGER {name} BEFORE INSERT OR UPDATE ON {t}
  FOR EACH ROW EXECUTE FUNCTION {name}();"
    )
}

fn field_changes(ty: &ObjectType, t: &str, name: &str, of: &Field, nf: &Field) -> Vec<Change> {
    use MigrationClass::*;
    let mut out = Vec::new();
    if of.ty != nf.ty {
        out.push(reject(
            format!("change type of `{name}` ({:?} -> {:?})", of.ty, nf.ty).to_lowercase(),
            "types never change in place; add a new field, backfill it, and deprecate the old one",
        ));
        return out;
    }
    if !of.is_deprecated() && nf.is_deprecated() {
        out.push(change(
            format!("deprecate `{name}`"),
            Additive,
            column_name(ty, name)
                .map(|c| {
                    vec![Step::Tx(format!(
                        "COMMENT ON COLUMN {t}.{c} IS 'cms:deprecated since=v{}';",
                        ty.version
                    ))]
                })
                .unwrap_or_default(),
        ));
    }
    match (of.required, nf.required) {
        (false, true) => {
            let c = column_name(ty, name).unwrap_or_else(|| name.to_string());
            let k = ident(&format!("{t}_{c}_not_null"));
            out.push(change(
                format!("make `{name}` required"),
                Backfill,
                vec![
                    Step::Tx(format!("ALTER TABLE {t} ADD CONSTRAINT {k} CHECK ({c} IS NOT NULL) NOT VALID;")),
                    Step::Backfill(format!("-- fill NULL {c} (needs a default or a data step), then:\nALTER TABLE {t} VALIDATE CONSTRAINT {k};")),
                ],
            ))
        }
        (true, false) => {
            let c = column_name(ty, name).unwrap_or_else(|| name.to_string());
            let mut ch = change(
                format!("make `{name}` optional"),
                Additive,
                vec![Step::Tx(format!(
                    "ALTER TABLE {t} ALTER COLUMN {c} DROP NOT NULL;"
                ))],
            );
            ch.reason = Some("warning: release N-1 may assume a value".into());
            out.push(ch)
        }
        _ => {}
    }
    // Bounds: widening is additive (replace CHECK), narrowing is destructive.
    let widened = |o: Option<i64>, n: Option<i64>, upper: bool| match (o, n) {
        (Some(o), Some(n)) if o != n => Some(if upper { n > o } else { n < o }),
        (Some(_), None) => Some(true),
        (None, Some(_)) => Some(false),
        _ => None,
    };
    let default_max = if nf.ty == FieldType::Text {
        Some(255)
    } else {
        None
    };
    for (label, o, n, upper) in [
        ("max", of.max.or(default_max), nf.max.or(default_max), true),
        ("min", of.min, nf.min, false),
    ] {
        match widened(o, n, upper) {
            Some(true) => out.push(change(format!("widen `{name}` {label}"), Additive, replace_checks(ty, t, name, nf))),
            Some(false) => out.push(reject(
                format!("narrow `{name}` {label}"),
                "existing rows may violate a tighter bound; add a new field with the new bound and deprecate this one",
            )),
            None => {}
        }
    }
    let added: Vec<&String> = nf
        .options
        .iter()
        .filter(|o| !of.options.contains(o))
        .collect();
    let removed: Vec<&String> = of
        .options
        .iter()
        .filter(|o| !nf.options.contains(o))
        .collect();
    if !removed.is_empty() {
        out.push(reject(
            format!("remove enum option(s) {removed:?} from `{name}`"),
            "enum options are deprecate-only",
        ));
    } else if !added.is_empty() {
        out.push(change(
            format!("add enum option(s) {added:?} to `{name}`"),
            Additive,
            replace_checks(ty, t, name, nf),
        ));
    }
    if nf.ty == FieldType::Ref && of.on_delete() != nf.on_delete() {
        let col = column_name(ty, name).unwrap();
        let fk = ident(&format!("{t}_{col}_v{}_fkey", ty.version));
        let target = crate::model::table_for(nf.to.as_deref().unwrap_or_default());
        out.push(change(
            format!("change `{name}` on_delete {:?} -> {:?}", of.on_delete(), nf.on_delete()).to_lowercase(),
            Backfill,
            vec![
                Step::Tx(format!(
                    "ALTER TABLE {t} ADD CONSTRAINT {fk} FOREIGN KEY ({col}) REFERENCES {target}(id) ON DELETE {} NOT VALID;",
                    nf.on_delete().sql()
                )),
                Step::Backfill(format!("ALTER TABLE {t} VALIDATE CONSTRAINT {fk};\n-- old FK dropped only by physical cleanup")),
            ],
        ));
    }
    if of.to != nf.to || of.taxonomy != nf.taxonomy {
        out.push(reject(
            format!("retarget `{name}`"),
            "a reference target never changes; add a new field",
        ));
    }
    if !of.index
        && nf.index
        && let Some(c) = column_name(ty, name)
    {
        out.push(change(
            format!("index `{name}`"),
            Additive,
            vec![index_concurrently(t, &c)],
        ));
    }
    if !of.unique && nf.unique {
        out.push(add_unique(ty, t, &[name.to_string()]));
    }
    match (of.pii(), nf.pii()) {
        (false, true) => out.push(change(format!("mark `{name}` pii"), Metadata, vec![])),
        (true, false) => {
            let mut c = change(format!("unmark `{name}` pii"), Metadata, vec![]);
            c.step_up = true;
            out.push(c)
        }
        _ => {}
    }
    if of.searchable != nf.searchable {
        out.push(reject(
            format!("change `{name}` searchable"),
            "the generated `search` column can't be altered in place; S2 open item (rebuild via new column + swap)",
        ));
    }
    if of.rules != nf.rules {
        out.push(change(
            format!("change `{name}` rules"),
            Additive,
            replace_checks(ty, t, name, nf),
        ));
    }
    out
}

/// Drop-and-re-add the field's CHECKs as NOT VALID + VALIDATE.
fn replace_checks(ty: &ObjectType, t: &str, name: &str, nf: &Field) -> Vec<Step> {
    let mut steps = Vec::new();
    for (c, e) in field_checks(ty, name, nf) {
        let tmp = ident(&format!("{c}_v{}", ty.version));
        steps.push(Step::Tx(format!(
            "ALTER TABLE {t} ADD CONSTRAINT {tmp} CHECK ({e}) NOT VALID;"
        )));
        steps.push(Step::Tx(format!(
            "ALTER TABLE {t} VALIDATE CONSTRAINT {tmp};"
        )));
        steps.push(Step::Tx(format!(
            "ALTER TABLE {t} DROP CONSTRAINT IF EXISTS {c};"
        )));
    }
    steps
}
