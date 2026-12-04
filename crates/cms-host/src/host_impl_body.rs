// The `cms:host` interfaces for one WIT major; included by `host_impl.rs`
// once per supported major, with `cms` and `WitError` in scope.

use cms_core::auth::Role;
use cms_core::error::{ApiError, ApiResult};
use cms_core::extension::permission::Permission;
use cms_core::jobs::{self, NewJob};
use cms_core::objects::scoped::{self, FieldFilter};
use cms_core::objects::{self, Writer};
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use uuid::Uuid;
use wasmtime::component::Resource;

use crate::convert;
use crate::state::{HostState, TxRes};

type HostResult<T> = wasmtime::Result<Result<T, WitError>>;

/// Most log lines one invocation may emit; the rest are dropped.
const MAX_LOG_LINES: u32 = 200;
/// Longest log message kept, in bytes.
const MAX_LOG_BYTES: usize = 2048;

fn wit_err(code: &str, message: impl Into<String>) -> WitError {
    WitError {
        code: code.into(),
        message: message.into(),
        details: None,
    }
}

fn read_only_err() -> WitError {
    wit_err(
        "forbidden",
        "this handle is read-only (queries and read-only snapshots can't write)",
    )
}

fn grant_err(what: &str, type_id: &str, capability: &str) -> WitError {
    wit_err(
        "forbidden",
        format!("this module can't {what} {type_id}: module.toml needs `{capability}`"),
    )
}

/// Decodes a CBOR payload into JSON.
fn json_of(bytes: &[u8]) -> Result<Value, WitError> {
    cms_sdk::types::decode::<Value>(bytes).map_err(|e| wit_err("invalid_input", e))
}

fn encode(value: &Value) -> Vec<u8> {
    cms_sdk::types::encode_json(value)
}

async fn begin_savepoint(conn: &mut PgConnection) -> ApiResult<()> {
    sqlx::query("SAVEPOINT host_call").execute(conn).await?;
    Ok(())
}

async fn end_savepoint(conn: &mut PgConnection, ok: bool) -> ApiResult<()> {
    let sql = if ok {
        "RELEASE SAVEPOINT host_call"
    } else {
        "ROLLBACK TO SAVEPOINT host_call"
    };
    sqlx::query(sql).execute(conn).await?;
    Ok(())
}

/// `user:<id>` addresses a user's own email without the module seeing it.
async fn resolve_recipient(conn: &mut PgConnection, to: &str) -> ApiResult<String> {
    let Some(id) = to.strip_prefix("user:") else {
        return Ok(to.to_string());
    };
    let id: Uuid = id
        .parse()
        .map_err(|_| ApiError::field("to", "Not a user id."))?;
    sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| ApiError::field("to", "No such user."))
}

/// Turns a core result into a guest result. A serialization failure traps,
/// marking the invocation for a re-run.
fn finish<T>(this: &mut HostState, result: ApiResult<T>) -> HostResult<T> {
    match result {
        Ok(v) => Ok(Ok(v)),
        Err(e) if e.is_retryable() => {
            this.retry = true;
            Err(wasmtime::format_err!(
                "serialization failure; the invocation will be re-run"
            ))
        }
        Err(e) => {
            let mut message = e.message.clone();
            if !e.fields.is_empty() {
                let fields: Vec<String> =
                    e.fields.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                message = format!("{message} ({})", fields.join("; "));
            }
            Ok(Err(wit_err(&e.code, message)))
        }
    }
}

fn writer(this: &HostState) -> (String, Option<Uuid>) {
    (
        this.module.manifest.id.clone(),
        this.caller.as_ref().map(|a| a.id),
    )
}

/// Parses a filter payload; an empty map or null means "everything".
fn parse_filter(this: &HostState, type_id: &str, bytes: &[u8]) -> Result<Option<FieldFilter>, WitError> {
    let raw = json_of(bytes)?;
    if raw.is_null() || raw.as_object().is_some_and(Map::is_empty) {
        return Ok(None);
    }
    let mut f: FieldFilter =
        serde_json::from_value(raw).map_err(|e| wit_err("invalid_filter", e.to_string()))?;
    let types = this.app.types();
    if let Some(ty) = types.content(type_id) {
        f.value = convert::filter_value(ty, &f.field, f.value.take());
    }
    Ok(Some(f))
}

