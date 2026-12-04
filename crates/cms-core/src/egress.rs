//! Module HTTP egress (E11-10): the only way a module reaches the network.
//!
//! A module's `http:<host>[:<port>]` capabilities are its whole allow-list,
//! shown and approved like any other capability. For each request [`fetch`]:
//!
//! - refuses a URL whose host (and port: 443 or 80 unless the capability
//!   names one) isn't declared, any scheme but `https` (plain `http` only to
//!   hosts on [`EgressConfig::private_hosts`], for development), and URLs with
//!   credentials;
//! - resolves the host once and refuses it if any address isn't public
//!   (loopback, private, link-local, CGNAT, multicast, documentation, ULA,
//!   IPv4-mapped forms of those, …), then connects to exactly those
//!   addresses, so DNS rebinding can't swap one in later;
//! - never follows redirects (the module sees the 3xx and its `location`; a
//!   redirect elsewhere would leave the allow-list);
//! - caps time (10 s), request and response bodies (1 MiB each) and headers,
//!   and strips hop-by-hop, `host`, `proxy-*` and `cookie` headers;
//! - adds a stored secret as `authorization: Bearer …` when the request names
//!   one the module holds a `secret:<name>` capability for; the module never
//!   sees its value.
//!
//! Filters and interceptors get no egress at all (the host refuses before
//! calling this). An optional forward proxy (`CMS_EGRESS_PROXY`) carries every
//! request, for networks where only the proxy may reach out. **The proxy
//! resolves the name again**, so the address pinning above no longer holds
//! end to end: such a proxy must refuse private, loopback, link-local and
//! metadata addresses itself (Smokescreen's default policy does). `cms` still
//! checks the addresses it resolves, and says so in a warning the first time
//! it uses the proxy.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::extension::Manifest;
use crate::extension::capability::Capability;

/// The longest a request may take, whatever the module asks for.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_BODY: usize = 1024 * 1024;
const MAX_HEADERS: usize = 50;
const MAX_HEADER_BYTES: usize = 8 * 1024;
const METHODS: &[&str] = &["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"];
/// Never sent as the module set them.
const DROPPED_HEADERS: &[&str] = &[
    "host",
    "connection",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "cookie",
];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EgressConfig {
    /// Hosts allowed to resolve to private or loopback addresses, and to use
    /// plain `http` (`CMS_EGRESS_PRIVATE_HOSTS`, comma-separated). For local
    /// development and tests; empty in production.
    pub private_hosts: Vec<String>,
    /// A forward proxy for every request (`CMS_EGRESS_PROXY`). It must deny
    /// private and metadata addresses itself: it resolves names again.
    pub proxy: Option<String>,
    /// Fixed addresses for hosts, like curl's `--resolve`
    /// (`CMS_EGRESS_RESOLVE=host=ip,…`). For development and tests.
    pub resolve: std::collections::BTreeMap<String, IpAddr>,
}

/// `HttpRequest` as the guest encodes it (`cms_sdk::types::HttpRequest`).
#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: Vec<u8>,
    #[serde(default)]
    pub timeout_ms: Option<u32>,
    /// The name of a secret the module holds `secret:<name>` for.
    #[serde(default)]
    pub auth_secret: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Why a request didn't happen or didn't finish: `code` is what the guest sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub code: &'static str,
    pub message: String,
}

fn refused(code: &'static str, message: impl Into<String>) -> Refused {
    Refused {
        code,
        message: message.into(),
    }
}

/// The hosts and ports `manifest` may reach.
pub fn allowed(manifest: &Manifest) -> Vec<(String, Option<u16>)> {
    manifest
        .capabilities
        .iter()
        .filter_map(|c| match Capability::parse(c) {
            Ok(Capability::Http { host, port }) => Some((host, port)),
            _ => None,
        })
        .collect()
}

/// Whether `manifest` may use the secret `name` in requests.
pub fn holds_secret(manifest: &Manifest, name: &str) -> bool {
    manifest
        .capabilities
        .iter()
        .any(|c| matches!(Capability::parse(c), Ok(Capability::Secret { name: n }) if n == name))
}

