//! DDL generation for per-type tables (data-model.md §5). Hand-written SQL: the output
//! needs named CHECK constraints, a stored generated `tsvector` and comments, and must
//! read like the reviewed SQL in a change request.

use sha2::{Digest, Sha256};

use crate::model::{Class, Field, FieldType, ObjectType, Storage, column_name, storage};

/// One migration step. Phases run in order: `Tx` (one transaction), each `Concurrent`
/// alone, `Post` (one transaction), then `Backfill` jobs. PLAN §6.3 only names the
/// first two; the `Post` phase is needed by S2.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Tx(String),
    Concurrent(String),
    /// Transactional, but must run after the `Concurrent` steps (e.g. `ADD CONSTRAINT … USING INDEX`).
    Post(String),
    /// Resumable batched job (data-model.md §12.3).
    Backfill(String),
}

impl Step {
    pub fn sql(&self) -> &str {
        match self {
            Step::Tx(s) | Step::Concurrent(s) | Step::Post(s) | Step::Backfill(s) => s,
        }
    }
}

/// Postgres identifiers are limited to 63 bytes; longer names get a hash suffix.
pub fn ident(name: &str) -> String {
    if name.len() <= 63 {
        return name.to_string();
    }
    let hash = Sha256::digest(name.as_bytes());
    let hex: String = hash.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{}_{hex}", &name[..54])
}

