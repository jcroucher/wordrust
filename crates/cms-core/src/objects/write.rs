//! Writing objects: create, update (optimistic lock) and trash.

use std::future::Future;
use std::pin::Pin;

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, Postgres, QueryBuilder};
use uuid::Uuid;

use super::read::{load_row, to_api};
use super::shape::Shape;
use super::values::{self, Bind, Prepared};
use super::{Actor, STATUSES, Writer, content_type};
use crate::audit;
use crate::auth::Role;
use crate::extension::events;
use crate::extension::intercept::{self, Op};
use cms_schema::model::Class;

use crate::error::{ApiError, ApiResult, pg_code, pg_constraint};
use crate::routes::{self, PathInputs};
use crate::slug;
use crate::state::AppState;
use crate::terms;

/// Most `-N` suffixes tried when a derived slug is taken.
const MAX_SLUG_SUFFIX: u32 = 200;
/// Deepest page tree walked when re-routing children.
const MAX_DEPTH: u32 = 32;

/// Status, publish date and author, validated from the input's system keys.
struct System {
    status: String,
    published_at: Option<DateTime<Utc>>,
    author_id: Option<Uuid>,
}

fn system_fields(
    input: &Map<String, Value>,
    writer: &Writer<'_>,
    current: Option<&Map<String, Value>>,
) -> ApiResult<System> {
    let cur_str = |k: &str| current.and_then(|c| c.get(k)).and_then(Value::as_str);
    let status = match input.get("status") {
        Some(Value::String(s)) if STATUSES.contains(&s.as_str()) => s.clone(),
        Some(_) => return Err(ApiError::field("status", "Unknown status.")),
        None => cur_str("status").unwrap_or("draft").to_string(),
    };
    let published_at = match input.get("published_at") {
        Some(Value::Null) => None,
        Some(v) => Some(values::parse_datetime(v).map_err(|m| ApiError::field("published_at", m))?),
        None => cur_str("published_at")
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.to_utc()),
    };
    let published_at = match status.as_str() {
        "published" => Some(published_at.unwrap_or_else(Utc::now)),
        "scheduled" if published_at.is_none() => {
            return Err(ApiError::field("published_at", "Choose when to publish."));
        }
        _ => published_at,
    };
    // Scheduling for a time that has passed publishes now (as WordPress does), so
    // a `scheduled` row always waits for the scheduler (E04-05).
    let status = if status == "scheduled" && published_at.is_some_and(|p| p <= Utc::now()) {
        "published".to_string()
    } else {
        status
    };
    let current_author = cur_str("author_id").and_then(|s| s.parse().ok());
    let author_id = match input.get("author_id") {
        Some(v) if !v.is_null() => {
            let id = values::parse_uuid(v).map_err(|m| ApiError::field("author_id", m))?;
            if Some(id) != current_author && writer.actor().is_some_and(|a| a.role == Role::Author)
            {
                return Err(ApiError::forbidden("Authors can't change the author."));
            }
            Some(id)
        }
        _ => current_author.or(current.is_none().then(|| writer.user_id()).flatten()),
    };
    Ok(System {
        status,
        published_at,
        author_id,
    })
}

/// Whether visitors may see an item. A `scheduled` item becomes visible at its
/// time even before the scheduler flips it to `published`.
pub(super) fn is_public(status: &str, published_at: Option<DateTime<Utc>>) -> bool {
    status == "published"
        || (status == "scheduled" && published_at.is_some_and(|p| p <= Utc::now()))
}