/// Checks `req` against the allow-list and returns the parsed URL.
pub fn check(
    req: &Request,
    allowed: &[(String, Option<u16>)],
    config: &EgressConfig,
) -> Result<url::Url, Refused> {
    let url = url::Url::parse(&req.url).map_err(|_| refused("invalid_input", "not a URL"))?;
    let host = url
        .host_str()
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
        .ok_or_else(|| refused("invalid_input", "the URL has no host"))?;
    let port = url.port_or_known_default().unwrap_or(443);
    let declared = allowed.iter().any(|(h, p)| {
        *h == host
            && match p {
                Some(p) => *p == port,
                None => port == 443 || port == 80,
            }
    });
    if !declared {
        return Err(refused(
            "egress_denied",
            format!("{host}:{port} isn't in this module's http capabilities"),
        ));
    }
    let private_ok = config.private_hosts.contains(&host);
    match url.scheme() {
        "https" => {}
        "http" if private_ok => {}
        other => {
            return Err(refused(
                "egress_denied",
                format!("only https requests are allowed, not {other}"),
            ));
        }
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(refused(
            "egress_denied",
            "credentials in the URL aren't allowed; use a secret",
        ));
    }
    if !METHODS.contains(&req.method.to_ascii_uppercase().as_str()) {
        return Err(refused(
            "invalid_input",
            format!("method {} isn't supported", req.method),
        ));
    }
    if req.body.len() > MAX_BODY {
        return Err(refused("invalid_input", "the request body is over 1 MiB"));
    }
    let header_bytes: usize = req.headers.iter().map(|(k, v)| k.len() + v.len()).sum();
    if req.headers.len() > MAX_HEADERS || header_bytes > MAX_HEADER_BYTES {
        return Err(refused("invalid_input", "too many request headers"));
    }
    Ok(url)
}

/// Whether `ip` is a public unicast address (what `IpAddr::is_global` will be).
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return public_v4(v4);
            }
            let s = v6.segments();
            !(v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link-local
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
                || (s[0] == 0x0064 && s[1] == 0xff9b) // NAT64
                || s[0] == 0x2002 // 6to4 (embeds any IPv4)
                || (s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0)) // v4-compatible and similar
        }
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // CGNAT 100.64/10
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF protocol assignments
        || (o[0] == 198 && (o[1] & 0xfe) == 18) // benchmarking 198.18/15
        || o[0] >= 240) // reserved
}

/// Performs `req` for the module `manifest` after [`check`] and the address
/// rule. `secret` is the value of `req.auth_secret` (looked up by the caller
/// only after [`holds_secret`]).
pub async fn fetch(
    req: &Request,
    manifest: &Manifest,
    config: &EgressConfig,
    secret: Option<&str>,
) -> Result<Response, Refused> {
    let url = check(req, &allowed(manifest), config)?;
    let host = url
        .host_str()
        .unwrap_or_default()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let port = url.port_or_known_default().unwrap_or(443);
    let private_ok = config.private_hosts.contains(&host);
    let addrs = addresses(&host, port, private_ok, config).await?;
    let timeout = req
        .timeout_ms
        .map(|ms| Duration::from_millis(ms.into()))
        .unwrap_or(MAX_TIMEOUT)
        .min(MAX_TIMEOUT);
    let client = client(&host, &addrs, timeout, config)?;
    let method = reqwest::Method::from_bytes(req.method.to_ascii_uppercase().as_bytes())
        .map_err(|_| refused("invalid_input", "bad method"))?;
    let mut request = client.request(method, url.clone());
    for (k, v) in &req.headers {
        let lower = k.to_ascii_lowercase();
        if DROPPED_HEADERS.contains(&lower.as_str())
            || lower.starts_with("proxy-")
            || (secret.is_some() && lower == "authorization")
        {
            continue;
        }
        request = request.header(k.as_str(), v.as_str());
    }
    if let Some(secret) = secret {
        request = request.bearer_auth(secret);
    }
    if !req.body.is_empty() {
        request = request.body(req.body.clone());
    }
    let mut res = request
        .send()
        .await
        .map_err(|e| send_error(&e, &host, timeout))?;
    let status = res.status().as_u16();
    let headers = res
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
        .filter(|(k, _)| k != "set-cookie")
        .take(MAX_HEADERS)
        .collect();
    let body = read_body(&mut res, MAX_BODY, &host, timeout).await?;
    tracing::info!(host = %host, status, bytes = body.len(), "module egress");
    Ok(Response {
        status,
        headers,
        body,
    })
}