/// A write payload, guest shape → API shape.
fn write_input(this: &HostState, type_id: &str, bytes: &[u8]) -> Result<Map<String, Value>, WitError> {
    let Value::Object(map) = json_of(bytes)? else {
        return Err(wit_err("validation_failed", "objects are maps"));
    };
    let types = this.app.types();
    let ty = types
        .content(type_id)
        .ok_or_else(|| wit_err("not_found", format!("there's no object type {type_id}")))?;
    let mut map = scoped::writable(convert::to_api(ty, map));
    map.remove("version");
    map.remove("locale");
    Ok(map)
}

fn to_guest(this: &HostState, type_id: &str, api: Value) -> Value {
    match this.app.types().content(type_id) {
        Some(ty) => convert::to_guest(ty, api),
        None => api,
    }
}


/// Whether an object (API shape) is visible to the public.
fn is_public(object: &Value) -> bool {
    matches!(
        object.get("status").and_then(Value::as_str),
        Some("published" | "scheduled")
    )
}

fn makes_public(input: &Map<String, Value>) -> bool {
    matches!(
        input.get("status").and_then(Value::as_str),
        Some("published" | "scheduled")
    )
}

impl cms::host::types::Host for HostState {}

impl cms::host::objects::Host for HostState {
    async fn read_only(&mut self) -> wasmtime::Result<Resource<TxRes>> {
        let target = self
            .current_tx
            .ok_or_else(|| wasmtime::format_err!("no transaction for this invocation"))?;
        Ok(self.table.push(TxRes::Alias { target })?)
    }
}

impl cms::host::objects::HostTx for HostState {
    async fn get(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        id: String,
    ) -> HostResult<Option<Vec<u8>>> {
        if !self.module.grants.can_read(&type_id) {
            return Ok(Err(grant_err(
                "read",
                &type_id,
                &format!("objects:{type_id}:r"),
            )));
        }
        let Ok(uuid) = id.parse::<Uuid>() else {
            return Ok(Ok(None));
        };
        let app = self.app.clone();
        let (conn, _) = self.tx(&tx)?;
        let result = if type_id == "core.user" {
            // Modules see only that a user exists (its id), never personal data.
            sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE id = $1")
                .bind(uuid)
                .fetch_optional(&mut *conn)
                .await
                .map(|row| row.map(|id| json!({ "id": id })))
                .map_err(ApiError::from)
        } else {
            scoped::get_in(conn, &app, &type_id, uuid).await
        };
        let result = result.map(|o| o.map(|v| encode(&to_guest(self, &type_id, v))));
        finish(self, result)
    }

    async fn find(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        query: Vec<u8>,
    ) -> HostResult<Vec<u8>> {
        if !self.module.grants.can_read(&type_id) {
            return Ok(Err(grant_err(
                "read",
                &type_id,
                &format!("objects:{type_id}:r"),
            )));
        }
        let filter = match parse_filter(self, &type_id, &query) {
            Ok(f) => f,
            Err(e) => return Ok(Err(e)),
        };
        let app = self.app.clone();
        let (conn, _) = self.tx(&tx)?;
        let result = async {
            begin_savepoint(conn).await?;
            let r = scoped::find_in(conn, &app, &type_id, filter.as_ref()).await;
            end_savepoint(conn, r.is_ok()).await?;
            r
        }
        .await;
        let result = result.map(|items| {
            let items: Vec<Value> = items
                .into_iter()
                .map(|v| to_guest(self, &type_id, v))
                .collect();
            encode(&Value::Array(items))
        });
        finish(self, result)
    }

    async fn count(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        filter: Vec<u8>,
    ) -> HostResult<u64> {
        if !self.module.grants.can_read(&type_id) {
            return Ok(Err(grant_err(
                "read",
                &type_id,
                &format!("objects:{type_id}:r"),
            )));
        }
        let filter = match parse_filter(self, &type_id, &filter) {
            Ok(f) => f,
            Err(e) => return Ok(Err(e)),
        };
        let app = self.app.clone();
        let (conn, _) = self.tx(&tx)?;
        let result = async {
            begin_savepoint(conn).await?;
            let r = scoped::count_in(conn, &app, &type_id, filter.as_ref()).await;
            end_savepoint(conn, r.is_ok()).await?;
            r
        }
        .await;
        finish(self, result.map(|n| n.max(0) as u64))
    }