/// Picks the slug and canonical path. A derived slug gets `-2`, `-3`… until both
/// the slug (when unique) and the path are free; an explicit slug must be free.
async fn choose_path(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    id: Uuid,
    merged: &Map<String, Value>,
    explicit_slug: Option<&str>,
    date: DateTime<Utc>,
) -> ApiResult<(Option<String>, String)> {
    let parent_path = match &shape.parent {
        Some((name, _)) => match merged
            .get(*name)
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
        {
            Some(parent) => routes::canonical_path(conn, &shape.ty.id, parent).await?,
            None => None,
        },
        None => None,
    };
    let field = |name: &str| merged.get(name).and_then(Value::as_str).map(str::to_string);
    let Some((slug_field, from)) = shape.slug else {
        let path = routes::expand(
            shape.ty,
            &PathInputs {
                slug: &id.to_string(),
                date,
                parent_path: parent_path.as_deref(),
                field: &field,
            },
        );
        return Ok((None, path));
    };
    let base = match explicit_slug {
        Some(s) => s.to_string(),
        None => from
            .and_then(|f| merged.get(f))
            .and_then(Value::as_str)
            .and_then(slug::slugify)
            .unwrap_or_else(|| "item".into()),
    };
    for n in 1..=MAX_SLUG_SUFFIX {
        let candidate = if n == 1 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        let path = routes::expand(
            shape.ty,
            &PathInputs {
                slug: &candidate,
                date,
                parent_path: parent_path.as_deref(),
                field: &field,
            },
        );
        let slug_free =
            !shape.slug_unique || slug_free(conn, shape, slug_field, &candidate, id).await?;
        if slug_free && routes::is_available(conn, &path, &shape.ty.id, id).await? {
            return Ok((Some(candidate), path));
        }
        if explicit_slug.is_some() {
            return Err(ApiError::conflict(
                "slug_taken",
                format!("The slug “{candidate}” is already used ({path})."),
            ));
        }
    }
    Err(ApiError::conflict(
        "slug_taken",
        "Couldn't find a free slug.",
    ))
}

async fn slug_free(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    field: &str,
    candidate: &str,
    id: Uuid,
) -> sqlx::Result<bool> {
    let mut q = QueryBuilder::<Postgres>::new("SELECT NOT EXISTS (SELECT 1 FROM ");
    q.push(&shape.table)
        .push(" t WHERE t.locale = ")
        .push_bind(routes::LOCALE)
        .push(" AND t.")
        .push(field)
        .push(" = ")
        .push_bind(candidate.to_string())
        .push(" AND t.id <> ")
        .push_bind(id)
        .push(")");
    q.build_query_scalar().fetch_one(conn).await
}

/// The explicit slug in the input: `Some` only for a non-empty string.
fn explicit_slug<'a>(shape: &Shape<'_>, input: &'a Map<String, Value>) -> Option<&'a str> {
    let (field, _) = shape.slug?;
    input
        .get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn push_bind(q: &mut QueryBuilder<Postgres>, bind: &Bind) {
    match bind {
        Bind::Text { value, cast } => {
            q.push_bind(value.clone()).push("::").push(*cast);
        }
        Bind::Json(value) => {
            q.push_bind(value.clone()).push("::jsonb");
        }
    }
}

fn search_text(shape: &Shape<'_>, merged: &Map<String, Value>) -> String {
    let mut out = String::new();
    for (field, _) in &shape.search_richtext {
        if let Some(doc) = merged.get(*field) {
            values::richtext_plain_text(doc, &mut out);
        }
    }
    out.trim().to_string()
}

/// Maps constraint violations to field errors.
fn write_error(e: sqlx::Error) -> ApiError {
    let constraint = pg_constraint(&e).unwrap_or_default();
    match pg_code(&e).as_deref() {
        Some("23505") => ApiError::conflict(
            "conflict",
            format!("A unique value is already used ({constraint})."),
        ),
        Some("23503") => ApiError::new(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_reference",
            format!("A referenced item doesn't exist ({constraint})."),
        ),
        Some("23514") => ApiError::new(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "validation_failed",
            format!("A value is out of range ({constraint})."),
        ),
        _ => e.into(),
    }
}

/// Merges input field values over the current row (API shape), for path and search.
fn merged_view(
    shape: &Shape<'_>,
    current: Option<&Map<String, Value>>,
    input: &Map<String, Value>,
) -> Map<String, Value> {
    let mut merged = Map::new();
    if let Some(row) = current {
        for (name, f) in &shape.ty.fields {
            let column = match cms_schema::model::storage(shape.ty, name, f) {
                cms_schema::model::Storage::Column { column, .. }
                | cms_schema::model::Storage::Fk { column, .. } => column,
                _ => continue,
            };
            if let Some(v) = row.get(&column) {
                merged.insert(name.clone(), v.clone());
            }
        }
    }
    for (k, v) in input {
        if shape.ty.fields.contains_key(k) {
            merged.insert(k.clone(), v.clone());
        }
    }
    merged
}

pub(super) async fn record_revision(
    conn: &mut PgConnection,
    type_id: &str,
    id: Uuid,
    data: &Value,
    author: Option<Uuid>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO revisions (type, object_id, rev, data, author_id)
         SELECT $1, $2, coalesce(max(rev), 0) + 1, $3, $4
           FROM revisions WHERE type = $1 AND object_id = $2",
    )
    .bind(type_id)
    .bind(id)
    .bind(data)
    .bind(author)
    .execute(conn)
    .await?;
    Ok(())
}

