//! Scenario files: users and objects to seed, then steps that call the module
//! and check what happened.
//!
//! ```toml
//! [[scenario]]
//! name = "capacity holds under concurrency"
//! users = [{ name = "u", role = "author", count = 50 }]
//! objects = [{ name = "ev", type = "events.event", data = { title = "Meetup", starts_at = "2027-01-15T09:30:00Z", capacity = 10, status = "published" } }]
//!
//! [[scenario.steps]]
//! command = "events.rsvp@1"
//! parallel_as = "u*"                 # every user whose name starts with "u"
//! input = { event_id = "$ev" }       # "$name" is replaced by that user's or object's id
//! expect_ok = 10
//! expect_errors = { event_full = 40 }
//!
//! [[scenario.steps]]
//! count = { type = "events.rsvp", field = "event", value = "$ev", equals = 10 }
//!
//! [[scenario.steps]]                 # a write, through the type's interceptors
//! create = { type = "events.event", data = { title = "No venue", starts_at = "2027-01-15T09:30:00Z", status = "published" } }
//! expect = "venue_required"
//!
//! [[scenario.steps]]                 # a value through a filter contract
//! filter = { contract = "navigation.items.transform@1", input = [{ title = "Home", path = "/", children = [] }], contains = [{ path = "/events" }] }
//!
//! [[scenario.steps]]
//! run_jobs = true
//! emails_to = { user = "alice", equals = 1 }
//! ```

use std::collections::BTreeMap;

