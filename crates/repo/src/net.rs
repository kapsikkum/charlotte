//! Injectable HTTPS transport: URL policy, bounded reads, manual redirects.
//!
//! [`Transport`] is the seam the rest of the client depends on, so tests use a
//! scripted transport and never touch the network. [`UreqTransport`] is the
//! production implementation (blocking, rustls, redirects disabled at the
//! agent level so this module can vet every hop itself).
//!
//! Policy enforced here, before any byte is trusted:
//! - `https` only. `http`, `file`, and every other scheme are refused, as are
//!   URLs with userinfo, fragments, whitespace, or a missing host.
//! - Redirects are followed manually (at most `max_redirects`), every hop is
//!   re-validated, and the target host must be on the caller's allowlist.
//!   Loops are detected by visited URL.
//! - Bodies are bounded by the caller. A `Content-Length` above the bound, or
//!   a body that grows past it, is [`NetError::BodyTooLarge`].

use std::fmt;
use std::io::Read;
use std::time::Duration;

/// One GET request handed to a [`Transport`].
#[derive(Debug, Clone)]
pub struct HttpRequest {
    /// Fully validated `https://` URL (the client checks before calling).
    pub url: String,
    /// Extra headers, e.g. `If-None-Match`.
    pub headers: Vec<(String, String)>,
    /// Overall timeout for this request.
    pub timeout: Duration,
    /// Hard cap on the response body size in bytes.
    pub max_body: u64,
}

/// One response. `body` is already bounded by the transport; the client
/// checks the length again so a sloppy transport cannot smuggle more in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Response headers as `(name, value)` pairs.
    pub headers: Vec<(String, String)>,
    /// Response body bytes.
    pub body: Vec<u8>,
    /// URL that produced this response (after redirects).
    pub url: String,
}

impl HttpResponse {
    /// First value of header `name`, case-insensitive.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Network failures, kept distinct so the UI can name the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// URL could not be parsed as `scheme://host[/…]`.
    InvalidUrl,
    /// Scheme is not `https`.
    SchemeNotAllowed,
    /// Host is not on the caller's allowlist.
    HostNotAllowed(String),
    /// Redirect status without a usable `Location`.
    BadRedirect,
    /// Redirect chain exceeded the hop limit.
    TooManyRedirects,
    /// Redirect chain revisits a URL.
    RedirectLoop,
    /// Body (or declared `Content-Length`) exceeds the caller's bound.
    BodyTooLarge,
    /// Unexpected HTTP status (message carries the code).
    HttpStatus(u16),
    /// Timed out.
    Timeout,
    /// Transport-level failure (DNS, TLS, connection reset, scripting).
    Transport(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl => f.write_str("invalid url"),
            Self::SchemeNotAllowed => f.write_str("only https:// urls are allowed"),
            Self::HostNotAllowed(host) => {
                write!(f, "host {host} is not on the repo/mirror allowlist")
            }
            Self::BadRedirect => f.write_str("redirect without a location"),
            Self::TooManyRedirects => f.write_str("too many redirects"),
            Self::RedirectLoop => f.write_str("redirect loop"),
            Self::BodyTooLarge => f.write_str("response body exceeds the size limit"),
            Self::HttpStatus(code) => write!(f, "unexpected http status {code}"),
            Self::Timeout => f.write_str("request timed out"),
            Self::Transport(detail) => write!(f, "request failed: {detail}"),
        }
    }
}

impl std::error::Error for NetError {}

/// Blocking GET transport. Implementations must honour `max_body`: read at
/// most that many bytes (plus the one extra byte used to detect overflow).
pub trait Transport {
    /// Perform one GET. Redirects must NOT be followed; return the 3xx
    /// response so the caller can vet the hop.
    fn get(&self, request: &HttpRequest) -> Result<HttpResponse, NetError>;
}