async fn assign_terms(
    conn: &mut PgConnection,
    type_id: &str,
    id: Uuid,
    prepared: &Prepared,
) -> ApiResult<()> {
    for (field, taxonomy, ids) in &prepared.terms {
        terms::assign(conn, type_id, id, field, taxonomy, ids).await?;
    }
    Ok(())
}

/// Creates an object. Input keys are field names plus `status`, `published_at`
/// and `author_id`.
pub async fn create(
    state: &AppState,
    actor: &Actor,
    type_id: &str,
    input: &Map<String, Value>,
) -> ApiResult<Value> {
    content_type(state, type_id)?;
    if !actor.role.can_create(type_id) {
        return Err(ApiError::forbidden("You can't create this kind of item."));
    }
    let mut tx = state.pool.begin().await?;
    let api = create_in(&mut tx, state, &Writer::User(actor), type_id, input).await?;
    tx.commit().await?;
    Ok(api)
}

/// [`create`] inside the caller's transaction, without the role check (the
/// caller has done its own: the API checks the user's role, the module host the
/// module's grants). Records (`class = "record"`) have no status, slug or route.
/// The `content.before-save@1` and `content.after-save@1` interceptors run
/// around it, in the same transaction (E08-07).
pub async fn create_in(
    conn: &mut PgConnection,
    state: &AppState,
    writer: &Writer<'_>,
    type_id: &str,
    input: &Map<String, Value>,
) -> ApiResult<Value> {
    content_type(state, type_id)?;
    // A user's permission is checked before any module's interceptor sees
    // the write (the same check `create` makes; repeated for callers that
    // come straight here).
    if let Some(actor) = writer.actor()
        && !actor.role.can_create(type_id)
    {
        return Err(ApiError::forbidden("You can't create this kind of item."));
    }
    let mut input = input.clone();
    intercept::before_save(conn, state, writer, type_id, Op::Create, None, &mut input).await?;
    let api = create_inner(conn, state, writer, type_id, &input).await?;
    intercept::after_save(conn, state, writer, type_id, Op::Create, &api).await?;
    Ok(api)
}

async fn create_inner(
    conn: &mut PgConnection,
    state: &AppState,
    writer: &Writer<'_>,
    type_id: &str,
    input: &Map<String, Value>,
) -> ApiResult<Value> {
    let ty = &content_type(state, type_id)?;
    if ty.class == Class::Record {
        return create_record(conn, state, writer, type_id, input).await;
    }
    let shape = Shape::of(ty);
    let mut prepared = values::prepare(ty, input, true).map_err(ApiError::validation)?;
    check_theme_sections(state, ty, input)?;
    let sys = system_fields(input, writer, None)?;
    if sys.status == "trash" {
        return Err(ApiError::field(
            "status",
            "New items can't be in the trash.",
        ));
    }
    let id = Uuid::now_v7();
    let merged = merged_view(&shape, None, input);
    let date = sys.published_at.unwrap_or_else(Utc::now);
    let (slug, path) = choose_path(
        conn,
        &shape,
        id,
        &merged,
        explicit_slug(&shape, input),
        date,
    )
    .await?;
    if let (Some((field, _)), Some(slug)) = (shape.slug, &slug) {
        prepared.columns.retain(|(c, _)| c != field);
        prepared.columns.push((
            field.to_string(),
            Bind::Text {
                value: Some(slug.clone()),
                cast: "text",
            },
        ));
    }

    let mut q = QueryBuilder::<Postgres>::new("INSERT INTO ");
    q.push(&shape.table)
        .push(" (id, translation_group, author_id, status, published_at, ext");
    if shape.has_search {
        q.push(", search_text");
    }
    for (column, _) in &prepared.columns {
        q.push(", ").push(column);
    }
    q.push(") VALUES (")
        .push_bind(id)
        .push(", ")
        .push_bind(id)
        .push(", ")
        .push_bind(sys.author_id)
        .push(", ")
        .push_bind(&sys.status)
        .push(", ")
        .push_bind(sys.published_at)
        .push(", ")
        .push_bind(Value::Object(prepared.ext.clone()));
    if shape.has_search {
        q.push(", ").push_bind(search_text(&shape, &merged));
    }
    for (_, bind) in &prepared.columns {
        q.push(", ");
        push_bind(&mut q, bind);
    }
    q.push(")");
    q.build().execute(&mut *conn).await.map_err(write_error)?;

    assign_terms(conn, type_id, id, &prepared).await?;
    routes::set_canonical(conn, type_id, id, &path, false).await?;
    let row = load_row(conn, &shape, id, false)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let api = to_api(conn, state, ty, &row).await?;
    record_revision(conn, type_id, id, &api, writer.user_id()).await?;
    audit::record(
        &mut *conn,
        writer.user_id(),
        "object.create",
        Some(&format!("{type_id}/{id}")),
        writer.audit_details(json!({ "status": sys.status })),
    )
    .await?;
    // `published@1` fires on the transition to the `published` status: on this
    // save, or later from the scheduler (`publish_due`).
    let published = sys.status == "published";
    events::object_written(conn, type_id, &api, writer.user_id(), false, published).await?;
    Ok(api)
}

