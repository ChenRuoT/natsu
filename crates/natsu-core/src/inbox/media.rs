//! Inbox attachment fetching, preserving the original host and redirect policy.
use std::io::Read;
use std::net::{SocketAddr, ToSocketAddrs};
use std::time::Duration;

use url::{Host, Url};

use super::avatar::{resolve_public_domain_addrs_with, PinnedResolver};

const MAX_PREVIEW_BYTES: u64 = 25 * 1024 * 1024;

const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REDIRECTS: usize = 5;
const MAX_URL_BYTES: usize = 8192;
const USER_AGENT: &str = "Natsu";

#[derive(Clone, Debug, PartialEq, Eq)]
struct MediaUrl {
    host: String,
    path: String,
    url: Url,
}

enum HopOutcome {
    Redirect(Option<String>),
    Body(Vec<u8>),
}

pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let initial = parse_allowed_media_url(url)?;
    let token = if github_auth_host(&initial.host) {
        github_auth_token()
    } else {
        None
    };
    fetch_with(initial.url.as_str(), token.as_deref(), fetch_hop)
}

fn fetch_with<F>(url: &str, token: Option<&str>, mut send_hop: F) -> Result<Vec<u8>, String>
where
    F: FnMut(&MediaUrl, Option<&str>) -> Result<HopOutcome, String>,
{
    let mut current = parse_allowed_media_url(url)?;

    for hop in 0..=MAX_REDIRECTS {
        if !is_allowed_media_target(&current) {
            return Err("That media host is not allowed".into());
        }
        let hop_token = token.filter(|_| github_auth_host(&current.host));
        match send_hop(&current, hop_token)? {
            HopOutcome::Redirect(location) => {
                if hop == MAX_REDIRECTS {
                    return Err("Too many media redirects".into());
                }
                let location = location
                    .as_deref()
                    .ok_or_else(|| "Media redirect is missing a Location header".to_string())?;
                current = redirect_target(&current.url, location)?;
            }
            HopOutcome::Body(bytes) => return Ok(bytes),
        }
    }
    Err("Too many media redirects".into())
}

fn fetch_hop(target: &MediaUrl, token: Option<&str>) -> Result<HopOutcome, String> {
    let addrs = resolve_media_addrs(target)?;
    let agent = ureq::AgentBuilder::new()
        .timeout(HTTP_TIMEOUT)
        .redirects(0)
        .resolver(PinnedResolver { addrs })
        .build();
    let mut request = agent
        .get(target.url.as_str())
        .set("Accept", "image/*,video/*,*/*;q=0.1")
        .set("User-Agent", USER_AGENT);
    if let Some(token) = token {
        request = request.set("Authorization", &format!("Bearer {token}"));
    }
    // ureq with redirects(0) returns 3xx as Ok, not Err(Status).
    let response = match request.call() {
        Ok(response) => response,
        Err(ureq::Error::Status(status, response)) if is_redirect(status) => response,
        Err(ureq::Error::Status(status, _)) => {
            return Err(format!("Media request failed ({status})"));
        }
        Err(_) => return Err("Could not fetch media".into()),
    };
    if is_redirect(response.status()) {
        return Ok(HopOutcome::Redirect(
            response.header("Location").map(str::to_string),
        ));
    }
    Ok(HopOutcome::Body(read_media_body(response)?))
}

fn resolve_media_addrs(target: &MediaUrl) -> Result<Vec<SocketAddr>, String> {
    resolve_media_addrs_with(target, |host, port| {
        (host, port)
            .to_socket_addrs()
            .map(Iterator::collect)
            .map_err(|_| "Could not fetch media".to_string())
    })
}

fn resolve_media_addrs_with<F>(target: &MediaUrl, lookup: F) -> Result<Vec<SocketAddr>, String>
where
    F: FnOnce(&str, u16) -> Result<Vec<SocketAddr>, String>,
{
    if !is_allowed_media_target(target) {
        return Err("That media host is not allowed".into());
    }
    let port = target
        .url
        .port_or_known_default()
        .filter(|&port| port == 443)
        .ok_or_else(|| "Media URL is invalid".to_string())?;
    let domain = match target.url.host() {
        Some(Host::Domain(domain)) => domain,
        _ => return Err("Media URL is invalid".to_string()),
    };
    resolve_public_domain_addrs_with(domain, port, lookup, "Media target is not a public address")
}

