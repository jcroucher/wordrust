//! The storefront: plain HTML forms and redirects, so buying needs no
//! script. Every route answers JSON instead when asked
//! (`Accept: application/json`), which is the cart API.
//!
//! | Route | |
//! |---|---|
//! | `GET /cart` | the cart page |
//! | `POST /cart/add` | `variant`, `qty` |
//! | `POST /cart/update` | `qty.<variant>=<n>` per line (0 removes) |
//! | `POST /cart/coupon` | `code`; with `remove=1` takes it off |
//! | `POST /cart/address` | `country`, `state`, `postcode` (to see shipping and tax) |
//! | `POST /cart/shipping` | `rate` |
//! | `GET /checkout`, `POST /checkout` | the checkout: places the order, then sends the shopper to pay |
//! | `GET /order/{id}?key=` | the order's page (the key is in the customer's link) |
//! | `POST /order/{id}/pay` | `key`: pay for an unpaid order again |
//! | `POST /commerce/webhooks/stripe` | the payment provider's notices |
//!
//! The cart is named by the [`cart::COOKIE`] cookie (`HttpOnly`,
//! `SameSite=Lax`, so another site can't post to it). With the store
//! switched off, every route but the webhook answers 404.

use std::collections::BTreeMap;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Digest;
use uuid::Uuid;

use super::cart::{self, Address, Cart};
use super::orders::{self, Checkout};
use super::{Settings, payments};
use crate::error::{ApiError, ApiResult};
use crate::public::Page;
use crate::state::AppState;

/// Checkouts per address per minute (each may call the payment provider).
const CHECKOUTS_PER_MINUTE: u32 = 20;
/// Coupon codes tried per address, and per cart, per minute.
const COUPONS_PER_MINUTE: u32 = 10;
/// ... and by everyone together, where addresses are hidden.
const COUPONS_PER_MINUTE_EVERYONE: u32 = 120;
/// Form bodies are small.
const BODY_LIMIT: usize = 64 * 1024;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/cart", get(show_cart))
        .route("/cart/add", post(add))
        .route("/cart/update", post(update))
        .route("/cart/coupon", post(coupon))
        .route("/cart/address", post(address))
        .route("/cart/shipping", post(shipping))
        .route("/checkout", get(show_checkout).post(checkout))
        .route("/order/{id}", get(show_order))
        .route("/order/{id}/pay", post(pay))
        .route("/commerce/webhooks/stripe", post(webhook))
        .layer(DefaultBodyLimit::max(
            payments::MAX_WEBHOOK_BYTES.max(BODY_LIMIT),
        ))
}

fn wants_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json"))
}

fn cookie_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|p| p.trim().split_once('='))
        .find(|(k, _)| *k == cart::COOKIE)
        .map(|(_, v)| v.to_string())
}

fn set_cookie(state: &AppState, res: &mut Response, token: Option<&str>) {
    let secure = if state.config.base_url.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let v = match token {
        Some(t) => format!(
            "{}={t}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}",
            cart::COOKIE,
            cart::LIFETIME_DAYS * 86_400
        ),
        None => format!(
            "{}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}",
            cart::COOKIE
        ),
    };
    if let Ok(v) = HeaderValue::from_str(&v) {
        res.headers_mut().append(header::SET_COOKIE, v);
    }
}

fn too_many(retry: u64) -> Response {
    let mut res = StatusCode::TOO_MANY_REQUESTS.into_response();
    if let Ok(v) = HeaderValue::from_str(&retry.to_string()) {
        res.headers_mut().insert(header::RETRY_AFTER, v);
    }
    no_store(res)
}