/// Creates a record: no status, slug, route or revisions; audited.
async fn create_record(
    conn: &mut PgConnection,
    state: &AppState,
    writer: &Writer<'_>,
    type_id: &str,
    input: &Map<String, Value>,
) -> ApiResult<Value> {
    let ty = &content_type(state, type_id)?;
    let shape = Shape::of(ty);
    let prepared = values::prepare(ty, input, true).map_err(ApiError::validation)?;
    let id = Uuid::now_v7();
    let merged = merged_view(&shape, None, input);
    let mut q = QueryBuilder::<Postgres>::new("INSERT INTO ");
    q.push(&shape.table).push(" (id, author_id, ext");
    if shape.has_search {
        q.push(", search_text");
    }
    for (column, _) in &prepared.columns {
        q.push(", ").push(column);
    }
    q.push(") VALUES (")
        .push_bind(id)
        .push(", ")
        .push_bind(writer.user_id())
        .push(", ")
        .push_bind(Value::Object(prepared.ext.clone()));
    if shape.has_search {
        q.push(", ").push_bind(search_text(&shape, &merged));
    }
    for (_, bind) in &prepared.columns {
        q.push(", ");
        push_bind(&mut q, bind);
    }
    q.push(")");
    q.build().execute(&mut *conn).await.map_err(write_error)?;
    assign_terms(conn, type_id, id, &prepared).await?;
    let row = load_row(conn, &shape, id, false)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let api = to_api(conn, state, ty, &row).await?;
    audit::record(
        &mut *conn,
        writer.user_id(),
        "object.create",
        Some(&format!("{type_id}/{id}")),
        writer.audit_details(json!({})),
    )
    .await?;
    events::object_written(conn, type_id, &api, writer.user_id(), false, false).await?;
    Ok(api)
}

/// Updates an object. `input.version` must match the stored version (else 409);
/// fields not in the input are left alone.
pub async fn update(
    state: &AppState,
    actor: &Actor,
    type_id: &str,
    id: Uuid,
    input: &Map<String, Value>,
) -> ApiResult<Value> {
    let mut tx = state.pool.begin().await?;
    let api = update_in(&mut tx, state, &Writer::User(actor), type_id, id, input).await?;
    // The save supersedes the editor's autosave.
    super::revisions::clear_autosave(&mut tx, type_id, id, actor.id).await?;
    tx.commit().await?;
    Ok(api)
}

/// [`update`] inside the caller's transaction. For [`Writer::User`] the role
/// and ownership checks apply; for modules the host has checked grants. The
/// save interceptors run around it, as for [`create_in`].
pub async fn update_in(
    conn: &mut PgConnection,
    state: &AppState,
    writer: &Writer<'_>,
    type_id: &str,
    id: Uuid,
    input: &Map<String, Value>,
) -> ApiResult<Value> {
    let ty = content_type(state, type_id)?;
    // A user's permission is checked before any module's interceptor sees
    // the write; `update_inner` checks again on the locked row.
    if let Some(actor) = writer.actor() {
        let row = load_row(conn, &Shape::of(&ty), id, false)
            .await?
            .filter(|r| !is_deleted(r))
            .ok_or_else(ApiError::not_found)?;
        let owner = row
            .get("author_id")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok());
        if !actor.role.can_edit(actor.id, type_id, owner) {
            return Err(ApiError::forbidden("You can't edit this item."));
        }
    }
    let mut input = input.clone();
    intercept::before_save(
        conn,
        state,
        writer,
        type_id,
        Op::Update,
        Some(id),
        &mut input,
    )
    .await?;
    let api = update_inner(conn, state, writer, type_id, id, &input).await?;
    intercept::after_save(conn, state, writer, type_id, Op::Update, &api).await?;
    Ok(api)
}