fn read_media_body(response: ureq::Response) -> Result<Vec<u8>, String> {
    let status = response.status();
    if !(200..300).contains(&status) {
        return Err(format!("Media request failed ({status})"));
    }
    if let Some(content_type) = response.header("Content-Type") {
        let mime = content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if mime.starts_with("text/html")
            || mime.starts_with("text/javascript")
            || mime == "application/javascript"
            || mime == "application/xhtml+xml"
        {
            return Err("That URL is not image or video media".into());
        }
    }
    if let Some(length) = response
        .header("Content-Length")
        .and_then(|value| value.parse::<u64>().ok())
    {
        if length > MAX_PREVIEW_BYTES {
            return Err(too_large());
        }
    }
    let mut reader = response.into_reader();
    let mut bytes = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|_| "Could not read media".to_string())?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > MAX_PREVIEW_BYTES as usize {
            return Err(too_large());
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    if bytes.is_empty() {
        return Err("Media response was empty".into());
    }
    Ok(bytes)
}

fn too_large() -> String {
    format!(
        "Media is too large to preview (maximum {} MB).",
        MAX_PREVIEW_BYTES / 1024 / 1024
    )
}

fn parse_allowed_media_url(raw: &str) -> Result<MediaUrl, String> {
    let parsed = parse_https_url(raw)?;
    if !is_allowed_media_target(&parsed) {
        return Err("That media host is not allowed".into());
    }
    Ok(parsed)
}

fn parse_https_url(raw: &str) -> Result<MediaUrl, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_URL_BYTES || raw.bytes().any(|b| b.is_ascii_control()) {
        return Err("Media URL is invalid".into());
    }
    let Some(rest) = raw
        .get(..8)
        .filter(|prefix| prefix.eq_ignore_ascii_case("https://"))
        .map(|_| &raw[8..])
    else {
        return Err("Only HTTPS media URLs are allowed".into());
    };
    if rest.is_empty()
        || rest.starts_with('/')
        || rest.starts_with('\\')
        || rest.split(['?', '#']).next().unwrap_or(rest).contains('\\')
    {
        return Err("Media URL is invalid".into());
    }
    let mut parsed = Url::parse(raw).map_err(|_| "Media URL is invalid".to_string())?;
    parsed.set_fragment(None);
    if parsed.scheme() != "https" {
        return Err("Only HTTPS media URLs are allowed".into());
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.as_str().len() > MAX_URL_BYTES
        || parsed.port_or_known_default() != Some(443)
    {
        return Err("Media URL is invalid".into());
    }
    let host = match parsed.host() {
        Some(Host::Domain(domain)) => domain.trim_end_matches('.').to_ascii_lowercase(),
        _ => return Err("Media URL is invalid".into()),
    };
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.parse::<std::net::IpAddr>().is_ok()
    {
        return Err("Media URL is invalid".into());
    }
    let path = parsed.path().to_string();
    if path_has_dotdot(&path) {
        return Err("Media URL is invalid".into());
    }
    Ok(MediaUrl {
        host,
        path,
        url: parsed,
    })
}

fn redirect_target(current: &Url, location: &str) -> Result<MediaUrl, String> {
    let location = location.trim();
    if location.is_empty() {
        return Err("Media redirect is missing a Location header".into());
    }
    if location.bytes().any(|b| b.is_ascii_control())
        || location
            .split(['?', '#'])
            .next()
            .unwrap_or(location)
            .contains('\\')
    {
        return Err("Media URL is invalid".into());
    }
    let joined = current
        .join(location)
        .map_err(|_| "Media URL is invalid".to_string())?;
    parse_allowed_media_url(joined.as_str())
}

fn is_allowed_media_target(url: &MediaUrl) -> bool {
    if is_github_site(&url.host) {
        return is_github_attachment_path(&url.path);
    }
    is_github_media_cdn(&url.host) || is_linear_uploads(&url.host) || is_github_asset_s3(&url.host)
}

fn is_github_attachment_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    if path.starts_with("/user-attachments/") {
        return true;
    }
    // /owner/repo/assets/<user-id>/<uuid>
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    parts.len() >= 4 && parts[2] == "assets" && parts[3].bytes().all(|byte| byte.is_ascii_digit())
}

fn is_github_site(host: &str) -> bool {
    host == "github.com" || host == "www.github.com"
}

fn is_github_media_cdn(host: &str) -> bool {
    host == "githubusercontent.com" || host.ends_with(".githubusercontent.com")
}

fn is_linear_uploads(host: &str) -> bool {
    host == "uploads.linear.app" || host.ends_with(".uploads.linear.app")
}