    async fn create(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        data: Vec<u8>,
    ) -> HostResult<String> {
        if !self.module.grants.can_write(&type_id) {
            return Ok(Err(grant_err(
                "write",
                &type_id,
                &format!("objects:{type_id}:rw"),
            )));
        }
        let input = match write_input(self, &type_id, &data) {
            Ok(m) => m,
            Err(e) => return Ok(Err(e)),
        };
        if makes_public(&input) && !self.module.grants.can_publish(&type_id) {
            return Ok(Err(grant_err(
                "publish",
                &type_id,
                &format!("objects:{type_id}:publish"),
            )));
        }
        let app = self.app.clone();
        let (module, user) = writer(self);
        let (conn, read_only) = self.tx(&tx)?;
        if read_only {
            return Ok(Err(read_only_err()));
        }
        let writer = Writer::Module {
            module: &module,
            user,
        };
        let result = async {
            begin_savepoint(conn).await?;
            let r = objects::create_in(conn, &app, &writer, &type_id, &input).await;
            end_savepoint(conn, r.is_ok()).await?;
            r
        }
        .await;
        let result = result.map(|api| {
            api.get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        });
        finish(self, result)
    }

    async fn update(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        id: String,
        patch: Vec<u8>,
        expected_version: u32,
    ) -> HostResult<()> {
        if !self.module.grants.can_write(&type_id) {
            return Ok(Err(grant_err(
                "write",
                &type_id,
                &format!("objects:{type_id}:rw"),
            )));
        }
        let Ok(uuid) = id.parse::<Uuid>() else {
            return Ok(Err(wit_err("not_found", "no such object")));
        };
        let mut input = match write_input(self, &type_id, &patch) {
            Ok(m) => m,
            Err(e) => return Ok(Err(e)),
        };
        input.insert("version".into(), json!(expected_version));
        let changes_status = input.contains_key("status");
        let may_publish = self.module.grants.can_publish(&type_id);
        let app = self.app.clone();
        let (module, user) = writer(self);
        let (conn, read_only) = self.tx(&tx)?;
        if read_only {
            return Ok(Err(read_only_err()));
        }
        if changes_status && !may_publish {
            // Publishing and unpublishing both need the publish grant (S0).
            let current = scoped::get_in(conn, &app, &type_id, uuid).await;
            let was_public = current
                .as_ref()
                .ok()
                .and_then(|o| o.as_ref())
                .is_some_and(is_public);
            if makes_public(&input) || was_public {
                return Ok(Err(grant_err(
                    "publish or unpublish",
                    &type_id,
                    &format!("objects:{type_id}:publish"),
                )));
            }
        }
        let writer = Writer::Module {
            module: &module,
            user,
        };
        let result = async {
            begin_savepoint(conn).await?;
            let r = objects::update_in(conn, &app, &writer, &type_id, uuid, &input).await;
            end_savepoint(conn, r.is_ok()).await?;
            r
        }
        .await;
        // The guest asked for an optimistic-lock conflict by its documented code.
        let result = result.map(|_| ()).map_err(|e| {
            if e.code == "version_conflict" {
                ApiError::conflict("conflict", e.message)
            } else {
                e
            }
        });
        finish(self, result)
    }

