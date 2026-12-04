//! Where imported media comes from: a copy of `wp-content/uploads` (a directory,
//! or a zip that is checked and extracted first), or the original site over HTTP.

use std::fs::File;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use url::Url;

use crate::media::MAX_BYTES;

/// Most entries accepted in an uploads zip.
const MAX_ZIP_ENTRIES: usize = 50_000;
/// Most bytes extracted from an uploads zip in total.
const MAX_ZIP_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Validates an uploads zip without extracting it: every entry must stay inside
/// the extraction directory (no zip-slip), and the counts must be sane.
pub fn check_zip(path: &Path) -> Result<(), String> {
    let mut archive = open_zip(path)?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(format!("The zip has more than {MAX_ZIP_ENTRIES} files."));
    }
    let mut total = 0u64;
    for i in 0..archive.len() {
        let entry = archive
            .by_index_raw(i)
            .map_err(|e| format!("The zip is damaged ({e})."))?;
        if entry.enclosed_name().is_none() || entry.is_symlink() {
            return Err(format!(
                "The zip contains an unsafe path ({}); it was rejected.",
                entry.name().unwrap_or_default()
            ));
        }
        total = total.saturating_add(entry.size());
    }
    if total > MAX_ZIP_TOTAL {
        return Err("The zip unpacks to more than 2 GB.".into());
    }
    Ok(())
}

fn open_zip(path: &Path) -> Result<zip::ZipArchive<File>, String> {
    let file = File::open(path).map_err(|e| format!("Can't open the zip ({e})."))?;
    zip::ZipArchive::new(file).map_err(|_| "That file isn't a valid zip.".to_string())
}

/// Extracts an uploads zip into `dest`, keeping only the part of each path after
/// an `uploads/` folder (so `wp-content/uploads/2024/03/a.jpg`, `uploads/2024/…`
/// and `2024/…` all land at `dest/2024/03/a.jpg`). Files over the media size
/// limit are skipped; they're reported later as missing.
pub fn extract_zip(path: &Path, dest: &Path) -> Result<(), String> {
    check_zip(path)?;
    let mut archive = open_zip(path)?;
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("The zip is damaged ({e})."))?;
        if entry.is_dir() || entry.size() > MAX_BYTES as u64 {
            continue;
        }
        let Some(name) = entry.enclosed_name() else {
            return Err("The zip contains an unsafe path; it was rejected.".into());
        };
        let Some(relative) = after_uploads(&name) else {
            continue;
        };
        let target = dest.join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = File::create(&target).map_err(|e| e.to_string())?;
        // `size()` is what the zip claims; cap what is actually read too.
        let mut limited = (&mut entry).take(MAX_BYTES as u64 + 1);
        let written = std::io::copy(&mut limited, &mut out).map_err(|e| e.to_string())?;
        if written > MAX_BYTES as u64 {
            drop(out);
            let _ = std::fs::remove_file(&target);
            continue;
        }
        out.flush().map_err(|e| e.to_string())?;
        total += written;
        if total > MAX_ZIP_TOTAL {
            return Err("The zip unpacks to more than 2 GB.".into());
        }
    }
    Ok(())
}

/// The path after the last `uploads` component, or the whole path when there is
/// none. Only normal components survive.
fn after_uploads(path: &Path) -> Option<PathBuf> {
    let parts: Vec<&std::ffi::OsStr> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p),
            _ => None,
        })
        .collect();
    let start = parts
        .iter()
        .rposition(|p| *p == "uploads")
        .map_or(0, |i| i + 1);
    let rest: PathBuf = parts[start..].iter().collect();
    (!rest.as_os_str().is_empty()).then_some(rest)
}