/// A `GET` the host makes for itself (not for a module), on the same rules:
/// `https` only (plain `http` to [`EgressConfig::private_hosts`]), no
/// credentials in the URL, public addresses only and pinned, no redirects
/// (a 3xx comes back as it is), and `timeout` and `max_body` caps. For
/// client ID metadata documents (E13-11).
pub async fn get(
    url: &url::Url,
    accept: &str,
    max_body: usize,
    timeout: Duration,
    config: &EgressConfig,
) -> Result<Response, Refused> {
    let host = url
        .host_str()
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
        .ok_or_else(|| refused("invalid_input", "the URL has no host"))?;
    let private_ok = config.private_hosts.contains(&host);
    match url.scheme() {
        "https" => {}
        "http" if private_ok => {}
        other => {
            return Err(refused(
                "egress_denied",
                format!("only https requests are allowed, not {other}"),
            ));
        }
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(refused(
            "egress_denied",
            "credentials in the URL aren't allowed",
        ));
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs = addresses(&host, port, private_ok, config).await?;
    let client = client(&host, &addrs, timeout.min(MAX_TIMEOUT), config)?;
    let mut res = client
        .get(url.clone())
        .header(reqwest::header::ACCEPT, accept)
        .send()
        .await
        .map_err(|e| send_error(&e, &host, timeout))?;
    let status = res.status().as_u16();
    let body = read_body(&mut res, max_body, &host, timeout).await?;
    tracing::info!(host = %host, status, bytes = body.len(), "host egress");
    Ok(Response {
        status,
        headers: Vec::new(),
        body,
    })
}

/// Resolves `host` once and refuses it if any address isn't public (unless
/// `private_ok`); the caller connects to exactly these.
async fn addresses(
    host: &str,
    port: u16,
    private_ok: bool,
    config: &EgressConfig,
) -> Result<Vec<SocketAddr>, Refused> {
    let fixed = config
        .resolve
        .get(host)
        .copied()
        .or(host.parse::<IpAddr>().ok());
    let addrs: Vec<SocketAddr> = match fixed {
        Some(ip) => vec![SocketAddr::new(ip, port)],
        None => tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| refused("egress_failed", format!("{host} doesn't resolve: {e}")))?
            .collect(),
    };
    if addrs.is_empty() {
        return Err(refused("egress_failed", format!("{host} doesn't resolve")));
    }
    if !private_ok && let Some(a) = addrs.iter().find(|a| !is_public(a.ip())) {
        return Err(refused(
            "egress_denied",
            format!(
                "{host} resolves to {}, which isn't a public address",
                a.ip()
            ),
        ));
    }
    Ok(addrs)
}

/// A client that never follows redirects and connects only to `addrs` (or
/// through the configured proxy).
fn client(
    host: &str,
    addrs: &[SocketAddr],
    timeout: Duration,
    config: &EgressConfig,
) -> Result<reqwest::Client, Refused> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .user_agent(concat!("wordrust/", env!("CARGO_PKG_VERSION")));
    builder = match &config.proxy {
        Some(proxy) => {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                tracing::warn!(
                    "egress goes through CMS_EGRESS_PROXY, which resolves names again: it must refuse private and metadata addresses itself"
                );
            });
            builder.proxy(
                reqwest::Proxy::all(proxy)
                    .map_err(|e| refused("egress_failed", format!("the egress proxy: {e}")))?,
            )
        }
        // Only the addresses checked above.
        None => builder.no_proxy().resolve_to_addrs(host, addrs),
    };
    builder
        .build()
        .map_err(|e| refused("egress_failed", e.to_string()))
}