    async fn delete(&mut self, tx: Resource<TxRes>, type_id: String, id: String) -> HostResult<()> {
        if !self.module.grants.can_write(&type_id) {
            return Ok(Err(grant_err(
                "delete",
                &type_id,
                &format!("objects:{type_id}:rw"),
            )));
        }
        let Ok(uuid) = id.parse::<Uuid>() else {
            return Ok(Err(wit_err("not_found", "no such object")));
        };
        let may_publish = self.module.grants.can_publish(&type_id);
        let app = self.app.clone();
        let (module, user) = writer(self);
        let (conn, read_only) = self.tx(&tx)?;
        if read_only {
            return Ok(Err(read_only_err()));
        }
        if !may_publish {
            // Trashing a public item unpublishes it, which needs the publish grant (S0).
            let current = scoped::get_in(conn, &app, &type_id, uuid).await;
            if current
                .as_ref()
                .ok()
                .and_then(|o| o.as_ref())
                .is_some_and(is_public)
            {
                return Ok(Err(grant_err(
                    "delete a published item of",
                    &type_id,
                    &format!("objects:{type_id}:publish"),
                )));
            }
        }
        let writer = Writer::Module {
            module: &module,
            user,
        };
        let result = async {
            begin_savepoint(conn).await?;
            let r = objects::delete_in(conn, &app, &writer, &type_id, uuid).await;
            end_savepoint(conn, r.is_ok()).await?;
            r
        }
        .await;
        finish(self, result.map(|_| ()))
    }

    async fn delete_where(
        &mut self,
        tx: Resource<TxRes>,
        type_id: String,
        filter: Vec<u8>,
    ) -> HostResult<u64> {
        if !self.module.grants.can_write(&type_id) {
            return Ok(Err(grant_err(
                "delete",
                &type_id,
                &format!("objects:{type_id}:rw"),
            )));
        }
        let filter = match parse_filter(self, &type_id, &filter) {
            Ok(Some(f)) => f,
            Ok(None) => {
                return Ok(Err(wit_err(
                    "invalid_filter",
                    "delete-where needs a filter",
                )));
            }
            Err(e) => return Ok(Err(e)),
        };
        let may_publish = self.module.grants.can_publish(&type_id);
        let app = self.app.clone();
        let (module, user) = writer(self);
        let (conn, read_only) = self.tx(&tx)?;
        if read_only {
            return Ok(Err(read_only_err()));
        }
        let writer = Writer::Module {
            module: &module,
            user,
        };
        let result = async {
            begin_savepoint(conn).await?;
            let r = async {
                let ids = scoped::ids_in(conn, &app, &type_id, &filter).await?;
                if !may_publish {
                    // All or nothing: refuse the whole delete if any matched item is
                    // public, rather than silently skipping it (S0 publish grant).
                    for id in &ids {
                        if scoped::get_in(conn, &app, &type_id, *id)
                            .await?
                            .as_ref()
                            .is_some_and(is_public)
                        {
                            return Err(ApiError::forbidden(format!(
                                "this module can't delete published items of {type_id}: module.toml needs `objects:{type_id}:publish`"
                            )));
                        }
                    }
                }
                for id in &ids {
                    objects::delete_in(conn, &app, &writer, &type_id, *id).await?;
                }
                Ok(ids.len() as u64)
            }
            .await;
            end_savepoint(conn, r.is_ok()).await?;
            r
        }
        .await;
        finish(self, result)
    }

    async fn is_read_only(&mut self, tx: Resource<TxRes>) -> wasmtime::Result<bool> {
        Ok(self.tx(&tx)?.1)
    }

    async fn drop(&mut self, tx: Resource<TxRes>) -> wasmtime::Result<()> {
        // Only read-only aliases are owned by the guest; the real transaction is
        // the host's and is never handed out as an owned handle.
        if matches!(self.table.get(&tx)?, TxRes::Alias { .. }) {
            self.table.delete(tx)?;
        }
        Ok(())
    }
}

impl cms::host::email::Host for HostState {
    async fn send(&mut self, template: String, to: String, data: Vec<u8>) -> HostResult<()> {
        let data = match json_of(&data) {
            Ok(v) => v,
            Err(e) => return Ok(Err(e)),
        };
        let module = self.module.manifest.id.clone();
        let (conn, read_only) = self.current()?;
        if read_only {
            return Ok(Err(wit_err(
                "forbidden",
                "queries can't send email; send it from a command, event or job",
            )));
        }
        let result = async {
            begin_savepoint(conn).await?;
            let r = async {
                let to = resolve_recipient(conn, &to).await?;
                cms_core::email::enqueue(conn, Some(&module), &template, &to, &data)
                    .await
                    .map_err(|e| ApiError::field("to", e))
            }
            .await;
            end_savepoint(conn, r.is_ok()).await?;
            r
        }
        .await;
        finish(self, result.map(|_| ()))
    }
}