/// Finds an upload (path relative to `wp-content/uploads`) in a local copy, which
/// may be the uploads folder itself, `wp-content`, or the WordPress root.
pub fn find_in_dir(dir: &Path, relative: &str) -> Option<PathBuf> {
    let rel = Path::new(relative);
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    [
        dir.join(rel),
        dir.join("uploads").join(rel),
        dir.join("wp-content/uploads").join(rel),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// Reads a local upload, refusing anything over the media size limit.
pub fn read_local(path: &Path) -> Result<Vec<u8>, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_BYTES as u64 {
        return Err("larger than 25 MB".into());
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// The hosts an import may fetch media from: the old site's own (with or
/// without `www.`) and any the user added for offloaded media.
#[derive(Debug, Clone, Default)]
pub struct FetchHosts(Vec<String>);

impl FetchHosts {
    pub fn new<'a>(hosts: impl IntoIterator<Item = &'a str>) -> Self {
        let mut out: Vec<String> = Vec::new();
        for h in hosts {
            let h = bare(h);
            if !h.is_empty() && !out.contains(&h) {
                out.push(h);
            }
        }
        Self(out)
    }

    pub fn allows(&self, host: &str) -> bool {
        self.0.contains(&bare(host))
    }

    pub fn hosts(&self) -> &[String] {
        &self.0
    }
}

/// `https://WWW.Old.test:8080/x` or `www.old.test` → `old.test`.
fn bare(host: &str) -> String {
    let h = host.trim().to_ascii_lowercase();
    let h = h.split_once("://").map_or(h.as_str(), |(_, r)| r);
    let h = h.split(['/', '?', '#']).next().unwrap_or_default();
    let h = h.rsplit('@').next().unwrap_or_default();
    let h = h.split(':').next().unwrap_or_default();
    h.strip_prefix("www.").unwrap_or(h).to_string()
}

/// Fetches a media file from the original site. Only http(s) to hosts on
/// `allowed` (every redirect hop too) at public addresses; the address checked
/// is the one connected to (no DNS rebinding), redirects are followed by hand
/// and re-checked, and the body is capped.
pub async fn fetch(url: &str, allowed: &FetchHosts) -> Result<Vec<u8>, String> {
    fetch_with(
        url,
        &FetchOptions {
            allowed,
            authorization: None,
            allow_private: false,
        },
    )
    .await
}

/// How [`fetch_with`] fetches.
pub struct FetchOptions<'a> {
    pub allowed: &'a FetchHosts,
    /// An `Authorization` header, sent only to the first URL's host.
    pub authorization: Option<&'a str>,
    /// Private and loopback addresses too: only for an operator's own
    /// command (`cms import rest`), never for a request from the web.
    pub allow_private: bool,
}

/// [`fetch`] with credentials, or for an operator's local site.
pub async fn fetch_with(url: &str, opts: &FetchOptions<'_>) -> Result<Vec<u8>, String> {
    let allowed = opts.allowed;
    let mut current = Url::parse(url).map_err(|_| "not a valid URL".to_string())?;
    // Credentials go only to the first URL's origin (scheme, host and port):
    // never to another host, nor over http after an https start.
    let first_origin = current.origin();
    for _ in 0..=MAX_REDIRECTS {
        if !matches!(current.scheme(), "http" | "https") {
            return Err("only http and https URLs can be fetched".into());
        }
        let host = current
            .host_str()
            .ok_or_else(|| "the URL has no host".to_string())?
            .to_string();
        if !allowed.allows(&host) {
            return Err(format!(
                "{host} isn't one of the hosts media may be fetched from ({}); add it to the import's fetch hosts if it serves this site's media",
                allowed.hosts().join(", ")
            ));
        }
        let port = current
            .port_or_known_default()
            .ok_or_else(|| "the URL has no port".to_string())?;
        let addr = if opts.allow_private {
            any_address(&host, port).await?
        } else {
            public_address(&host, port).await?
        };
        let client = reqwest::Client::builder()
            // Ignore HTTP(S)_PROXY: a proxy would resolve the host again itself,
            // bypassing the address pinned below (DNS rebinding). The planned
            // egress proxy (E11) will be wired in explicitly, with its own checks.
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(FETCH_TIMEOUT)
            .connect_timeout(Duration::from_secs(10))
            .resolve(&host, addr)
            .user_agent(concat!("wordrust-importer/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| e.to_string())?;
        let mut request = client.get(current.clone());
        if let Some(auth) = opts
            .authorization
            .filter(|_| same_origin(&first_origin, &current))
        {
            request = request.header(reqwest::header::AUTHORIZATION, auth);
        }
        let mut response = request
            .send()
            .await
            .map_err(|e| format!("request failed ({})", e.without_url()))?;
        let status = response.status();
        if status.is_redirection() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "redirect without a location".to_string())?;
            current = current
                .join(location)
                .map_err(|_| "redirect to an invalid URL".to_string())?;
            continue;
        }
        if !status.is_success() {
            return Err(format!("the site answered {status}"));
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_BYTES as u64)
        {
            return Err("larger than 25 MB".into());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| format!("download failed ({})", e.without_url()))?
        {
            if body.len() + chunk.len() > MAX_BYTES {
                return Err("larger than 25 MB".into());
            }
            body.extend_from_slice(&chunk);
        }
        return Ok(body);
    }
    Err("too many redirects".into())
}

/// Whether `url` is at `origin` (scheme, host and port all equal).
fn same_origin(origin: &url::Origin, url: &Url) -> bool {
    url.origin() == *origin
}

/// Resolves `host` to an address to connect to, whatever it is.
async fn any_address(host: &str, port: u16) -> Result<SocketAddr, String> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| format!("can't resolve {host}"))?
        .next()
        .ok_or_else(|| format!("can't resolve {host}"))
}