fn send_error(e: &reqwest::Error, host: &str, timeout: Duration) -> Refused {
    if e.is_timeout() {
        refused(
            "egress_timeout",
            format!("{host} took longer than {} ms", timeout.as_millis()),
        )
    } else {
        refused("egress_failed", format!("{host}: {}", without_url(e)))
    }
}

/// The body, refused as soon as it passes `max` bytes.
async fn read_body(
    res: &mut reqwest::Response,
    max: usize,
    host: &str,
    timeout: Duration,
) -> Result<Vec<u8>, Refused> {
    let mut body = Vec::new();
    while let Some(chunk) = res
        .chunk()
        .await
        .map_err(|e| send_error(&e, host, timeout))?
    {
        if body.len() + chunk.len() > max {
            return Err(refused(
                "response_too_large",
                format!("the response body is over {max} bytes"),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// An error's text without the URL (its query string may carry data).
fn without_url(e: &reqwest::Error) -> String {
    let mut s = e.to_string();
    if let Some(url) = e.url() {
        s = s.replace(url.as_str(), "");
    }
    s.trim().trim_end_matches(':').trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(caps: &[&str]) -> Manifest {
        Manifest::parse(&format!(
            "id = \"m\"\nversion = \"0.1.0\"\ncontract = \"cms@1\"\nlicense = \"MIT\"\nrequires = {{ core = \"^0.1\" }}\ncapabilities = [{}]\n",
            caps.iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ))
        .unwrap()
    }

    fn req(url: &str) -> Request {
        Request {
            method: "GET".into(),
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout_ms: None,
            auth_secret: None,
        }
    }

    #[test]
    fn only_declared_hosts_and_ports_over_https() {
        let m = manifest(&["http:api.example.com", "http:hooks.example.com:8443"]);
        let ok = |u: &str| check(&req(u), &allowed(&m), &EgressConfig::default());
        assert!(ok("https://api.example.com/v1?q=1").is_ok());
        assert!(ok("https://API.example.com./v1").is_ok());
        assert!(ok("https://hooks.example.com:8443/x").is_ok());
        for bad in [
            "https://evil.example.com/",
            "https://api.example.com.evil.test/",
            "https://api.example.com:8443/",
            "https://hooks.example.com/",
            "http://api.example.com/",
            "ftp://api.example.com/",
            "https://user:pw@api.example.com/",
            "file:///etc/passwd",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        assert_eq!(
            ok("https://evil.example.com/").unwrap_err().code,
            "egress_denied"
        );
    }

    #[test]
    fn private_addresses_are_never_public() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "198.18.0.1",
            "192.0.0.1",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "2001:db8::1",
            "64:ff9b::a00:1",
            "2002:a00:1::",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["93.184.216.34", "1.1.1.1", "2606:4700:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn a_name_resolving_to_a_private_address_is_refused() {
        let m = manifest(&["http:metadata.example.com"]);
        let config = EgressConfig {
            resolve: [(
                "metadata.example.com".to_string(),
                "169.254.169.254".parse().unwrap(),
            )]
            .into(),
            ..Default::default()
        };
        let e = fetch(&req("https://metadata.example.com/"), &m, &config, None)
            .await
            .unwrap_err();
        assert_eq!(e.code, "egress_denied");
        assert!(
            e.message.contains("isn't a public address"),
            "{}",
            e.message
        );
    }

    #[test]
    fn secrets_need_their_capability() {
        let m = manifest(&["http:api.example.com", "secret:stripe_key"]);
        assert!(holds_secret(&m, "stripe_key"));
        assert!(!holds_secret(&m, "other"));
    }
}