async fn update_inner(
    conn: &mut PgConnection,
    state: &AppState,
    writer: &Writer<'_>,
    type_id: &str,
    id: Uuid,
    input: &Map<String, Value>,
) -> ApiResult<Value> {
    let ty = &content_type(state, type_id)?;
    let shape = Shape::of(ty);
    let expected = input
        .get("version")
        .and_then(Value::as_i64)
        .ok_or_else(|| ApiError::field("version", "Send the version you edited."))?;
    let mut prepared = values::prepare(ty, input, false).map_err(ApiError::validation)?;
    check_theme_sections(state, ty, input)?;

    let row = load_row(conn, &shape, id, true)
        .await?
        .filter(|r| !is_deleted(r))
        .ok_or_else(ApiError::not_found)?;
    let owner = row
        .get("author_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok());
    if let Some(actor) = writer.actor()
        && !actor.role.can_edit(actor.id, type_id, owner)
    {
        return Err(ApiError::forbidden("You can't edit this item."));
    }
    let current_version = row
        .get("version")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    if current_version != expected {
        return Err(ApiError::conflict(
            "version_conflict",
            format!(
                "Someone else saved this item (version {current_version}). Reload to see their changes."
            ),
        ));
    }
    if ty.class == Class::Record {
        return update_record(conn, state, writer, &shape, id, &prepared).await;
    }
    let sys = system_fields(input, writer, Some(&row))?;
    let was_public = is_public(
        row.get("status")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        row.get("published_at")
            .and_then(Value::as_str)
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.to_utc()),
    );
    let was_published = row.get("status").and_then(Value::as_str) == Some("published");
    let mut merged = merged_view(&shape, Some(&row), input);
    if let Some((name, _)) = &shape.parent {
        check_parent(conn, &shape, id, merged.get(*name)).await?;
    }
    // An emptied slug is re-derived from its source field.
    if let Some((field, _)) = shape.slug
        && input
            .get(field)
            .is_some_and(|v| v.is_null() || v.as_str() == Some(""))
    {
        merged.remove(field);
    }
    let created_at = row
        .get("created_at")
        .and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.to_utc())
        .unwrap_or_else(Utc::now);
    let date = sys.published_at.unwrap_or(created_at);
    let explicit = match shape.slug {
        Some((field, _)) => merged
            .get(field)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        None => None,
    };
    // A kept slug is explicit too: a move that collides is an error, never a silent rename.
    let (slug, path) = choose_path(conn, &shape, id, &merged, explicit.as_deref(), date).await?;
    if let (Some((field, _)), Some(slug)) = (shape.slug, &slug) {
        prepared.columns.retain(|(c, _)| c != field);
        prepared.columns.push((
            field.to_string(),
            Bind::Text {
                value: Some(slug.clone()),
                cast: "text",
            },
        ));
        merged.insert(field.to_string(), json!(slug));
    }

    let mut q = QueryBuilder::<Postgres>::new("UPDATE ");
    q.push(&shape.table)
        .push(" SET version = version + 1, updated_at = now(), status = ")
        .push_bind(&sys.status)
        .push(", published_at = ")
        .push_bind(sys.published_at)
        .push(", author_id = ")
        .push_bind(sys.author_id)
        .push(", ext = ext || ")
        .push_bind(Value::Object(prepared.ext.clone()));
    if shape.has_search {
        q.push(", search_text = ")
            .push_bind(search_text(&shape, &merged));
    }
    for (column, bind) in &prepared.columns {
        q.push(", ").push(column).push(" = ");
        push_bind(&mut q, bind);
    }
    q.push(" WHERE id = ").push_bind(id);
    q.build().execute(&mut *conn).await.map_err(write_error)?;

    assign_terms(conn, type_id, id, &prepared).await?;
    let old_path = routes::canonical_path(conn, type_id, id).await?;
    routes::set_canonical(conn, type_id, id, &path, was_public).await?;
    if shape.parent.is_some() && old_path.as_deref() != Some(path.as_str()) {
        reroute_children(conn, &shape, id, 0).await?;
    }
    let row = load_row(conn, &shape, id, false)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let api = to_api(conn, state, ty, &row).await?;
    record_revision(conn, type_id, id, &api, writer.user_id()).await?;
    audit::record(
        &mut *conn,
        writer.user_id(),
        "object.update",
        Some(&format!("{type_id}/{id}")),
        writer.audit_details(json!({ "status": sys.status })),
    )
    .await?;
    events::object_written(
        conn,
        type_id,
        &api,
        writer.user_id(),
        was_published,
        sys.status == "published",
    )
    .await?;
    Ok(api)
}