async fn enqueue_job(
    this: &mut HostState,
    name: String,
    payload: Vec<u8>,
    run_at_ms: Option<u64>,
    dedupe: Option<String>,
    max_attempts: Option<u32>,
) -> HostResult<String> {
    let manifest = &this.module.manifest;
    let Some(spec) = manifest.jobs.get(&name) else {
        return Ok(Err(wit_err(
            "forbidden",
            format!("job `{name}` isn't declared under [jobs] in module.toml"),
        )));
    };
    let mut job = NewJob::new(name, payload);
    job.module = Some(manifest.id.clone());
    job.max_attempts = max_attempts
        .or(spec.max_attempts)
        .map(|n| n.clamp(1, 25) as i32)
        .unwrap_or(jobs::DEFAULT_MAX_ATTEMPTS);
    job.run_at = run_at_ms
        .and_then(|ms| i64::try_from(ms).ok())
        .and_then(chrono::DateTime::from_timestamp_millis);
    job.dedupe_key = dedupe.map(|k| format!("{}:{k}", manifest.id));
    job.release_id = this.release_id.clone();
    let (conn, read_only) = this.current()?;
    if read_only {
        return Ok(Err(wit_err(
            "forbidden",
            "queries can't queue jobs; queue them from a command, event or job",
        )));
    }
    let result = async {
        begin_savepoint(conn).await?;
        let r = jobs::enqueue(&mut *conn, job).await.map_err(ApiError::from);
        end_savepoint(conn, r.is_ok()).await?;
        r
    }
    .await;
    finish(this, result.map(|id| id.map(|i| i.to_string()).unwrap_or_default()))
}


impl cms::host::jobs::Host for HostState {
    async fn enqueue(
        &mut self,
        name: String,
        payload: Vec<u8>,
        run_at: Option<u64>,
    ) -> HostResult<()> {
        Ok(enqueue_job(self, name, payload, run_at, None, None)
            .await?
            .map(|_| ()))
    }

    async fn enqueue_with(
        &mut self,
        name: String,
        payload: Vec<u8>,
        opts: cms::host::jobs::EnqueueOptions,
    ) -> HostResult<String> {
        enqueue_job(self, 
            name,
            payload,
            opts.run_at_ms,
            opts.idempotency_key,
            opts.max_attempts,
        )
        .await
    }
}

impl cms::host::http_egress::Host for HostState {
    /// Outbound HTTPS to the module's `http:<host>` capabilities only
    /// ([`cms_core::egress`]). Filters and interceptors get none: a filter is
    /// pure and an interceptor runs inside someone else's save.
    async fn fetch(&mut self, req: Vec<u8>) -> HostResult<Vec<u8>> {
        if self.no_egress {
            return Ok(Err(wit_err(
                "forbidden",
                "filters and interceptors can't make web requests",
            )));
        }
        let decoded = cms_core::extension::codec::cbor_to_json(&req)
            .ok()
            .and_then(|v| serde_json::from_value::<cms_core::egress::Request>(v).ok());
        let Some(request) = decoded else {
            return Ok(Err(wit_err("invalid_input", "the request doesn't decode")));
        };
        let manifest = &self.module.manifest;
        let secret = match &request.auth_secret {
            None => None,
            Some(name) if !cms_core::egress::holds_secret(manifest, name) => {
                return Ok(Err(wit_err(
                    "forbidden",
                    format!("this module doesn't declare the `secret:{name}` capability"),
                )));
            }
            Some(name) => {
                match cms_core::site_settings::module_secret(&self.app, &manifest.id, name).await {
                    Ok(Some(value)) => Some(value),
                    Ok(None) => {
                        return Ok(Err(wit_err(
                            "secret_missing",
                            format!("the secret {name} isn't set; an admin sets it in the module's settings"),
                        )));
                    }
                    Err(e) => return Ok(Err(wit_err(&e.code, e.message))),
                }
            }
        };
        let config = self.app.config.egress.clone();
        match cms_core::egress::fetch(&request, manifest, &config, secret.as_deref()).await {
            Ok(response) => {
                let value = serde_json::to_value(&response).map_err(wasmtime::Error::msg)?;
                Ok(Ok(cms_core::extension::codec::json_to_cbor(&value)))
            }
            Err(refused) => {
                tracing::warn!(module = %manifest.id, code = refused.code, error = %refused.message, "egress refused");
                Ok(Err(wit_err(refused.code, refused.message)))
            }
        }
    }
}