/// Resolves `host` and returns an address to connect to, refusing hosts that
/// resolve to any non-public address.
async fn public_address(host: &str, port: u16) -> Result<SocketAddr, String> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| format!("can't resolve {host}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("can't resolve {host}"));
    }
    if let Some(bad) = addrs.iter().find(|a| !is_public(a.ip())) {
        return Err(format!(
            "{host} resolves to a private address ({}); refused",
            bad.ip()
        ));
    }
    Ok(addrs[0])
}

/// Whether an address is on the public internet (not loopback, private,
/// link-local, shared, documentation, multicast or reserved).
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_public_v4(v4),
            None => is_public_v6(v6),
        },
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || a == 0
        || (a == 100 && (64..128).contains(&b)) // shared address space
        || (a == 198 && (b == 18 || b == 19)) // benchmarking
        || (a == 192 && b == 0 && ip.octets()[2] == 0) // IETF protocol assignments
        || a >= 240)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    let first = seg[0];
    // IPv4 embedded in the last 32 bits (NAT64) or in bits 16..48 (6to4): a
    // translating gateway would deliver these to the embedded IPv4 address.
    let low_v4 = Ipv4Addr::from(((seg[6] as u32) << 16) | seg[7] as u32);
    let sixto4_v4 = Ipv4Addr::from(((seg[1] as u32) << 16) | seg[2] as u32);
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (first & 0xfe00) == 0xfc00 // unique local
        || (first & 0xffc0) == 0xfe80 // link-local
        || (first & 0xffc0) == 0xfec0 // site-local (deprecated)
        || (first == 0x2001 && seg[1] == 0x0db8) // documentation
        || (first == 0x2001 && seg[1] == 0x0000) // Teredo
        || (first == 0x0064 && seg[1] == 0xff9b && !is_public_v4(low_v4)) // NAT64
        || (first == 0x2002 && !is_public_v4(sixto4_v4)) // 6to4
        || ip.to_ipv4().is_some_and(|v4| !is_public_v4(v4)))
}

#[cfg(test)]
mod tests {

    #[test]
    fn credentials_stay_on_the_first_origin() {
        let first = Url::parse("https://old.test/wp-json/").unwrap().origin();
        assert!(same_origin(
            &first,
            &Url::parse("https://old.test/other?x=1").unwrap()
        ));
        assert!(
            !same_origin(&first, &Url::parse("http://old.test/").unwrap()),
            "https → http"
        );
        assert!(!same_origin(
            &first,
            &Url::parse("https://old.test:8443/").unwrap()
        ));
        assert!(!same_origin(
            &first,
            &Url::parse("https://evil.test/").unwrap()
        ));
    }

    use super::*;

    #[test]
    fn public_addresses() {
        for ip in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "2001:db8::1",
            "64:ff9b::a00:1",      // NAT64 → 10.0.0.1
            "64:ff9b::7f00:1",     // NAT64 → 127.0.0.1
            "2002:a00:1::1",       // 6to4 → 10.0.0.1
            "2002:a9fe:a9fe::1",   // 6to4 → 169.254.169.254 (cloud metadata)
            "2001:0:4136:e378::1", // Teredo
            "fec0::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn paths_after_uploads() {
        let p = |s: &str| after_uploads(Path::new(s)).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(
            p("wp-content/uploads/2024/03/a.jpg").as_deref(),
            Some("2024/03/a.jpg")
        );
        assert_eq!(p("uploads/2024/a.jpg").as_deref(), Some("2024/a.jpg"));
        assert_eq!(p("2024/03/a.jpg").as_deref(), Some("2024/03/a.jpg"));
        assert_eq!(p("uploads").as_deref(), None);
    }

    #[test]
    fn find_rejects_escapes() {
        let dir = std::env::temp_dir();
        assert!(find_in_dir(&dir, "../etc/passwd").is_none());
        assert!(find_in_dir(&dir, "/etc/passwd").is_none());
    }

    #[tokio::test]
    async fn fetch_refuses_private_hosts() {
        let local = FetchHosts::new(["127.0.0.1"]);
        let err = fetch("http://127.0.0.1:9/x.jpg", &local).await.unwrap_err();
        assert!(err.contains("private"), "{err}");
        let err = fetch("file:///etc/passwd", &local).await.unwrap_err();
        assert!(err.contains("http"), "{err}");
    }

    #[tokio::test]
    async fn fetch_refuses_hosts_off_the_allow_list() {
        let old = FetchHosts::new(["https://www.old.test", "cdn.old.test"]);
        assert!(old.allows("OLD.test") && old.allows("www.old.test") && old.allows("cdn.old.test"));
        assert!(!old.allows("evil.test") && !old.allows("old.test.evil.test"));
        // Refused before any DNS lookup: no network in this test.
        let err = fetch("https://evil.test/wp-content/uploads/a.jpg", &old)
            .await
            .unwrap_err();
        assert!(err.contains("evil.test isn't one of the hosts"), "{err}");
    }
}