async fn update_record(
    conn: &mut PgConnection,
    state: &AppState,
    writer: &Writer<'_>,
    shape: &Shape<'_>,
    id: Uuid,
    prepared: &Prepared,
) -> ApiResult<Value> {
    let type_id = shape.ty.id.as_str();
    let mut q = QueryBuilder::<Postgres>::new("UPDATE ");
    q.push(&shape.table)
        .push(" SET version = version + 1, updated_at = now(), ext = ext || ")
        .push_bind(Value::Object(prepared.ext.clone()));
    for (column, bind) in &prepared.columns {
        q.push(", ").push(column).push(" = ");
        push_bind(&mut q, bind);
    }
    q.push(" WHERE id = ").push_bind(id);
    q.build().execute(&mut *conn).await.map_err(write_error)?;
    assign_terms(conn, type_id, id, prepared).await?;
    let row = load_row(conn, shape, id, false)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let api = to_api(conn, state, shape.ty, &row).await?;
    audit::record(
        &mut *conn,
        writer.user_id(),
        "object.update",
        Some(&format!("{type_id}/{id}")),
        writer.audit_details(json!({})),
    )
    .await?;
    events::object_written(conn, type_id, &api, writer.user_id(), false, false).await?;
    Ok(api)
}

/// Whether a record row is soft-deleted.
pub(super) fn is_deleted(row: &Map<String, Value>) -> bool {
    row.get("deleted_at").is_some_and(|v| !v.is_null())
}

/// Moves an object to the trash. Its route stays (so restoring keeps the URL) but
/// stops resolving for visitors.
pub async fn trash(state: &AppState, actor: &Actor, type_id: &str, id: Uuid) -> ApiResult<Value> {
    let mut tx = state.pool.begin().await?;
    let api = delete_in(&mut tx, state, &Writer::User(actor), type_id, id).await?;
    tx.commit().await?;
    Ok(api)
}