impl cms::host::settings::Host for HostState {
    async fn get(&mut self, key: String) -> wasmtime::Result<Option<Vec<u8>>> {
        let manifest = &self.module.manifest;
        // Modules read only their own declared settings.
        let Some(declared) = manifest.settings.get(&key) else {
            return Ok(None);
        };
        // Secrets are write-only and sealed (E07-08): guests never read them.
        if declared.get("type").and_then(|t| t.as_str()) == Some("secret") {
            return Ok(None);
        }
        let stored =
            cms_core::settings::get(&self.app.pool, &format!("module.{}.{key}", manifest.id)).await;
        let value = match stored {
            Ok(Some(v)) => Some(v),
            Ok(None) => declared
                .get("default")
                .and_then(|d| serde_json::to_value(d).ok()),
            Err(e) => {
                tracing::warn!(module = %manifest.id, error = %e, "reading a module setting failed");
                None
            }
        };
        Ok(value.map(|v| encode(&v)))
    }
}

impl cms::host::log::Host for HostState {
    async fn emit(&mut self, level: u8, msg: String, fields: Vec<u8>) -> wasmtime::Result<()> {
        self.log_lines += 1;
        if self.log_lines > MAX_LOG_LINES {
            return Ok(());
        }
        let module = self.module.manifest.id.as_str();
        if !crate::log_rate::admit(module) {
            return Ok(());
        }
        let mut msg = msg;
        truncate(&mut msg, MAX_LOG_BYTES);
        // `fields`: a CBOR map from the guest (`ctx.log_with`), logged as JSON.
        let fields = if fields.is_empty() || fields.len() > MAX_LOG_BYTES {
            String::new()
        } else {
            match cms_core::extension::codec::cbor_to_json(&fields) {
                Ok(v @ serde_json::Value::Object(_)) => v.to_string(),
                _ => String::new(),
            }
        };
        let fields = fields.as_str();
        match (level, fields.is_empty()) {
            (0 | 1, true) => tracing::debug!(target: "module", module, "{msg}"),
            (0 | 1, false) => tracing::debug!(target: "module", module, fields, "{msg}"),
            (2, true) => tracing::info!(target: "module", module, "{msg}"),
            (2, false) => tracing::info!(target: "module", module, fields, "{msg}"),
            (3, true) => tracing::warn!(target: "module", module, "{msg}"),
            (3, false) => tracing::warn!(target: "module", module, fields, "{msg}"),
            (_, true) => tracing::error!(target: "module", module, "{msg}"),
            (_, false) => tracing::error!(target: "module", module, fields, "{msg}"),
        }
        Ok(())
    }
}

fn truncate(s: &mut String, max: usize) {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
}

impl cms::host::context::Host for HostState {
    async fn can(&mut self, permission: String, _scope: Option<String>) -> wasmtime::Result<bool> {
        let rank = |r: Role| match r {
            Role::Subscriber => 0,
            Role::Author => 1,
            Role::Editor => 2,
            Role::Admin => 3,
        };
        Ok(match (Permission::parse(&permission), &self.caller) {
            (Permission::Public, _) => true,
            (_, None) => false,
            (Permission::Authenticated, Some(_)) => true,
            (Permission::AtLeast(min), Some(a)) => rank(a.role) >= rank(min),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cms_core::objects::scoped::Op;

    #[test]
    fn publish_needs_a_public_status() {
        let mut m = Map::new();
        assert!(!makes_public(&m));
        m.insert("status".into(), json!("draft"));
        assert!(!makes_public(&m));
        m.insert("status".into(), json!("published"));
        assert!(makes_public(&m));
    }

    #[test]
    fn ops_are_the_sdk_names() {
        let f: FieldFilter =
            serde_json::from_value(json!({"field": "event", "op": "eq", "value": "x"}))
                .expect("parses");
        assert_eq!(f.op, Op::Eq);
    }
}
