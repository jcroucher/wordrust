//! Whether the AI agent can take requests (the final demo's step 14: with
//! the AI disconnected, the AI panel says so and nothing else degrades).
//!
//! `cms` never talks to the provider; the builder does. So the builder
//! reports its agent in the `agent.status` setting, and `cms` reads that:
//!
//! - on start, the provider and model, or none (`CMS_LLM_PROVIDER` unset);
//! - every [`HEARTBEAT`], that it's still running;
//! - after each model call, whether the provider answered.
//!
//! The agent is offline when the builder hasn't reported for [`STALE_AFTER`]
//! (stopped), runs without a provider, or its last model call failed and none
//! has succeeded since (the provider is unreachable or refused the key).

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;

pub const KEY: &str = "agent.status";
/// How often a running builder reports.
pub const HEARTBEAT: Duration = Duration::from_secs(30);
/// A builder silent for this long counts as stopped.
pub const STALE_AFTER: Duration = Duration::from_secs(90);

pub const NO_BUILDER: &str = "no_builder";
pub const NO_PROVIDER: &str = "no_provider";
pub const PROVIDER_FAILED: &str = "provider_failed";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub online: bool,
    /// Why it's offline: [`NO_BUILDER`], [`NO_PROVIDER`] or [`PROVIDER_FAILED`].
    pub reason: Option<&'static str>,
    pub provider: Option<String>,
    pub model: Option<String>,
    /// The last provider failure, as the builder recorded it (keys scrubbed).
    pub error: Option<String>,
    pub error_at: Option<DateTime<Utc>>,
}

/// The builder started, with its agent's provider and model or without one.
/// Earlier failures belonged to the previous configuration and are dropped.
pub async fn started(pool: &PgPool, agent: Option<(&str, &str)>) -> sqlx::Result<()> {
    let (provider, model) = agent.unzip();
    crate::settings::set(
        pool,
        KEY,
        &json!({ "at": Utc::now(), "provider": provider, "model": model }),
    )
    .await
}

/// The builder is still running.
pub async fn heartbeat(pool: &PgPool) -> sqlx::Result<()> {
    merge(pool, json!({ "at": Utc::now() })).await
}

/// A model call succeeded.
pub async fn reached(pool: &PgPool) -> sqlx::Result<()> {
    merge(pool, json!({ "at": Utc::now(), "ok_at": Utc::now() })).await
}

/// A model call failed; `error` is shown to admins, so it must hold no key
/// (`cms_llm::LlmError`'s text is already scrubbed).
pub async fn failed(pool: &PgPool, error: &str) -> sqlx::Result<()> {
    let error: String = error.chars().take(500).collect();
    merge(
        pool,
        json!({ "at": Utc::now(), "error": error, "error_at": Utc::now() }),
    )
    .await
}

async fn merge(pool: &PgPool, patch: Value) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES ($1, $2)
         ON CONFLICT (key) DO UPDATE SET value = settings.value || EXCLUDED.value, updated_at = now()",
    )
    .bind(KEY)
    .bind(patch)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get(pool: &PgPool) -> sqlx::Result<Status> {
    Ok(assess(
        crate::settings::get(pool, KEY).await?.as_ref(),
        Utc::now(),
    ))
}

/// What the recorded `value` says at `now`.
pub fn assess(value: Option<&Value>, now: DateTime<Utc>) -> Status {
    let time = |k: &str| {
        value
            .and_then(|v| v.get(k))
            .and_then(|t| serde_json::from_value::<DateTime<Utc>>(t.clone()).ok())
    };
    let text = |k: &str| {
        value
            .and_then(|v| v.get(k))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let (at, ok_at, error_at) = (time("at"), time("ok_at"), time("error_at"));
    let mut s = Status {
        online: false,
        reason: None,
        provider: text("provider"),
        model: text("model"),
        error: None,
        error_at: None,
    };
    let stale = chrono::Duration::from_std(STALE_AFTER).expect("fits");
    s.reason = if at.is_none_or(|at| now - at > stale) {
        Some(NO_BUILDER)
    } else if s.provider.is_none() {
        Some(NO_PROVIDER)
    } else if error_at.is_some_and(|e| ok_at.is_none_or(|ok| ok < e)) {
        s.error = text("error");
        s.error_at = error_at;
        Some(PROVIDER_FAILED)
    } else {
        None
    };
    s.online = s.reason.is_none();
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs_ago: i64, now: DateTime<Utc>) -> Value {
        json!(now - chrono::Duration::seconds(secs_ago))
    }

    #[test]
    fn nothing_recorded_means_no_builder() {
        let s = assess(None, Utc::now());
        assert!(!s.online);
        assert_eq!(s.reason, Some(NO_BUILDER));
    }

    #[test]
    fn a_silent_builder_is_offline() {
        let now = Utc::now();
        let v = json!({ "at": at(91, now), "provider": "anthropic", "model": "m" });
        assert_eq!(assess(Some(&v), now).reason, Some(NO_BUILDER));
        let v = json!({ "at": at(89, now), "provider": "anthropic", "model": "m" });
        assert!(assess(Some(&v), now).online);
    }

    #[test]
    fn a_builder_without_a_provider_is_offline() {
        let now = Utc::now();
        let v = json!({ "at": at(1, now), "provider": null, "model": null });
        let s = assess(Some(&v), now);
        assert_eq!(s.reason, Some(NO_PROVIDER));
        assert_eq!(s.provider, None);
    }

    #[test]
    fn a_failed_call_counts_until_one_succeeds() {
        let now = Utc::now();
        let mut v = json!({ "at": at(1, now), "provider": "anthropic", "model": "m",
                            "error": "transport: connection refused", "error_at": at(5, now) });
        let s = assess(Some(&v), now);
        assert_eq!(s.reason, Some(PROVIDER_FAILED));
        assert_eq!(s.error.as_deref(), Some("transport: connection refused"));
        // An older success doesn't clear it…
        v["ok_at"] = at(10, now);
        assert_eq!(assess(Some(&v), now).reason, Some(PROVIDER_FAILED));
        // …a newer one does, and the old error isn't shown.
        v["ok_at"] = at(2, now);
        let s = assess(Some(&v), now);
        assert!(s.online);
        assert_eq!(s.error, None);
    }
}