fn is_github_asset_s3(host: &str) -> bool {
    let s3 = host.ends_with(".s3.amazonaws.com")
        || (host.contains(".s3.") && host.ends_with(".amazonaws.com"));
    s3 && (host.starts_with("github-production-user-asset-")
        || host.starts_with("github-production-media.")
        || host.starts_with("github-production-media-"))
}

fn github_auth_host(host: &str) -> bool {
    // JWT-signed githubusercontent URLs reject an extra Authorization header.
    is_github_site(host)
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn path_has_dotdot(path: &str) -> bool {
    path.split('/').any(|segment| {
        let lower = segment.to_ascii_lowercase();
        lower == ".." || lower == "%2e%2e" || lower == "%2e." || lower == ".%2e"
    })
}

fn github_auth_token() -> Option<String> {
    let home = crate::accounts::home()?;
    super::run_gh(&home, &["auth", "token"], false).ok()
}

/// Decode bounded image bytes before handing them to the native image cache.
pub fn png(url: &str) -> Result<Vec<u8>, String> {
    let bytes = fetch(url)?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "Unsupported image".to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| "Unsupported image".to_string())?;
    // Keep document images clear at 2x display scale without retaining huge bitmaps.
    crate::project_appearance::png_bytes(image.thumbnail(2304, 1792).into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};
    use ureq::Resolver;

    #[test]
    fn github_and_linear_attachments_are_allowed() {
        assert!(parse_allowed_media_url(
            "https://github.com/user-attachments/assets/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
        )
        .is_ok());
        assert!(
            parse_allowed_media_url("https://user-images.githubusercontent.com/1/shot.png").is_ok()
        );
        assert!(parse_allowed_media_url("https://uploads.linear.app/org/uuid/file.png").is_ok());
        assert!(parse_allowed_media_url(
            "https://github-production-user-asset-6210df.s3.amazonaws.com/1/shot.png"
        )
        .is_ok());
        assert!(parse_allowed_media_url(
            "https://github.com/acme/web/assets/12/aaaaaaaa-bbbb-cccc"
        )
        .is_ok());

        // Signed query strings are preserved while fragments are stripped.
        let presigned = parse_allowed_media_url(
            "https://github-production-user-asset-6210df.s3.amazonaws.com/1/shot.png?X-Amz-Signature=abc123#preview",
        )
        .unwrap();
        assert_eq!(
            presigned.url.as_str(),
            "https://github-production-user-asset-6210df.s3.amazonaws.com/1/shot.png?X-Amz-Signature=abc123"
        );
        assert!(presigned.url.fragment().is_none());
    }

    #[test]
    fn github_pages_other_hosts_and_traversal_are_rejected() {
        assert!(parse_allowed_media_url("https://github.com/acme/web/issues/1").is_err());
        assert!(parse_allowed_media_url("https://github.com/acme/web/assets").is_err());
        assert!(parse_allowed_media_url("https://github.com/user-attachments/../login").is_err());
        assert!(
            parse_allowed_media_url("https://github.com/user-attachments/%2e%2e/login").is_err()
        );
        assert!(parse_allowed_media_url("http://github.com/user-attachments/assets/x").is_err());
        assert!(parse_allowed_media_url("https://evil.example/shot.png").is_err());
        assert!(parse_allowed_media_url(
            "https://github.com@evil.example/user-attachments/assets/x"
        )
        .is_err());
        assert!(parse_allowed_media_url("https://127.0.0.1/shot.png").is_err());
    }

    #[test]
    fn rejects_fragment_query_backslash_userinfo_port_and_ip_bypasses() {
        for url in [
            "https://127.0.0.1#.githubusercontent.com",
            "https://localhost?.uploads.linear.app",
            "https://169.254.169.254#.githubusercontent.com",
            "https://example.invalid#.githubusercontent.com",
            "https://127.0.0.1?.githubusercontent.com",
            "https://127.0.0.1\\.githubusercontent.com",
            "https://evil.example\\@user-images.githubusercontent.com/shot.png",
            "https://user-images.githubusercontent.com\\@127.0.0.1/shot.png",
            "https://user:pass@user-images.githubusercontent.com/1/shot.png",
            "https://user@user-images.githubusercontent.com/1/shot.png",
            "https://1.1.1.1/shot.png",
            "https://[::1]/shot.png",
            "https://[2606:4700:4700::1111]/shot.png",
            "https://localhost/shot.png",
            "https://api.localhost/shot.png",
            "https://printer.local/shot.png",
            "https://user-images.githubusercontent.com:8443/1/shot.png",
            "https://user-images.githubusercontent.com:80/1/shot.png",
        ] {
            assert!(
                parse_allowed_media_url(url).is_err(),
                "expected rejection for {url}"
            );
        }
    }

    #[test]
    fn png_rejects_ssrf_urls_before_network() {
        for url in [
            "https://127.0.0.1#.githubusercontent.com",
            "https://localhost?.uploads.linear.app",
            "https://169.254.169.254#.githubusercontent.com",
            "https://example.invalid#.githubusercontent.com",
        ] {
            assert!(png(url).is_err(), "expected png() rejection for {url}");
        }
    }

    #[test]
    fn resolved_dns_validation_rejects_empty_and_private_results() {
        let target =
            parse_allowed_media_url("https://user-images.githubusercontent.com/1/shot.png")
                .unwrap();

        assert!(resolve_media_addrs_with(&target, |_, _| Ok(vec![])).is_err());
        assert!(resolve_media_addrs_with(&target, |_, port| {
            Ok(vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)])
        })
        .is_err());
        assert!(resolve_media_addrs_with(&target, |_, port| {
            Ok(vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(185, 199, 108, 133)), port),
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)), port),
            ])
        })
        .is_err());
        assert!(resolve_media_addrs_with(&target, |_, port| {
            Ok(vec![SocketAddr::new(
                IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()),
                port,
            )])
        })
        .is_err());

        let expected = vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(185, 199, 108, 133)),
            443,
        )];
        let resolved =
            resolve_media_addrs_with(&target, |_, _| Ok(expected.clone())).expect("public addrs");
        assert_eq!(resolved, expected);

        let pinned = PinnedResolver {
            addrs: resolved.clone(),
        };
        assert_eq!(
            pinned
                .resolve("user-images.githubusercontent.com:443")
                .unwrap(),
            expected
        );
    }

    #[test]
    fn redirects_stay_on_allowed_hosts() {
        let base = Url::parse("https://github.com/user-attachments/assets/abcd").unwrap();
        let next = redirect_target(
            &base,
            "https://objects.githubusercontent.com/github-production-user-asset/1",
        )
        .unwrap();
        assert_eq!(next.host, "objects.githubusercontent.com");

        let relative = redirect_target(&base, "/user-attachments/assets/efgh").unwrap();
        assert_eq!(
            relative.url.as_str(),
            "https://github.com/user-attachments/assets/efgh"
        );

        assert!(redirect_target(&base, "https://evil.example/shot.png").is_err());
        assert!(redirect_target(&base, "http://objects.githubusercontent.com/x").is_err());
        assert!(redirect_target(&base, "/../login").is_err());
        assert!(redirect_target(&base, "https://127.0.0.1#.githubusercontent.com").is_err());
        assert!(redirect_target(&base, "https://localhost?.uploads.linear.app").is_err());
        assert!(redirect_target(&base, "//127.0.0.1/shot.png").is_err());
    }

    #[test]
    fn fetch_rejects_redirect_ssrf_bypass_and_scopes_auth_header() {
        let mut seen = Vec::new();
        let err = fetch_with(
            "https://user-images.githubusercontent.com/1/redirect.png",
            Some("gh-secret"),
            |target, token| {
                seen.push((target.url.as_str().to_string(), token.map(str::to_string)));
                Ok(HopOutcome::Redirect(Some(
                    "https://127.0.0.1#.githubusercontent.com".into(),
                )))
            },
        )
        .unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(
            seen,
            vec![(
                "https://user-images.githubusercontent.com/1/redirect.png".to_string(),
                None
            )]
        );

        // GitHub Bearer token is attached only on github.com hops, not after redirect to CDN.
        let mut hops = Vec::new();
        let body = fetch_with(
            "https://github.com/user-attachments/assets/abcd",
            Some("gh-secret"),
            |target, token| {
                hops.push((target.host.clone(), token.map(str::to_string)));
                if target.host == "github.com" {
                    Ok(HopOutcome::Redirect(Some(
                        "https://objects.githubusercontent.com/github-production-user-asset/1?X-Amz-Signature=ok"
                            .into(),
                    )))
                } else {
                    Ok(HopOutcome::Body(b"png-bytes".to_vec()))
                }
            },
        )
        .expect("allowed redirect should succeed");
        assert_eq!(body, b"png-bytes");
        assert_eq!(
            hops,
            vec![
                ("github.com".to_string(), Some("gh-secret".to_string())),
                ("objects.githubusercontent.com".to_string(), None),
            ]
        );
    }
}