fn quote_lit(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The column definition for a column-backed field, without constraints.
pub fn column_def(ty: &ObjectType, name: &str, f: &Field) -> Option<String> {
    // A slug with `from` is filled by core on create, so it is never NULL.
    let required = f.required || (f.ty == FieldType::Slug && f.from.is_some());
    let not_null = if required { " NOT NULL" } else { "" };
    let default = match (&f.default, f.ty) {
        (Some(serde_json::Value::String(s)), FieldType::Datetime) if s == "now" => {
            " DEFAULT now()".to_string()
        }
        (Some(serde_json::Value::String(s)), _) => format!(" DEFAULT {}", quote_lit(s)),
        (Some(serde_json::Value::Number(n)), _) => format!(" DEFAULT {n}"),
        (Some(serde_json::Value::Bool(b)), _) => format!(" DEFAULT {b}"),
        (None, FieldType::Bool) => " DEFAULT false".to_string(),
        _ => String::new(),
    };
    let not_null = if f.ty == FieldType::Bool {
        " NOT NULL"
    } else {
        not_null
    };
    match storage(ty, name, f) {
        Storage::Column { column, sql_type } => {
            Some(format!("{column} {sql_type}{not_null}{default}"))
        }
        Storage::Fk { column, references } => Some(format!(
            "{column} uuid{not_null} REFERENCES {references}(id) ON DELETE {}",
            f.on_delete().sql()
        )),
        _ => None,
    }
}

/// Named CHECK constraints for one field: (constraint name, expression).
pub fn field_checks(ty: &ObjectType, name: &str, f: &Field) -> Vec<(String, String)> {
    let t = ty.table();
    let mut out = Vec::new();
    let required = f.required || (f.ty == FieldType::Slug && f.from.is_some());
    let nullable = |expr: String| {
        if required {
            expr
        } else {
            format!("{name} IS NULL OR ({expr})")
        }
    };
    match f.ty {
        FieldType::Text => {
            let max = f.max.unwrap_or(255);
            let mut parts = vec![format!("char_length({name}) <= {max}")];
            if let Some(min) = f.min {
                parts.push(format!("char_length({name}) >= {min}"));
            }
            out.push((format!("{t}_{name}_check"), nullable(parts.join(" AND "))));
        }
        FieldType::Slug => out.push((
            format!("{t}_{name}_check"),
            nullable(format!("{name} ~ '^[a-z0-9]+(-[a-z0-9]+)*$'")),
        )),
        FieldType::Int => {
            let mut parts = Vec::new();
            if let Some(min) = f.min {
                parts.push(format!("{name} >= {min}"));
            }
            if let Some(max) = f.max {
                parts.push(format!("{name} <= {max}"));
            }
            if !parts.is_empty() {
                out.push((format!("{t}_{name}_check"), nullable(parts.join(" AND "))));
            }
        }
        FieldType::Enum => {
            let opts: Vec<String> = f.options.iter().map(|o| quote_lit(o)).collect();
            out.push((
                format!("{t}_{name}_check"),
                nullable(format!("{name} IN ({})", opts.join(", "))),
            ));
        }
        FieldType::Url => {
            let schemes = if f.schemes.is_empty() {
                vec!["https".to_string(), "http".to_string()]
            } else {
                f.schemes.clone()
            };
            let re = format!("^({})://", schemes.join("|"));
            out.push((
                format!("{t}_{name}_check"),
                nullable(format!(
                    "char_length({name}) <= 2048 AND {name} ~ {}",
                    quote_lit(&re)
                )),
            ));
        }
        FieldType::Email => out.push((
            format!("{t}_{name}_check"),
            nullable(format!("{name} ~ '^[^@[:space:]]+@[^@[:space:]]+$'")),
        )),
        _ => {}
    }
    for rule in &f.rules {
        let (rname, arg) = rule.split_once(':').unwrap_or((rule.as_str(), ""));
        let op = match rname {
            "gte" => ">=",
            "gt" => ">",
            "lte" => "<=",
            "lt" => "<",
            "ne" => "<>",
            _ => continue, // app-only or compiled elsewhere (unique_with)
        };
        let (Some(a), Some(b)) = (column_name(ty, name), column_name(ty, arg)) else {
            continue;
        };
        out.push((
            format!("{t}_{name}_{rname}_{arg}"),
            format!("{a} IS NULL OR {b} IS NULL OR {a} {op} {b}"),
        ));
    }
    out.into_iter().map(|(n, e)| (ident(&n), e)).collect()
}

fn unique_cols(ty: &ObjectType, cols: &[String]) -> Vec<String> {
    let mut out: Vec<String> = cols.iter().filter_map(|c| column_name(ty, c)).collect();
    if ty.class == Class::Editorial && !out.iter().any(|c| c == "locale") {
        out.insert(0, "locale".into());
    }
    out
}

fn search_column(ty: &ObjectType) -> Option<String> {
    let searchable: Vec<(&String, &Field)> =
        ty.fields.iter().filter(|(_, f)| f.searchable).collect();
    if searchable.is_empty() {
        return None;
    }
    let cfg = quote_lit(&ty.search_config());
    let mut parts = Vec::new();
    for (name, f) in &searchable {
        // richtext contributes through core-maintained `search_text`.
        if matches!(f.ty, FieldType::Text | FieldType::Enum | FieldType::Slug) {
            let w = f.weight.clone().unwrap_or_else(|| "A".into());
            parts.push(format!(
                "setweight(to_tsvector({cfg}::regconfig, coalesce({name}, '')), '{w}')"
            ));
        }
    }
    parts.push(format!(
        "setweight(to_tsvector({cfg}::regconfig, search_text), 'B')"
    ));
    Some(format!(
        "search tsvector GENERATED ALWAYS AS (\n    {}\n  ) STORED",
        parts.join(" ||\n    ")
    ))
}

/// Full DDL for a new type: table, join tables, indexes. All transactional (new table).
pub fn create_type(ty: &ObjectType) -> Vec<Step> {
    if ty.is_taxonomy() {
        let hier = ty.taxonomy.as_ref().is_some_and(|t| t.hierarchical);
        return vec![Step::Tx(format!(
            "INSERT INTO taxonomies (id, hierarchical, label) VALUES ({}, {hier}, {}::jsonb)\n  ON CONFLICT (id) DO UPDATE SET hierarchical = EXCLUDED.hierarchical, label = EXCLUDED.label;",
            quote_lit(&ty.id),
            quote_lit(&serde_json::to_string(&ty.label).unwrap())
        ))];
    }
    let t = ty.table();
    let editorial = ty.class == Class::Editorial;
    let mut cols: Vec<String> = vec!["id uuid PRIMARY KEY".into()];
    if editorial {
        cols.push(
            "status text NOT NULL DEFAULT 'draft'\n    CHECK (status IN ('draft','pending','private','scheduled','published','archived','trash'))".into(),
        );
        cols.push("locale text NOT NULL DEFAULT 'en'".into());
        cols.push("translation_group uuid NOT NULL".into());
    }
    cols.push("author_id uuid REFERENCES users(id) ON DELETE SET NULL".into());
    cols.push("created_at timestamptz NOT NULL DEFAULT now()".into());
    cols.push("updated_at timestamptz NOT NULL DEFAULT now()".into());
    if editorial {
        cols.push("published_at timestamptz".into());
    }
    cols.push("version integer NOT NULL DEFAULT 1".into());

    let mut comments = Vec::new();
    for (name, f) in &ty.fields {
        match column_def(ty, name, f) {
            Some(def) => cols.push(def),
            None => comments.push(match storage(ty, name, f) {
                Storage::Terms => format!("-- {name}: rows in term_assignments"),
                Storage::Ext => format!("-- {name}: ext->'{name}'"),
                Storage::Join { table, .. } => format!("-- {name}: join table {table}"),
                _ => unreachable!(),
            }),
        }
    }
    cols.push("ext jsonb NOT NULL DEFAULT '{}'::jsonb".into());
    if let Some(search) = search_column(ty) {
        cols.push("search_text text NOT NULL DEFAULT ''".into());
        cols.push(search);
    }
    if ty.soft_delete() {
        cols.push("deleted_at timestamptz".into());
    }
    if ty.idempotency() {
        cols.push(format!(
            "idempotency_key text CONSTRAINT {} UNIQUE",
            ident(&format!("{t}_idempotency_key_key"))
        ));
    }
    for (name, f) in &ty.fields {
        for (cname, expr) in field_checks(ty, name, f) {
            cols.push(format!("CONSTRAINT {cname} CHECK ({expr})"));
        }
    }
    let mut uniques: Vec<Vec<String>> = ty
        .fields
        .iter()
        .filter(|(_, f)| f.unique)
        .filter_map(|(n, _)| column_name(ty, n).map(|_| vec![n.clone()]))
        .collect();
    uniques.extend(ty.unique.iter().cloned());
    // Soft-deleted rows must not block re-creation (a cancelled RSVP can be re-made),
    // so uniqueness on soft-delete types is a partial unique index, not a constraint.
    let mut partial_uniques = Vec::new();
    for u in &uniques {
        let cols_sql = unique_cols(ty, u);
        let name = ident(&format!("{t}_{}_key", cols_sql.join("_")));
        if ty.soft_delete() {
            partial_uniques.push(format!(
                "CREATE UNIQUE INDEX {name} ON {t} ({}) WHERE deleted_at IS NULL;",
                cols_sql.join(", ")
            ));
        } else {
            cols.push(format!(
                "CONSTRAINT {name} UNIQUE ({})",
                cols_sql.join(", ")
            ));
        }
    }

    let mut sql = format!("CREATE TABLE {t} (\n  {}", cols.join(",\n  "));
    if !comments.is_empty() {
        sql.push_str(&format!("\n  {}", comments.join("\n  ")));
    }
    sql.push_str("\n);");
    let mut steps = vec![Step::Tx(sql)];
    steps.extend(partial_uniques.into_iter().map(Step::Tx));

    let partial = if ty.soft_delete() {
        " WHERE deleted_at IS NULL"
    } else {
        ""
    };
    let mut index = |cols: Vec<String>, using: &str| {
        let name = ident(&format!("{t}_{}_idx", cols.join("_")));
        steps.push(Step::Tx(format!(
            "CREATE INDEX {name} ON {t}{using} ({}){partial};",
            cols.join(", ")
        )));
    };
    for (name, f) in &ty.fields {
        let fk = matches!(storage(ty, name, f), Storage::Fk { .. });
        if (f.index || fk) && !f.unique {
            if let Some(c) = column_name(ty, name) {
                index(vec![c], "");
            }
        }
    }
    for cols in &ty.indexes {
        index(cols.iter().filter_map(|c| column_name(ty, c)).collect(), "");
    }
    if editorial {
        index(vec!["translation_group".into()], "");
        index(vec!["status".into(), "published_at".into()], "");
    }
    if ty.fields.values().any(|f| f.searchable) {
        let name = ident(&format!("{t}_search_idx"));
        steps.push(Step::Tx(format!(
            "CREATE INDEX {name} ON {t} USING gin (search);"
        )));
    }
    for (name, f) in &ty.fields {
        if let Storage::Join { table, references } = storage(ty, name, f) {
            steps.extend(
                join_table(ty, &table, &references, f.ordered)
                    .into_iter()
                    .map(Step::Tx),
            );
        }
    }
    steps.push(Step::Tx(format!(
        "COMMENT ON TABLE {t} IS {};",
        quote_lit(&format!("cms:type={} version={}", ty.id, ty.version))
    )));
    steps
}

pub fn join_table(ty: &ObjectType, table: &str, references: &str, ordered: bool) -> Vec<String> {
    let owner = format!("{}_id", ty.name());
    let position = if ordered {
        ",\n  position integer NOT NULL DEFAULT 0"
    } else {
        ""
    };
    vec![
        format!(
            "CREATE TABLE {table} (\n  {owner} uuid NOT NULL REFERENCES {}(id) ON DELETE CASCADE,\n  target_id uuid NOT NULL REFERENCES {references}(id) ON DELETE CASCADE{position},\n  PRIMARY KEY ({owner}, target_id)\n);",
            ty.table()
        ),
        format!(
            "CREATE INDEX {} ON {table} (target_id);",
            ident(&format!("{table}_target_idx"))
        ),
    ]
}

/// Minimal core tables the generated DDL references (users, taxonomies, terms).
/// Stand-in for core migrations (E03-01).
pub const CORE_BOOTSTRAP: &str = r#"
CREATE TABLE users (id uuid PRIMARY KEY, email text NOT NULL UNIQUE);
CREATE TABLE taxonomies (id text PRIMARY KEY, hierarchical boolean NOT NULL, label jsonb NOT NULL);
CREATE TABLE terms (
  id uuid PRIMARY KEY, taxonomy text NOT NULL REFERENCES taxonomies(id),
  slug text NOT NULL, name text NOT NULL, parent_id uuid REFERENCES terms(id),
  locale text NOT NULL DEFAULT 'en', ext jsonb NOT NULL DEFAULT '{}'::jsonb,
  UNIQUE (taxonomy, locale, slug)
);
CREATE TABLE term_assignments (
  term_id uuid NOT NULL REFERENCES terms(id) ON DELETE CASCADE,
  type text NOT NULL, object_id uuid NOT NULL, field text NOT NULL, position integer NOT NULL DEFAULT 0,
  PRIMARY KEY (term_id, type, object_id, field)
);
CREATE INDEX term_assignments_object_idx ON term_assignments (type, object_id);
"#;

/// Renders steps as a reviewable SQL file.
pub fn render(steps: &[Step]) -> String {
    let mut out = String::new();
    for s in steps {
        match s {
            Step::Tx(sql) => out.push_str(&format!("{sql}\n\n")),
            Step::Concurrent(sql) => {
                out.push_str(&format!("-- step: outside transaction\n{sql}\n\n"))
            }
            Step::Post(sql) => out.push_str(&format!(
                "-- step: after concurrent steps (transactional)\n{sql}\n\n"
            )),
            Step::Backfill(sql) => out.push_str(&format!(
                "-- step: backfill job (batched, resumable)\n{sql}\n\n"
            )),
        }
    }
    out.trim_end().to_string() + "\n"
}