use cms_core::AppState;
use cms_core::auth::Role;
use cms_core::extension::{Invocation, InvocationKind, Outcome};
use cms_core::objects::Actor;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct File {
    #[serde(default)]
    pub scenario: Vec<Scenario>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub name: String,
    #[serde(default)]
    pub users: Vec<UserSpec>,
    #[serde(default)]
    pub objects: Vec<ObjectSpec>,
    #[serde(default)]
    pub steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserSpec {
    pub name: String,
    #[serde(default = "author")]
    pub role: String,
    /// Creates `name1` … `nameN` instead of one user.
    pub count: Option<u32>,
}

fn author() -> String {
    "author".into()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectSpec {
    pub name: String,
    #[serde(rename = "type")]
    pub type_id: String,
    pub data: toml::Table,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub command: Option<String>,
    pub query: Option<String>,
    pub event: Option<String>,
    /// Runs every queued job of the module once.
    #[serde(default)]
    pub run_jobs: bool,
    /// The user the call acts for.
    #[serde(rename = "as")]
    pub as_user: Option<String>,
    /// Runs the command once per matching user, all at once (`"u*"` = prefix).
    pub parallel_as: Option<String>,
    pub input: Option<toml::Value>,
    pub key: Option<String>,
    /// `"ok"` or an error code the guest must return.
    pub expect: Option<String>,
    /// For `parallel_as`: how many calls must succeed / fail with each code.
    pub expect_ok: Option<u32>,
    #[serde(default)]
    pub expect_errors: BTreeMap<String, u32>,
    /// Keys the output must contain with these values.
    pub output: Option<toml::Value>,
    pub count: Option<CountCheck>,
    /// How many emails must have been queued so far.
    pub emails: Option<i64>,
    /// How many emails must have been queued so far to one user (the
    /// scenario's own, whatever earlier scenarios sent).
    pub emails_to: Option<EmailsTo>,
    /// Creates an object through the write path (so interceptors run), as
    /// `as` or the scenario's admin; `expect` is `"ok"` or the veto's code.
    pub create: Option<CreateStep>,
    /// Runs a value through a filter contract's subscribers.
    pub filter: Option<FilterStep>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmailsTo {
    pub user: String,
    pub equals: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateStep {
    #[serde(rename = "type")]
    pub type_id: String,
    pub data: toml::Table,
    /// Names the new object for later `$name`s.
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterStep {
    pub contract: String,
    pub input: toml::Value,
    /// The output must be exactly this.
    pub equals: Option<toml::Value>,
    /// The output (a list) must have an item with these keys and values for
    /// each of these.
    #[serde(default)]
    pub contains: Vec<toml::Value>,
    /// ... and none like these.
    #[serde(default)]
    pub lacks: Vec<toml::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CountCheck {
    #[serde(rename = "type")]
    pub type_id: String,
    /// Count only objects whose `field` equals `value` (`"$name"` allowed).
    pub field: Option<String>,
    pub value: Option<toml::Value>,
    pub equals: i64,
}

#[derive(Debug, Serialize)]
pub struct Result {
    pub name: String,
    pub passed: bool,
    pub failures: Vec<String>,
    /// Coredump files of the traps in this scenario (`--coredumps`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub coredumps: Vec<String>,
}

/// Ids by name, for `$name` substitution.
#[derive(Default)]
struct Names {
    users: BTreeMap<String, Actor>,
    objects: BTreeMap<String, Uuid>,
}

impl Names {
    fn id(&self, name: &str) -> Option<String> {
        self.users
            .get(name)
            .map(|a| a.id.to_string())
            .or_else(|| self.objects.get(name).map(Uuid::to_string))
    }

    fn substitute(&self, v: Value) -> Value {
        match v {
            Value::String(s) => match s.strip_prefix('$').and_then(|n| self.id(n)) {
                Some(id) => Value::String(id),
                None => Value::String(s),
            },
            Value::Array(items) => {
                Value::Array(items.into_iter().map(|i| self.substitute(i)).collect())
            }
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(k, v)| (k, self.substitute(v)))
                    .collect(),
            ),
            other => other,
        }
    }

    fn users_matching(&self, pattern: &str) -> Vec<Actor> {
        match pattern.strip_suffix('*') {
            Some(prefix) => self
                .users
                .iter()
                .filter(|(n, _)| n.starts_with(prefix))
                .map(|(_, a)| *a)
                .collect(),
            None => self.users.get(pattern).copied().into_iter().collect(),
        }
    }
}

fn json(v: &toml::Value) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

pub async fn run(state: &AppState, module: &str, s: &Scenario) -> Result {
    let mut failures = Vec::new();
    let mut coredumps = Vec::new();
    if let Err(e) = execute(state, module, s, &mut failures, &mut coredumps).await {
        failures.push(format!("setup failed: {e:#}"));
    }
    for f in &failures {
        coredumps.extend(coredumps_in(f).map(str::to_string));
    }
    Result {
        name: s.name.clone(),
        passed: failures.is_empty(),
        failures,
        coredumps,
    }
}

/// The coredump files a failure message names (` [coredump: <file>]`).
fn coredumps_in(text: &str) -> impl Iterator<Item = &str> {
    text.split(" [coredump: ")
        .skip(1)
        .filter_map(|rest| rest.split_once(']').map(|(file, _)| file))
}

async fn execute(
    state: &AppState,
    module: &str,
    s: &Scenario,
    failures: &mut Vec<String>,
    coredumps: &mut Vec<String>,
) -> anyhow::Result<()> {
    let mut names = Names::default();
    let tag = Uuid::now_v7().simple().to_string();
    let admin = create_user(state, &format!("admin-{tag}"), Role::Admin).await?;
    for spec in &s.users {
        let role =
            Role::parse(&spec.role).ok_or_else(|| anyhow::anyhow!("unknown role {}", spec.role))?;
        let names_to_make: Vec<String> = match spec.count {
            Some(n) => (1..=n).map(|i| format!("{}{i}", spec.name)).collect(),
            None => vec![spec.name.clone()],
        };
        for name in names_to_make {
            let actor = create_user(state, &format!("{name}-{tag}"), role).await?;
            names.users.insert(name, actor);
        }
    }
    for spec in &s.objects {
        let data = names.substitute(json(&toml::Value::Table(spec.data.clone())));
        let Value::Object(input) = data else {
            anyhow::bail!("object {} data must be a table", spec.name);
        };
        let api = cms_core::objects::create(state, &admin, &spec.type_id, &input)
            .await
            .map_err(|e| anyhow::anyhow!("creating {}: {e}", spec.name))?;
        let id = api["id"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| anyhow::anyhow!("created {} without an id", spec.name))?;
        names.objects.insert(spec.name.clone(), id);
    }

    for (i, step) in s.steps.iter().enumerate() {
        let at = format!("step {}", i + 1);
        let input = step
            .input
            .as_ref()
            .map(|v| names.substitute(json(v)))
            .unwrap_or(Value::Object(Map::new()));
        let caller = match &step.as_user {
            Some(n) => Some(
                *names
                    .users
                    .get(n)
                    .ok_or_else(|| anyhow::anyhow!("{at}: no user {n}"))?,
            ),
            None => None,
        };
        let call = |kind, name: &str, caller| Invocation {
            module: module.to_string(),
            kind,
            name: name.to_string(),
            input: cms_sdk::types::encode_json(&input),
            caller,
            key: step.key.clone(),
            request_id: Uuid::now_v7(),
        };
        if let (Some(name), Some(pattern)) = (&step.command, &step.parallel_as) {
            let callers = names.users_matching(pattern);
            let mut tasks = Vec::new();
            for c in callers {
                let (state, inv) = (state.clone(), call(InvocationKind::Command, name, Some(c)));
                tasks.push(tokio::spawn(async move {
                    state.runtime().invoke(&state, inv).await
                }));
            }
            let mut ok = 0;
            let mut errors: BTreeMap<String, u32> = BTreeMap::new();
            for t in tasks {
                match t.await? {
                    Ok(Outcome::Ok(_)) => ok += 1,
                    Ok(Outcome::GuestError { code, .. }) => *errors.entry(code).or_default() += 1,
                    Ok(Outcome::Trap { message }) => {
                        // Each trap has its own coredump; count the traps alike.
                        let message = match message.rsplit_once(" [coredump: ") {
                            Some((m, rest)) => {
                                coredumps.push(rest.trim_end_matches(']').to_string());
                                m.to_string()
                            }
                            None => message,
                        };
                        *errors.entry(format!("trap: {message}")).or_default() += 1
                    }
                    Err(e) => *errors.entry(format!("host: {e}")).or_default() += 1,
                }
            }
            if let Some(want) = step.expect_ok
                && want != ok
            {
                failures.push(format!(
                    "{at}: {ok} calls succeeded, expected {want} (errors: {errors:?})"
                ));
            }
            if !step.expect_errors.is_empty() && step.expect_errors != errors {
                failures.push(format!(
                    "{at}: errors {errors:?}, expected {:?}",
                    step.expect_errors
                ));
            }
            continue;
        }
        let invocation = if let Some(name) = &step.command {
            Some(call(InvocationKind::Command, name, caller))
        } else if let Some(name) = &step.query {
            Some(call(InvocationKind::Query, name, caller))
        } else if let Some(name) = &step.event {
            let mut inv = call(InvocationKind::Event, name, None);
            inv.key = Some(Uuid::now_v7().to_string());
            Some(inv)
        } else {
            None
        };
        if let Some(inv) = invocation {
            let outcome = state.runtime().invoke(state, inv).await;
            check_outcome(&at, step, outcome, failures);
        }
        if let Some(c) = &step.create {
            let data = names.substitute(json(&toml::Value::Table(c.data.clone())));
            let Value::Object(input) = data else {
                anyhow::bail!("{at}: create data must be a table");
            };
            let actor = caller.unwrap_or(admin);
            let want = step.expect.as_deref().unwrap_or("ok");
            match (
                cms_core::objects::create(state, &actor, &c.type_id, &input).await,
                want,
            ) {
                (Ok(api), "ok") => {
                    if let (Some(name), Some(id)) =
                        (&c.name, api["id"].as_str().and_then(|s| s.parse().ok()))
                    {
                        names.objects.insert(name.clone(), id);
                    }
                }
                (Ok(_), code) => failures.push(format!("{at}: created, expected error {code}")),
                (Err(e), want) if e.code == want => {}
                (Err(e), want) => failures.push(format!(
                    "{at}: create failed with {} ({}), expected {want}",
                    e.code, e.message
                )),
            }
        }
        if let Some(f) = &step.filter {
            let input = names.substitute(json(&f.input));
            let nav = f.contract == cms_core::extension::registry::NAVIGATION_ITEMS;
            let out = cms_core::extension::filter::apply(state, &f.contract, input, |_, out| {
                !nav || cms_core::menus::valid_nav_items(out)
            })
            .await
            .map_err(|e| anyhow::anyhow!("{at}: filter {}: {e}", f.contract))?;
            if let Some(want) = &f.equals {
                let want = names.substitute(json(want));
                if out != want {
                    failures.push(format!("{at}: filter output {out}, expected {want}"));
                }
            }
            let items = out.as_array().cloned().unwrap_or_default();
            for want in &f.contains {
                let want = names.substitute(json(want));
                if !items.iter().any(|i| subset(&want, i)) {
                    failures.push(format!("{at}: filter output {out} has no item like {want}"));
                }
            }
            for unwanted in &f.lacks {
                let unwanted = names.substitute(json(unwanted));
                if items.iter().any(|i| subset(&unwanted, i)) {
                    failures.push(format!(
                        "{at}: filter output {out} has an item like {unwanted}"
                    ));
                }
            }
        }
        if step.run_jobs {
            run_jobs(state, module, &at, failures).await?;
        }
        if let Some(c) = &step.count {
            let filter = c
                .field
                .as_ref()
                .map(|field| cms_core::objects::scoped::FieldFilter {
                    field: field.clone(),
                    op: cms_core::objects::scoped::Op::Eq,
                    value: c
                        .value
                        .as_ref()
                        .map(|v| names.substitute(json(v)))
                        .unwrap_or(Value::Null),
                });
            let mut conn = state.pool.acquire().await?;
            let n =
                cms_core::objects::scoped::count_in(&mut conn, state, &c.type_id, filter.as_ref())
                    .await
                    .map_err(|e| anyhow::anyhow!("{at}: counting {}: {e}", c.type_id))?;
            if n != c.equals {
                failures.push(format!(
                    "{at}: {n} live {} objects, expected {}",
                    c.type_id, c.equals
                ));
            }
        }
        if let Some(want) = step.emails {
            let n: i64 = sqlx::query_scalar("SELECT count(*) FROM emails WHERE module = $1")
                .bind(module)
                .fetch_one(&state.pool)
                .await?;
            if n != want {
                failures.push(format!("{at}: {n} emails queued, expected {want}"));
            }
        }
        if let Some(e) = &step.emails_to {
            let user = names
                .users
                .get(&e.user)
                .ok_or_else(|| anyhow::anyhow!("{at}: no user {}", e.user))?;
            // Addressed by id (`user:<id>`) or already resolved to their address.
            let n: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM emails
                  WHERE module = $1
                    AND (to_addr = 'user:' || $2::text
                         OR to_addr = (SELECT email FROM users WHERE id = $2))",
            )
            .bind(module)
            .bind(user.id)
            .fetch_one(&state.pool)
            .await?;
            if n != e.equals {
                failures.push(format!(
                    "{at}: {n} emails queued to {}, expected {}",
                    e.user, e.equals
                ));
            }
        }
    }
    Ok(())
}

/// Whether every key of `want` (an object) is in `got` with that value.
fn subset(want: &Value, got: &Value) -> bool {
    match (want, got) {
        (Value::Object(w), Value::Object(g)) => w.iter().all(|(k, v)| g.get(k) == Some(v)),
        (w, g) => w == g,
    }
}

fn check_outcome(
    at: &str,
    step: &Step,
    outcome: cms_core::ApiResult<Outcome>,
    failures: &mut Vec<String>,
) {
    let want = step.expect.as_deref().unwrap_or("ok");
    match (outcome, want) {
        (Ok(Outcome::Ok(bytes)), "ok") => {
            if let Some(expected) = &step.output {
                let got: Value = cms_sdk::types::decode(&bytes).unwrap_or(Value::Null);
                if let Value::Object(fields) = json(expected) {
                    for (k, v) in fields {
                        if got.get(&k) != Some(&v) {
                            failures.push(format!(
                                "{at}: output {k} = {:?}, expected {v}",
                                got.get(&k)
                            ));
                        }
                    }
                }
            }
        }
        (Ok(Outcome::Ok(_)), code) => {
            failures.push(format!("{at}: succeeded, expected error {code}"))
        }
        (Ok(Outcome::GuestError { code, .. }), want) if code == want => {}
        (Ok(Outcome::GuestError { code, message }), want) => {
            failures.push(format!("{at}: error {code} ({message}), expected {want}"));
        }
        (Ok(Outcome::Trap { message }), _) => {
            failures.push(format!("{at}: the module trapped: {message}"))
        }
        (Err(e), _) => failures.push(format!("{at}: host error: {e}")),
    }
}

/// Runs each queued job of `module` once, as the job worker would.
async fn run_jobs(
    state: &AppState,
    module: &str,
    at: &str,
    failures: &mut Vec<String>,
) -> anyhow::Result<()> {
    let jobs: Vec<(Uuid, String, Vec<u8>)> = sqlx::query_as(
        "SELECT id, name, payload FROM jobs WHERE module = $1 AND status = 'queued' ORDER BY created_at",
    )
    .bind(module)
    .fetch_all(&state.pool)
    .await?;
    for (id, name, payload) in jobs {
        let inv = Invocation {
            module: module.to_string(),
            kind: InvocationKind::Job,
            name: name.clone(),
            input: payload,
            caller: None,
            key: Some(id.to_string()),
            request_id: Uuid::now_v7(),
        };
        let error = match state.runtime().invoke(state, inv).await {
            Ok(Outcome::Ok(_)) => None,
            Ok(Outcome::Trap { message }) => Some(format!("trap: {message}")),
            Ok(Outcome::GuestError { code, message }) => Some(format!("{code}: {message}")),
            Err(e) => Some(format!("host: {e}")),
        };
        if let Some(e) = &error {
            failures.push(format!("{at}: job {name} failed: {e}"));
        }
        let status = if error.is_some() { "dead" } else { "done" };
        // As the worker records it, so `jobs.inspect` sees the same (E12-13).
        sqlx::query(
            "UPDATE jobs SET status = $2, last_error = $3, attempts = attempts + 1, finished_at = now() WHERE id = $1",
        )
            .bind(id)
            .bind(status)
            .bind(error)
            .execute(&state.pool)
            .await?;
    }
    Ok(())
}

async fn create_user(state: &AppState, name: &str, role: Role) -> anyhow::Result<Actor> {
    let u = cms_core::users::create(
        &state.pool,
        cms_core::users::NewUser {
            email: &format!("{name}@test-host.invalid"),
            display_name: name,
            role,
            password: None,
        },
    )
    .await
    .map_err(|e| anyhow::anyhow!("creating user {name}: {e}"))?;
    Ok(Actor { id: u.id, role })
}
