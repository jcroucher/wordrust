//! The REST API, mounted at `/api/v1`. Every endpoint except login needs a
//! session; unsafe methods also need the `X-CSRF-Token` header (see
//! [`crate::auth::AuthUser`]). The exceptions are the content API
//! ([`content`], `/content/{type}` and `/openapi.json`), which also serves
//! visitors (public content only) and personal access tokens, and `/mcp`.
//! Add new endpoint groups in [`router`].

mod accounts;
mod agent;
mod appearance;
mod auth;
mod body;
mod commerce;
mod content;
mod developer;
mod editor;
mod email;
mod extension;
mod forms;
mod imports;
mod install;
mod media;
mod menus;
mod migrations;
mod objects;
mod openapi;
mod plugins;
mod redirects;
mod releases;
mod remote;
mod revisions;
mod settings;
mod site;
mod terms;
mod tokens;
mod updates;
mod users;

use axum::Json;
use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::routing::get;
use serde_json::Value;

pub use body::JsonBody;

use crate::auth::AuthUser;
use crate::state::AppState;

/// Default request-body cap for JSON endpoints. Upload endpoints raise it.
pub const JSON_BODY_LIMIT: usize = 2 * 1024 * 1024;

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(auth::router())
        .merge(objects::router())
        .merge(content::router())
        .merge(media::router())
        .merge(terms::router())
        .merge(imports::router())
        .merge(migrations::router())
        .merge(extension::router())
        .merge(releases::router())
        .merge(agent::router())
        .merge(tokens::router())
        .merge(crate::oauth::http::api_router())
        .merge(revisions::router())
        .merge(menus::router())
        .merge(redirects::router())
        .merge(forms::router())
        .merge(commerce::router())
        .merge(plugins::router())
        .merge(accounts::router())
        .merge(users::router())
        .merge(email::router())
        .merge(site::router())
        .merge(remote::router())
        .merge(updates::router())
        .merge(appearance::router())
        .merge(editor::router())
        .merge(settings::router())
        .merge(install::router())
        .merge(developer::router())
        .route("/types", get(types))
        .route("/theme/templates", get(templates))
        .layer(DefaultBodyLimit::max(JSON_BODY_LIMIT))
}

#[derive(serde::Deserialize)]
struct TemplatesQuery {
    #[serde(rename = "type")]
    type_id: Option<String>,
}

/// Template names an item may choose, from the active theme.
async fn templates(
    _user: AuthUser,
    State(state): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<TemplatesQuery>,
) -> Json<Value> {
    let type_id = q.type_id.as_deref().unwrap_or("core.page");
    Json(serde_json::json!(state.renderer().templates(type_id)))
}

async fn types(_user: AuthUser, State(state): State<AppState>) -> Json<Value> {
    Json(state.types().describe())
}

/// `confirm_purge` from an optional JSON body (`{"confirm_purge": ["id", …]}`):
/// the module ids an approver typed to confirm their data is erased.
pub(crate) fn confirm_purge(body: &[u8]) -> crate::error::ApiResult<Vec<String>> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Vec::new());
    }
    let v: serde_json::Value = serde_json::from_slice(body)
        .map_err(|e| crate::error::ApiError::bad_request(format!("The body isn't JSON: {e}")))?;
    Ok(v.get("confirm_purge")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    #[test]
    fn confirm_purge_reads_an_optional_body() {
        assert!(super::confirm_purge(b"").unwrap().is_empty());
        assert!(super::confirm_purge(b"{}").unwrap().is_empty());
        assert_eq!(
            super::confirm_purge(br#"{"confirm_purge":["notes",1,"shop"]}"#).unwrap(),
            ["notes", "shop"]
        );
        assert!(super::confirm_purge(b"not json").is_err());
    }
}