fn no_store(mut res: Response) -> Response {
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn see_other(to: &str) -> Response {
    let mut res = StatusCode::SEE_OTHER.into_response();
    if let Ok(v) = HeaderValue::from_str(to) {
        res.headers_mut().insert(header::LOCATION, v);
    }
    res
}

/// The store's settings, or 404 when it's switched off.
async fn open_store(state: &AppState) -> ApiResult<Settings> {
    let mut conn = state.pool.acquire().await?;
    let s = super::settings(&mut conn).await?;
    if !s.enabled {
        return Err(ApiError::not_found());
    }
    Ok(s)
}

async fn render(
    state: &AppState,
    view: &str,
    title: &str,
    data: Value,
    status: StatusCode,
) -> Response {
    let page = Page::Commerce {
        view: view.into(),
        title: title.into(),
        data,
    };
    let mut res = match state.renderer().render(state, page).await {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    *res.status_mut() = status;
    // The checkout and an unpaid order's page post on to the payment
    // provider (a redirect after the form), which `form-action` covers.
    if matches!(view, "checkout" | "order") {
        let origin = payments::checkout_origin(&state.config);
        if let Some(csp) = res
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            && let Ok(v) = HeaderValue::from_str(&csp.replace(
                "form-action 'self'",
                &format!("form-action 'self' {origin}"),
            ))
        {
            res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, v);
        }
    }
    no_store(res)
}

/// The shopper's cart (a new, unsaved one if they have none) and its token.
async fn current(
    state: &AppState,
    headers: &HeaderMap,
    lock: bool,
) -> ApiResult<(Cart, String, bool)> {
    let mut conn = state.pool.acquire().await?;
    if let Some(token) = cookie_token(headers)
        && let Some(c) = cart::load(&mut conn, &token, lock).await?
    {
        return Ok((c, token, false));
    }
    let (c, token) = cart::new_cart();
    Ok((c, token, true))
}

/// Prices and shows the cart: the page, or the JSON.
async fn cart_answer(
    state: &AppState,
    headers: &HeaderMap,
    settings: &Settings,
    mut c: Cart,
    token: &str,
    new: bool,
    error: Option<ApiError>,
) -> Response {
    let mut conn = match state.pool.acquire().await {
        Ok(c) => c,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let priced = match cart::price(&mut conn, settings, &mut c).await {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    if priced.changed
        && !new
        && let Err(e) = cart::save(&mut conn, &c, token).await
    {
        return ApiError::from(e).into_response();
    }
    let mut view = cart::view(settings, &c, &priced);
    let status = error.as_ref().map_or(StatusCode::OK, |e| e.status);
    if let Some(e) = &error {
        view["error"] = json!(e.message);
    }
    if wants_json(headers) {
        return no_store((status, axum::Json(view)).into_response());
    }
    render(state, "cart", "Cart", view, status).await
}

async fn show_cart(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let settings = match open_store(&state).await {
        Ok(s) => s,
        Err(e) => return e.into_response(),
    };
    match current(&state, &headers, false).await {
        Ok((c, token, new)) => cart_answer(&state, &headers, &settings, c, &token, new, None).await,
        Err(e) => e.into_response(),
    }
}

/// Runs `change` on the shopper's cart, saves it, and answers: JSON, or a
/// redirect to the cart (the cart page with the error, when it failed).
async fn change(
    state: &AppState,
    headers: &HeaderMap,
    change: impl FnOnce(&mut Cart) -> ApiResult<()>,
) -> Response {
    let settings = match open_store(state).await {
        Ok(s) => s,
        Err(e) => return e.into_response(),
    };
    let (mut c, token, new) = match current(state, headers, false).await {
        Ok(x) => x,
        Err(e) => return e.into_response(),
    };
    if let Err(e) = change(&mut c) {
        return cart_answer(state, headers, &settings, c, &token, new, Some(e)).await;
    }
    let saved = async {
        let mut conn = state.pool.acquire().await?;
        cart::save(&mut conn, &c, &token).await
    }
    .await;
    if let Err(e) = saved {
        return ApiError::from(e).into_response();
    }
    let mut res = if wants_json(headers) {
        cart_answer(state, headers, &settings, c, &token, false, None).await
    } else {
        no_store(see_other("/cart"))
    };
    if new {
        set_cookie(state, &mut res, Some(&token));
    }
    res
}

fn form(body: &Bytes) -> BTreeMap<String, String> {
    url::form_urlencoded::parse(body)
        .take(200)
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn qty_of(f: &BTreeMap<String, String>, key: &str) -> ApiResult<u32> {
    match f.get(key).map(|s| s.trim()) {
        None | Some("") => Ok(1),
        Some(s) => s
            .parse()
            .map_err(|_| ApiError::field("qty", "Enter how many you'd like.")),
    }
}

async fn add(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let f = form(&body);
    let variant = f.get("variant").and_then(|v| v.parse::<Uuid>().ok());
    let qty = qty_of(&f, "qty");
    let pool = state.pool.clone();
    // Only a variant that can be bought goes in.
    let buyable = match variant {
        Some(v) => match pool.acquire().await {
            Ok(mut conn) => super::items(&mut conn, &[v])
                .await
                .map(|i| i.contains_key(&v))
                .unwrap_or(false),
            Err(_) => false,
        },
        None => false,
    };
    change(&state, &headers, |c| {
        let qty = qty?;
        match variant {
            Some(v) if buyable => c.add(v, qty),
            _ => Err(ApiError::field("variant", "That isn't for sale.")),
        }
    })
    .await
}

async fn update(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let f = form(&body);
    change(&state, &headers, |c| {
        for (k, v) in &f {
            let Some(id) = k.strip_prefix("qty.").and_then(|s| s.parse::<Uuid>().ok()) else {
                continue;
            };
            let qty: u32 = v
                .trim()
                .parse()
                .map_err(|_| ApiError::field("qty", "Enter how many you'd like."))?;
            if qty == 0 || c.lines.iter().any(|l| l.variant == id) {
                c.set(id, qty)?;
            }
        }
        Ok(())
    })
    .await
}

async fn coupon(
    State(state): State<AppState>,
    headers: HeaderMap,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    body: Bytes,
) -> Response {
    let f = form(&body);
    let code = f.get("code").cloned().unwrap_or_default();
    let remove = f.get("remove").is_some_and(|v| v == "1");
    // Trying codes is limited, so they can't be guessed at speed: per cart
    // (a coupon needs a cart with something in it), and per address, or,
    // where a proxy hides addresses, across everyone.
    if !remove {
        let token = cookie_token(&headers);
        let has_cart = match (&token, state.pool.acquire().await) {
            (Some(t), Ok(mut conn)) => cart::load(&mut conn, t, false)
                .await
                .ok()
                .flatten()
                .is_some_and(|c| !c.is_empty()),
            _ => false,
        };
        if !has_cart {
            return ApiError::conflict("cart_empty", "Add something to your cart first.")
                .into_response();
        }
        let ip = peer.map(|axum::Extension(axum::extract::ConnectInfo(a))| a.ip());
        let mut keys = vec![(
            format!(
                "coupon-cart:{}",
                hex::encode(&sha2::Sha256::digest(token.unwrap_or_default().as_bytes())[..12])
            ),
            COUPONS_PER_MINUTE,
        )];
        match ip {
            Some(ip) if state.login_limiter.ip_limit().is_some() => {
                keys.push((
                    format!("coupon:{}", crate::auth::rate::address_key(ip)),
                    COUPONS_PER_MINUTE,
                ));
            }
            _ => keys.push(("coupon:everyone".into(), COUPONS_PER_MINUTE_EVERYONE)),
        }
        for (key, limit) in keys {
            if let Err(retry) = state.form_rate_limiter.check(&key, Some(limit)) {
                return too_many(retry);
            }
        }
    }
    change(&state, &headers, |c| {
        if remove {
            c.remove_coupon(&code);
            Ok(())
        } else {
            c.add_coupon(&code)
        }
    })
    .await
}

fn address_from(f: &BTreeMap<String, String>) -> Address {
    let g = |k: &str| f.get(k).cloned().unwrap_or_default();
    Address {
        name: g("name"),
        line1: g("line1"),
        line2: g("line2"),
        city: g("city"),
        state: g("state"),
        postcode: g("postcode"),
        country: g("country"),
        phone: g("phone"),
    }
}

async fn address(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let f = form(&body);
    change(&state, &headers, |c| {
        let mut a = c.address.clone().unwrap_or_default();
        let given = address_from(&f).clean()?;
        a.country = given.country;
        a.state = given.state;
        a.postcode = given.postcode;
        c.address = Some(a);
        Ok(())
    })
    .await
}

async fn shipping(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let f = form(&body);
    change(&state, &headers, |c| {
        c.shipping = f
            .get("rate")
            .filter(|r| !r.is_empty() && r.len() <= 100)
            .cloned();
        Ok(())
    })
    .await
}

async fn show_checkout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let settings = match open_store(&state).await {
        Ok(s) => s,
        Err(e) => return e.into_response(),
    };
    let (c, token, new) = match current(&state, &headers, false).await {
        Ok(x) => x,
        Err(e) => return e.into_response(),
    };
    if c.is_empty() && !wants_json(&headers) {
        return no_store(see_other("/cart"));
    }
    checkout_answer(&state, &headers, &settings, c, &token, new, None, None).await
}

#[allow(clippy::too_many_arguments)]
async fn checkout_answer(
    state: &AppState,
    headers: &HeaderMap,
    settings: &Settings,
    mut c: Cart,
    token: &str,
    new: bool,
    error: Option<ApiError>,
    entered: Option<&BTreeMap<String, String>>,
) -> Response {
    let mut conn = match state.pool.acquire().await {
        Ok(c) => c,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let priced = match cart::price(&mut conn, settings, &mut c).await {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    if priced.changed
        && !new
        && let Err(e) = cart::save(&mut conn, &c, token).await
    {
        return ApiError::from(e).into_response();
    }
    let mut view = cart::view(settings, &c, &priced);
    view["entered"] = json!(entered.cloned().unwrap_or_default());
    let status = error.as_ref().map_or(StatusCode::OK, |e| e.status);
    if let Some(e) = &error {
        view["error"] = json!(e.message);
        view["fields"] = json!(e.fields);
    }
    if wants_json(headers) {
        return no_store((status, axum::Json(view)).into_response());
    }
    render(state, "checkout", "Checkout", view, status).await
}

async fn checkout(
    State(state): State<AppState>,
    headers: HeaderMap,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    body: Bytes,
) -> Response {
    let settings = match open_store(&state).await {
        Ok(s) => s,
        Err(e) => return e.into_response(),
    };
    let ip = peer.map(|axum::Extension(axum::extract::ConnectInfo(a))| a.ip());
    if state.login_limiter.ip_limit().is_some()
        && let Some(ip) = ip
        && let Err(retry) = state.form_rate_limiter.check(
            &format!("checkout:{}", crate::auth::rate::address_key(ip)),
            Some(CHECKOUTS_PER_MINUTE),
        )
    {
        return too_many(retry);
    }
    let f = form(&body);
    let Some(token) = cookie_token(&headers) else {
        return no_store(see_other("/cart"));
    };
    let shipping = f.get("shipping").filter(|s| !s.is_empty()).cloned();
    // The total the shopper saw for the rate they picked; without one, the
    // page's total.
    let expected = shipping
        .as_ref()
        .and_then(|r| f.get(&format!("expected_total.{r}")))
        .or_else(|| f.get("expected_total"))
        .and_then(|s| s.parse().ok());
    let input = Checkout {
        email: f.get("email").cloned().unwrap_or_default(),
        address: address_from(&f),
        billing: None,
        shipping,
        expected_total: expected,
        note: f.get("note").cloned(),
    };
    let placed = match orders::place(&state, &token, input).await {
        Ok(p) => p,
        Err(e) => {
            // Back to the checkout with what was entered and why.
            let mut conn = match state.pool.acquire().await {
                Ok(c) => c,
                Err(e) => return ApiError::from(e).into_response(),
            };
            let mut c = match cart::load(&mut conn, &token, false).await {
                Ok(Some(c)) => c,
                _ => return no_store(see_other("/cart")),
            };
            // Keep the address (so shipping can be offered for it) and the
            // email, when they're usable.
            if let Ok(a) = address_from(&f).clean()
                && !a.country.is_empty()
            {
                c.address = Some(a);
            }
            if let Some(email) = f.get("email").map(|e| e.trim().to_lowercase())
                && crate::email::valid_address(&email)
            {
                c.email = Some(email);
            }
            if let Err(e) = cart::save(&mut conn, &c, &token).await {
                return ApiError::from(e).into_response();
            }
            drop(conn);
            return checkout_answer(
                &state,
                &headers,
                &settings,
                c,
                &token,
                false,
                Some(e),
                Some(&f),
            )
            .await;
        }
    };
    let order_page = format!("/order/{}?key={}", placed.id, placed.key);
    let to = match payments::start(&state, placed.id).await {
        Ok(Some(url)) => url,
        Ok(None) => order_page.clone(),
        // The order stands; its page offers to try paying again.
        Err(e) => {
            tracing::warn!(order = %placed.id, error = %e.message, "couldn't start the payment");
            format!("{order_page}&payment_error=1")
        }
    };
    let mut res = if wants_json(&headers) {
        no_store(
            axum::Json(json!({ "order": placed, "pay": to, "order_url": order_page }))
                .into_response(),
        )
    } else {
        no_store(see_other(&to))
    };
    set_cookie(&state, &mut res, None);
    res
}

#[derive(Debug, Deserialize)]
struct OrderQuery {
    key: Option<String>,
    session: Option<String>,
    cancelled: Option<String>,
    payment_error: Option<String>,
}

async fn show_order(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(q): Query<OrderQuery>,
) -> Response {
    let settings = match open_store(&state).await {
        Ok(s) => s,
        Err(e) => return e.into_response(),
    };
    if !q
        .key
        .as_deref()
        .is_some_and(|k| orders::key_ok(&state, id, k))
    {
        return ApiError::not_found().into_response();
    }
    // Back from paying: ask the provider rather than wait for its webhook.
    if q.session.is_some()
        && let Err(e) = payments::reconcile(&state, id).await
    {
        tracing::warn!(order = %id, error = %e.message, "couldn't check the payment");
    }
    let mut conn = match state.pool.acquire().await {
        Ok(c) => c,
        Err(e) => return ApiError::from(e).into_response(),
    };
    let o = match orders::find(&mut conn, id, false).await {
        Ok(Some(o)) => o,
        Ok(None) => return ApiError::not_found().into_response(),
        Err(e) => return ApiError::from(e).into_response(),
    };
    let mut data = match orders::email_data(&state, &settings, &o) {
        Ok(d) => d,
        Err(e) => return e.into_response(),
    };
    data["id"] = json!(o.id);
    data["status"] = json!(o.status);
    data["key"] = json!(q.key);
    data["unpaid"] = json!(matches!(
        o.status.as_str(),
        "awaiting_payment" | "failed" | "pending"
    ));
    data["cancelled_payment"] = json!(q.cancelled.is_some());
    data["payment_error"] = json!(q.payment_error.is_some());
    data["placed_at"] = json!(o.created_at);
    if wants_json(&headers) {
        return no_store(axum::Json(data).into_response());
    }
    let title = format!("Order {}", o.number);
    render(&state, "order", &title, data, StatusCode::OK).await
}

async fn pay(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> Response {
    if let Err(e) = open_store(&state).await {
        return e.into_response();
    }
    let f = form(&body);
    let Some(key) = f.get("key").filter(|k| orders::key_ok(&state, id, k)) else {
        return ApiError::not_found().into_response();
    };
    let order_page = format!("/order/{id}?key={key}");
    let to = match payments::start(&state, id).await {
        Ok(Some(url)) => url,
        Ok(None) => order_page,
        Err(e) => {
            tracing::warn!(order = %id, error = %e.message, "couldn't start the payment");
            format!("{order_page}&payment_error=1")
        }
    };
    if wants_json(&headers) {
        return no_store(axum::Json(json!({ "pay": to })).into_response());
    }
    no_store(see_other(&to))
}

async fn webhook(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(sig) = headers
        .get("stripe-signature")
        .and_then(|v| v.to_str().ok())
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match payments::receive(&state, sig, &body).await {
        Ok(new) => axum::Json(json!({ "received": true, "duplicate": !new })).into_response(),
        Err(e) => e.into_response(),
    }
}
