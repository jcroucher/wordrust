//! Assembles the HTTP app and serves it with graceful shutdown.

use std::path::Path;

use axum::Router;
use axum::extract::{Path as UrlPath, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, Response};
use axum::routing::get;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;

use crate::state::AppState;
use crate::{api, mcp, media};

/// The whole app: health checks, `/api/v1`, `/mcp`, `/media`, `/admin` and public pages.
pub fn app(state: AppState) -> Router {
    let admin = admin_service(&state.config.admin_dir);
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(readyz))
        .nest("/api/v1", api::router())
        .merge(mcp::router(&state))
        .merge(crate::oauth::http::router())
        .route("/media/{sha}/{name}", get(media_file))
        .merge(crate::feeds::router())
        .merge(crate::draft_preview::router())
        .merge(crate::editor::router())
        .merge(crate::forms::http::router())
        .merge(crate::commerce::http::router())
        .route("/media/{sha}/v/{file}", get(media_variant))
        .route("/media/private/{id}", get(media_signed))
        .nest_service("/admin", admin)
        .fallback(crate::cache::page::handler)
        .layer(SetResponseHeaderLayer::if_not_present(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::REFERRER_POLICY,
            HeaderValue::from_static("strict-origin-when-cross-origin"),
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::domain::redirect_old_host,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::releases::count_responses,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::cache::page::write_barrier,
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn readyz(State(state): State<AppState>) -> StatusCode {
    match sqlx::query("SELECT 1").execute(&state.pool).await {
        Ok(_) => StatusCode::OK,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

/// Serves the built admin SPA, falling back to `index.html` for client routes.
/// It's never framed, so no other site can overlay it (the OAuth consent
/// screen above all) and borrow a staff user's click (E13-08 M3).
fn admin_service(dir: &Path) -> Router {
    if dir.join("index.html").exists() {
        let spa = ServeDir::new(dir).fallback(ServeFile::new(dir.join("index.html")));
        Router::new()
            .fallback_service(spa)
            .layer(SetResponseHeaderLayer::overriding(
                header::X_FRAME_OPTIONS,
                HeaderValue::from_static("DENY"),
            ))
            .layer(SetResponseHeaderLayer::overriding(
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static("frame-ancestors 'none'"),
            ))
    } else {
        Router::new().fallback(|| async {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Html("<!doctype html><title>Admin not built</title><p>The admin isn't built. Run <code>npm ci &amp;&amp; npm run build</code> in <code>admin/</code>.</p>"),
            )
        })
    }
}

/// `GET /media/{sha256}/{name}`: a public original (see [`media::serve_original`]).
async fn media_file(
    State(state): State<AppState>,
    UrlPath((sha, _name)): UrlPath<(String, String)>,
    req: Request,
) -> Response {
    media::serve_original(&state, &sha, req).await
}

/// `GET /media/{sha256}/v/{width}.{ext}`: an image variant (E05-03).
async fn media_variant(
    State(state): State<AppState>,
    UrlPath((sha, file)): UrlPath<(String, String)>,
    req: Request,
) -> Response {
    media::variants::serve(&state, &sha, &file, req).await
}

#[derive(serde::Deserialize)]
struct SignedQuery {
    expires: Option<i64>,
    sig: Option<String>,
}

/// `GET /media/private/{id}?expires=…&sig=…`: a private file by signed URL (E05-05).
async fn media_signed(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    axum::extract::Query(q): axum::extract::Query<SignedQuery>,
    req: Request,
) -> Response {
    media::serve_signed(&state, &id, q.expires, q.sig.as_deref(), req).await
}

/// Serves `app` on `listener` until Ctrl-C or SIGTERM, then drains in-flight
/// requests.
pub async fn serve(listener: tokio::net::TcpListener, app: Router) -> std::io::Result<()> {
    let app = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
}

/// Resolves on Ctrl-C or SIGTERM.
pub async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
    tracing::info!("shutting down");
}