/// Validate an `https://` URL and return its lowercase host.
///
/// Rejects other schemes (`http:`, `file:`, …), userinfo (`user@host`),
/// fragments, whitespace/control characters, empty hosts, bad ports, and
/// non-DNS host characters. IPv6 literals are returned without brackets.
pub fn https_host(url: &str) -> Result<String, NetError> {
    let url = url.trim();
    if url.is_empty() || url.contains('#') || url.bytes().any(|byte| byte <= b' ' || byte == 0x7f) {
        return Err(NetError::InvalidUrl);
    }
    let (scheme, rest) = url.split_once("://").ok_or(NetError::InvalidUrl)?;
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(NetError::SchemeNotAllowed);
    }
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err(NetError::InvalidUrl);
    }
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        let (inside, tail) = bracketed.split_once(']').ok_or(NetError::InvalidUrl)?;
        check_port(tail)?;
        if inside.is_empty() {
            return Err(NetError::InvalidUrl);
        }
        inside.to_owned()
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        if let Some(port) = port {
            check_port(&format!(":{port}"))?;
        }
        if host.is_empty()
            || !host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
        {
            return Err(NetError::InvalidUrl);
        }
        host.to_owned()
    };
    Ok(host.to_ascii_lowercase())
}

fn check_port(tail: &str) -> Result<(), NetError> {
    if tail.is_empty() {
        return Ok(());
    }
    let port = tail.strip_prefix(':').ok_or(NetError::InvalidUrl)?;
    if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(NetError::InvalidUrl);
    }
    Ok(())
}

const REDIRECT_STATUSES: [u16; 5] = [301, 302, 303, 307, 308];

/// GET `url`, following redirects manually under the allowlist policy.
///
/// Every hop (including the first URL) must be `https` with a host in
/// `allowed_hosts`. `headers` are resent on each hop; they carry no secrets
/// (only validators such as `If-None-Match`). The final response is returned
/// whatever its status (except redirect statuses, handled above); callers map
/// 200/304/other to their own errors.
#[allow(clippy::too_many_arguments)]
pub fn fetch_get(
    transport: &dyn Transport,
    url: &str,
    headers: &[(String, String)],
    timeout: Duration,
    max_body: u64,
    allowed_hosts: &[String],
    max_redirects: u32,
) -> Result<HttpResponse, NetError> {
    let mut current = url.trim().to_owned();
    let mut visited: Vec<String> = Vec::new();
    let mut redirects = 0u32;
    loop {
        let host = https_host(&current)?;
        if !allowed_hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&host))
        {
            return Err(NetError::HostNotAllowed(host));
        }
        visited.push(current.clone());
        let request = HttpRequest {
            url: current.clone(),
            headers: headers.to_vec(),
            timeout,
            max_body,
        };
        let mut response = transport.get(&request)?;
        if let Some(declared) = response
            .header("content-length")
            .and_then(|value| value.trim().parse::<u64>().ok())
            && declared > max_body
        {
            return Err(NetError::BodyTooLarge);
        }
        if response.body.len() as u64 > max_body {
            return Err(NetError::BodyTooLarge);
        }
        if !REDIRECT_STATUSES.contains(&response.status) {
            response.url = current;
            return Ok(response);
        }
        redirects += 1;
        if redirects > max_redirects {
            return Err(NetError::TooManyRedirects);
        }
        let location = response
            .header("location")
            .ok_or(NetError::BadRedirect)?
            .trim()
            .to_owned();
        let next = resolve_redirect(&current, &location)?;
        if visited.iter().any(|seen| seen == &next) {
            return Err(NetError::RedirectLoop);
        }
        current = next;
    }
}