/// Deletes an object inside the caller's transaction: editorial items go to the
/// trash, soft-delete records get `deleted_at`, other records are removed.
/// Returns the object as it was before a hard delete, or as it is now.
pub async fn delete_in(
    conn: &mut PgConnection,
    state: &AppState,
    writer: &Writer<'_>,
    type_id: &str,
    id: Uuid,
) -> ApiResult<Value> {
    let ty = &content_type(state, type_id)?;
    let shape = Shape::of(ty);
    let row = load_row(conn, &shape, id, true)
        .await?
        .filter(|r| !is_deleted(r))
        .ok_or_else(ApiError::not_found)?;
    let owner = row
        .get("author_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok());
    if let Some(actor) = writer.actor()
        && !actor.role.can_edit(actor.id, type_id, owner)
    {
        return Err(ApiError::forbidden("You can't delete this item."));
    }
    let editorial = ty.class == Class::Editorial;
    let (sql, action) = if editorial {
        (
            " SET status = 'trash', version = version + 1, updated_at = now() WHERE id = ",
            "object.trash",
        )
    } else if ty.soft_delete() {
        (
            " SET deleted_at = now(), version = version + 1, updated_at = now() WHERE id = ",
            "object.delete",
        )
    } else {
        ("", "object.delete")
    };
    let before = to_api(conn, state, ty, &row).await?;
    let mut q = if sql.is_empty() {
        let mut q = QueryBuilder::<Postgres>::new("DELETE FROM ");
        q.push(&shape.table).push(" WHERE id = ");
        q
    } else {
        let mut q = QueryBuilder::<Postgres>::new("UPDATE ");
        q.push(&shape.table).push(sql);
        q
    };
    q.push_bind(id);
    q.build().execute(&mut *conn).await.map_err(write_error)?;
    let api = match load_row(conn, &shape, id, false).await? {
        Some(row) => to_api(conn, state, ty, &row).await?,
        None => before,
    };
    if editorial {
        record_revision(conn, type_id, id, &api, writer.user_id()).await?;
    }
    audit::record(
        &mut *conn,
        writer.user_id(),
        action,
        Some(&format!("{type_id}/{id}")),
        writer.audit_details(json!({})),
    )
    .await?;
    Ok(api)
}

/// Rejects a parent that is the item itself or one of its descendants.
async fn check_parent(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    id: Uuid,
    parent: Option<&Value>,
) -> ApiResult<()> {
    let Some((name, column)) = &shape.parent else {
        return Ok(());
    };
    let Some(mut cursor) = parent
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<Uuid>().ok())
    else {
        return Ok(());
    };
    for _ in 0..MAX_DEPTH {
        if cursor == id {
            return Err(ApiError::field(
                name,
                "A page can't be its own parent or ancestor.",
            ));
        }
        let mut q = QueryBuilder::<Postgres>::new("SELECT ");
        q.push(column)
            .push(" FROM ")
            .push(&shape.table)
            .push(" t WHERE t.id = ")
            .push_bind(cursor);
        let next: Option<Option<Uuid>> = q.build_query_scalar().fetch_optional(&mut *conn).await?;
        match next {
            None => return Err(ApiError::field(name, "The parent doesn't exist.")),
            Some(None) => return Ok(()),
            Some(Some(p)) => cursor = p,
        }
    }
    Err(ApiError::field(name, "The page tree is too deep."))
}

/// Recomputes the canonical routes of `parent`'s children (and theirs) after the
/// parent's path changed. Public children keep their old path as a redirect.
fn reroute_children<'a>(
    conn: &'a mut PgConnection,
    shape: &'a Shape<'a>,
    parent: Uuid,
    depth: u32,
) -> Pin<Box<dyn Future<Output = ApiResult<()>> + Send + 'a>> {
    Box::pin(async move {
        let Some((_, column)) = &shape.parent else {
            return Ok(());
        };
        if depth >= MAX_DEPTH {
            return Ok(());
        }
        let parent_path = routes::canonical_path(conn, &shape.ty.id, parent).await?;
        let mut q = QueryBuilder::<Postgres>::new("SELECT to_jsonb(t) - 'search' FROM ");
        q.push(&shape.table)
            .push(" t WHERE t.")
            .push(column)
            .push(" = ")
            .push_bind(parent);
        let children: Vec<Value> = q.build_query_scalar().fetch_all(&mut *conn).await?;
        for child in children {
            let Some(row) = child.as_object() else {
                continue;
            };
            let Some(id) = row
                .get("id")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<Uuid>().ok())
            else {
                continue;
            };
            let slug = shape
                .slug
                .and_then(|(f, _)| row.get(f))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let published_at = row
                .get("published_at")
                .and_then(Value::as_str)
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.to_utc());
            let field = |name: &str| row.get(name).and_then(Value::as_str).map(str::to_string);
            let path = routes::expand(
                shape.ty,
                &PathInputs {
                    slug,
                    date: published_at.unwrap_or_else(Utc::now),
                    parent_path: parent_path.as_deref(),
                    field: &field,
                },
            );
            let public = is_public(
                row.get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                published_at,
            );
            routes::set_canonical(conn, &shape.ty.id, id, &path, public).await?;
            reroute_children(conn, shape, id, depth + 1).await?;
        }
        Ok(())
    })
}

/// Section-list bodies (E04-04) must fit the active theme: section types it
/// has and pages may use, with valid settings. Checked on write only; a theme
/// switch that drops a type skips that section when rendering.
fn check_theme_sections(
    state: &AppState,
    ty: &cms_schema::model::ObjectType,
    input: &Map<String, Value>,
) -> ApiResult<()> {
    let renderer = state.renderer();
    for (name, f) in &ty.fields {
        if !cms_schema::admin::is_sections(f) {
            continue;
        }
        if let Some(value) = input.get(name).filter(|v| !v.is_null()) {
            renderer
                .validate_sections(value)
                .map_err(|m| ApiError::field(name, m))?;
        }
    }
    Ok(())
}