/// Resolve a `Location` against the current URL. Supports absolute URLs,
/// protocol-relative, absolute-path, and last-segment-relative references.
/// Scheme/host validation happens on the next loop iteration.
fn resolve_redirect(current: &str, location: &str) -> Result<String, NetError> {
    if location.is_empty() || location.bytes().any(|byte| byte <= b' ' || byte == 0x7f) {
        return Err(NetError::BadRedirect);
    }
    if location.contains("://") {
        return Ok(location.to_owned());
    }
    if let Some(rest) = location.strip_prefix("//") {
        return Ok(format!("https://{rest}"));
    }
    let (scheme, rest) = current.split_once("://").ok_or(NetError::BadRedirect)?;
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(authority_end);
    if let Some(absolute_path) = location.strip_prefix('/') {
        return Ok(format!("{scheme}://{authority}/{absolute_path}"));
    }
    let directory = match path.rfind('/') {
        Some(index) => &path[..=index],
        None => "/",
    };
    Ok(format!("{scheme}://{authority}{directory}{location}"))
}

/// Production [`Transport`] over blocking `ureq` + rustls.
///
/// No redirects are followed by the agent (`max_redirects(0)`), error
/// statuses are returned as responses, and the body is read through a
/// `take(max_body + 1)` reader so a hostile server cannot exhaust memory.
pub struct UreqTransport;

impl UreqTransport {
    /// Create the transport. Timeouts are taken per request.
    pub fn new() -> Self {
        Self
    }
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for UreqTransport {
    fn get(&self, request: &HttpRequest) -> Result<HttpResponse, NetError> {
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .tls_config(
                    ureq::tls::TlsConfig::builder()
                        .provider(ureq::tls::TlsProvider::Rustls)
                        .unversioned_rustls_crypto_provider(std::sync::Arc::new(
                            rustls::crypto::ring::default_provider(),
                        ))
                        .build(),
                )
                .timeout_global(Some(request.timeout))
                .max_redirects(0)
                .http_status_as_error(false)
                .build(),
        );
        let mut pending = agent.get(&request.url);
        for (name, value) in &request.headers {
            pending = pending.header(name.as_str(), value.as_str());
        }
        let mut response = pending.call().map_err(map_ureq_error)?;
        let headers: Vec<(String, String)> = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    value.to_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let mut body = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(request.max_body.saturating_add(1))
            .read_to_end(&mut body)
            .map_err(|err| NetError::Transport(err.to_string()))?;
        if body.len() as u64 > request.max_body {
            return Err(NetError::BodyTooLarge);
        }
        Ok(HttpResponse {
            status: response.status().as_u16(),
            headers,
            body,
            url: request.url.clone(),
        })
    }
}

fn map_ureq_error(error: ureq::Error) -> NetError {
    match error {
        ureq::Error::Timeout(_) => NetError::Timeout,
        other => NetError::Transport(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_extraction_rules() {
        assert_eq!(
            https_host("https://Modules.Example.com:8443/a/b?x=1").unwrap(),
            "modules.example.com"
        );
        assert_eq!(
            https_host("https://[2001:DB8::1]/x").unwrap(),
            "2001:db8::1"
        );
        for (url, expected) in [
            ("http://example.com/", NetError::SchemeNotAllowed),
            ("file:///tmp/index.json", NetError::SchemeNotAllowed),
            ("ftp://example.com/", NetError::SchemeNotAllowed),
            ("https://user@example.com/", NetError::InvalidUrl),
            ("https:///path", NetError::InvalidUrl),
            ("https://example.com/#frag", NetError::InvalidUrl),
            ("example.com/", NetError::InvalidUrl),
            ("https://exa mple.com/", NetError::InvalidUrl),
        ] {
            assert_eq!(https_host(url).unwrap_err(), expected, "{url}");
        }
    }

    #[test]
    fn relative_redirects_resolve() {
        let current = "https://example.com/repos/main/index.json";
        assert_eq!(
            resolve_redirect(current, "/other/index.json").unwrap(),
            "https://example.com/other/index.json"
        );
        assert_eq!(
            resolve_redirect(current, "v2/index.json").unwrap(),
            "https://example.com/repos/main/v2/index.json"
        );
        assert_eq!(
            resolve_redirect(current, "//cdn.example.com/a").unwrap(),
            "https://cdn.example.com/a"
        );
        assert_eq!(
            resolve_redirect(current, "http://example.com/x").unwrap(),
            "http://example.com/x"
        );
    }
}
