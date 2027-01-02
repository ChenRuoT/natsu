//! Small public provider avatars. No provider credentials leave their adapter.
use std::{
    io::{self, Cursor, Read},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs},
    time::Duration,
};

use url::{Host, Url};

const HTTP_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_AVATAR_BYTES: usize = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const MAX_URL_BYTES: usize = 8192;
const USER_AGENT: &str = "Natsu";

pub(super) struct PinnedResolver {
    pub(super) addrs: Vec<SocketAddr>,
}

impl ureq::Resolver for PinnedResolver {
    fn resolve(&self, _netloc: &str) -> io::Result<Vec<SocketAddr>> {
        Ok(self.addrs.clone())
    }
}

enum HopOutcome {
    Redirect(Option<String>),
    Body(Vec<u8>),
}

pub fn png(url: &str) -> Result<Vec<u8>, String> {
    let bytes = fetch_avatar_bytes(url)?;
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "Invalid avatar".to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| "Invalid avatar".to_string())?
        .thumbnail(64, 64)
        .into_rgba8();
    crate::project_appearance::png_bytes(image)
}

fn fetch_avatar_bytes(url: &str) -> Result<Vec<u8>, String> {
    fetch_avatar_bytes_with(url, fetch_hop)
}

fn fetch_avatar_bytes_with<F>(url: &str, mut send_hop: F) -> Result<Vec<u8>, String>
where
    F: FnMut(&Url) -> Result<HopOutcome, String>,
{
    let mut current = parse_avatar_url(url)?;

    for hop in 0..=MAX_REDIRECTS {
        match send_hop(&current)? {
            HopOutcome::Redirect(location) => {
                if hop == MAX_REDIRECTS {
                    return Err("Too many avatar redirects".into());
                }
                let location = location
                    .as_deref()
                    .ok_or_else(|| "Avatar redirect is missing a Location header".to_string())?;
                current = resolve_redirect_url(&current, location)?;
            }
            HopOutcome::Body(bytes) => return Ok(bytes),
        }
    }

    Err("Too many avatar redirects".into())
}

fn fetch_hop(url: &Url) -> Result<HopOutcome, String> {
    let addrs = resolve_public_addrs(url)?;
    let agent = ureq::AgentBuilder::new()
        .timeout(HTTP_TIMEOUT)
        .redirects(0)
        .resolver(PinnedResolver { addrs })
        .build();

    // ureq with redirects(0) returns 3xx as Ok, not Err(Status).
    let response = match agent.get(url.as_str()).set("User-Agent", USER_AGENT).call() {
        Ok(response) => response,
        Err(ureq::Error::Status(status, response)) if is_redirect(status) => response,
        Err(_) => return Err("Avatar unavailable".into()),
    };

    if is_redirect(response.status()) {
        return Ok(HopOutcome::Redirect(
            response.header("Location").map(str::to_string),
        ));
    }

    if !(200..300).contains(&response.status()) {
        return Err("Avatar unavailable".into());
    }

    if let Some(length) = response
        .header("Content-Length")
        .and_then(|value| value.parse::<usize>().ok())
    {
        if length > MAX_AVATAR_BYTES {
            return Err("Avatar is too large".into());
        }
    }

    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_AVATAR_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Avatar unavailable".to_string())?;
    if bytes.len() > MAX_AVATAR_BYTES {
        return Err("Avatar is too large".into());
    }

    Ok(HopOutcome::Body(bytes))
}

fn parse_avatar_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_BYTES {
        return Err("Invalid avatar URL".into());
    }
    let Some(rest) = trimmed
        .get(..8)
        .filter(|prefix| prefix.eq_ignore_ascii_case("https://"))
        .map(|_| &trimmed[8..])
    else {
        return Err("Invalid avatar URL".into());
    };
    if rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\') {
        return Err("Invalid avatar URL".into());
    }
    let parsed = Url::parse(trimmed).map_err(|_| "Invalid avatar URL".to_string())?;
    validate_avatar_url(&parsed)?;
    Ok(parsed)
}

fn validate_avatar_url(url: &Url) -> Result<(), String> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > MAX_URL_BYTES
    {
        return Err("Invalid avatar URL".into());
    }
    match url.host().ok_or_else(|| "Invalid avatar URL".to_string())? {
        Host::Ipv4(ip) => public_ip_result(IpAddr::V4(ip)),
        Host::Ipv6(ip) => public_ip_result(IpAddr::V6(ip)),
        Host::Domain(domain) => {
            let host = domain.trim_end_matches('.').to_ascii_lowercase();
            if host.is_empty()
                || host == "localhost"
                || host.ends_with(".localhost")
                || host.ends_with(".local")
            {
                return Err("Invalid avatar URL".into());
            }
            Ok(())
        }
    }
}

fn resolve_redirect_url(current: &Url, location: &str) -> Result<Url, String> {
    let location = location.trim();
    if location.is_empty() {
        return Err("Avatar redirect is missing a Location header".into());
    }
    let joined = current
        .join(location)
        .map_err(|_| "Invalid avatar redirect".to_string())?;
    parse_avatar_url(joined.as_str())
}

fn resolve_public_addrs(url: &Url) -> Result<Vec<SocketAddr>, String> {
    resolve_public_addrs_with(url, |host, port| {
        (host, port)
            .to_socket_addrs()
            .map(Iterator::collect)
            .map_err(|_| "Avatar unavailable".to_string())
    })
}

fn resolve_public_addrs_with<F>(url: &Url, lookup: F) -> Result<Vec<SocketAddr>, String>
where
    F: FnOnce(&str, u16) -> Result<Vec<SocketAddr>, String>,
{
    validate_avatar_url(url)?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "Invalid avatar URL".to_string())?;
    match url.host().ok_or_else(|| "Invalid avatar URL".to_string())? {
        Host::Ipv4(ip) => {
            public_ip_result(IpAddr::V4(ip))?;
            Ok(vec![SocketAddr::new(IpAddr::V4(ip), port)])
        }
        Host::Ipv6(ip) => {
            public_ip_result(IpAddr::V6(ip))?;
            Ok(vec![SocketAddr::new(IpAddr::V6(ip), port)])
        }
        Host::Domain(domain) => resolve_public_domain_addrs_with(
            domain,
            port,
            lookup,
            "Avatar target is not a public address",
        ),
    }
}

pub(super) fn resolve_public_domain_addrs_with<F>(
    host: &str,
    port: u16,
    lookup: F,
    non_public_err: &str,
) -> Result<Vec<SocketAddr>, String>
where
    F: FnOnce(&str, u16) -> Result<Vec<SocketAddr>, String>,
{
    let normalized = host.trim_end_matches('.').to_ascii_lowercase();
    let addrs = lookup(normalized.as_str(), port)?;
    validate_resolved_addrs(addrs, non_public_err)
}

fn validate_resolved_addrs(
    addrs: Vec<SocketAddr>,
    non_public_err: &str,
) -> Result<Vec<SocketAddr>, String> {
    if addrs.is_empty() || addrs.iter().any(|addr| !is_public_ip(addr.ip())) {
        return Err(non_public_err.into());
    }
    Ok(addrs)
}

fn public_ip_result(ip: IpAddr) -> Result<(), String> {
    if is_public_ip(ip) {
        Ok(())
    } else {
        Err("Avatar target is not a public address".into())
    }
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_ipv4(ip),
        IpAddr::V6(ip) => is_public_ipv6(ip),
    }
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2)
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224)
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(ipv4) = ip.to_ipv4() {
        return is_public_ipv4(ipv4);
    }
    let segments = ip.segments();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || segments[0] & 0xfe00 == 0xfc00
        || segments[0] & 0xffc0 == 0xfe80
        || segments[0] & 0xffc0 == 0xfec0
        || (segments[0] == 0x2001 && segments[1] == 0x0db8)
        || (segments[0] == 0x0064 && segments[1] == 0xff9b))
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ureq::Resolver;

    #[test]
    fn accepts_public_https_avatar_urls() {
        assert!(parse_avatar_url("https://avatars.githubusercontent.com/u/1?v=4").is_ok());
        assert!(parse_avatar_url("https://secure.gravatar.com/avatar/abc123").is_ok());
        assert!(
            parse_avatar_url("https://gitlab.com/uploads/-/system/user/avatar/1/a.png").is_ok()
        );
        assert!(parse_avatar_url("https://1.1.1.1/avatar.png").is_ok());
        assert!(parse_avatar_url("https://[2606:4700:4700::1111]/avatar.png").is_ok());
    }

    #[test]
    fn rejects_plaintext_non_https_and_malformed_urls() {
        assert!(parse_avatar_url("").is_err());
        assert!(parse_avatar_url("   ").is_err());
        assert!(parse_avatar_url("http://avatars.githubusercontent.com/u/1").is_err());
        assert!(parse_avatar_url("http://127.0.0.1/avatar.png").is_err());
        assert!(parse_avatar_url("file:///etc/passwd").is_err());
        assert!(parse_avatar_url("ftp://example.com/avatar.png").is_err());
        assert!(parse_avatar_url("https:///avatar.png").is_err());
        assert!(parse_avatar_url("https://./avatar.png").is_err());

        let oversized = format!("https://example.com/{}", "a".repeat(MAX_URL_BYTES));
        assert!(parse_avatar_url(&oversized).is_err());
    }

    #[test]
    fn rejects_credentials_and_local_domains() {
        assert!(parse_avatar_url("https://user@example.com/avatar.png").is_err());
        assert!(parse_avatar_url("https://user:pass@example.com/avatar.png").is_err());
        assert!(parse_avatar_url("https://:pass@example.com/avatar.png").is_err());
        assert!(parse_avatar_url("https://localhost/avatar.png").is_err());
        assert!(parse_avatar_url("https://LOCALHOST./avatar.png").is_err());
        assert!(parse_avatar_url("https://api.localhost/avatar.png").is_err());
        assert!(parse_avatar_url("https://api.localhost./avatar.png").is_err());
        assert!(parse_avatar_url("https://printer.local/avatar.png").is_err());
        assert!(parse_avatar_url("https://printer.LOCAL./avatar.png").is_err());
    }

    #[test]
    fn rejects_private_loopback_and_metadata_ip_literals() {
        for url in [
            "https://127.0.0.1/avatar.png",
            "https://127.0.0.2/avatar.png",
            "https://0.0.0.0/avatar.png",
            "https://10.0.0.1/avatar.png",
            "https://172.16.0.1/avatar.png",
            "https://172.31.255.254/avatar.png",
            "https://192.168.1.1/avatar.png",
            "https://100.64.0.1/avatar.png",
            "https://169.254.169.254/latest/meta-data/",
            "https://224.0.0.1/avatar.png",
            "https://[::1]/avatar.png",
            "https://[::]/avatar.png",
            "https://[fc00::1]/avatar.png",
            "https://[fd12:3456::1]/avatar.png",
            "https://[fe80::1]/avatar.png",
            "https://[::ffff:127.0.0.1]/avatar.png",
            "https://[::ffff:10.0.0.1]/avatar.png",
            "https://[::ffff:169.254.169.254]/latest/meta-data/",
            "https://[64:ff9b::127.0.0.1]/avatar.png",
        ] {
            assert!(
                parse_avatar_url(url).is_err(),
                "expected rejection for {url}"
            );
        }
    }

    #[test]
    fn png_rejects_unsafe_urls_before_network() {
        for url in [
            "http://avatars.githubusercontent.com/u/1",
            "https://user:pass@avatars.githubusercontent.com/u/1",
            "https://localhost/avatar.png",
            "https://127.0.0.1/avatar.png",
            "https://10.0.0.1/avatar.png",
            "https://169.254.169.254/latest/meta-data/",
            "https://[::1]/avatar.png",
            "https://[::ffff:127.0.0.1]/avatar.png",
        ] {
            assert!(png(url).is_err(), "expected png() rejection for {url}");
        }
    }

    #[test]
    fn resolved_dns_validation_rejects_empty_and_private_results() {
        let url = parse_avatar_url("https://avatars.example.com/a.png").unwrap();

        assert!(resolve_public_addrs_with(&url, |_, _| Ok(vec![])).is_err());
        assert!(resolve_public_addrs_with(&url, |_, port| {
            Ok(vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)])
        })
        .is_err());
        assert!(resolve_public_addrs_with(&url, |_, port| {
            Ok(vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), port),
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)), port),
            ])
        })
        .is_err());
        assert!(resolve_public_addrs_with(&url, |_, port| {
            Ok(vec![SocketAddr::new(
                IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()),
                port,
            )])
        })
        .is_err());

        let expected = vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
            443,
        )];
        let resolved =
            resolve_public_addrs_with(&url, |_, _| Ok(expected.clone())).expect("public addrs");
        assert_eq!(resolved, expected);

        let pinned = PinnedResolver {
            addrs: resolved.clone(),
        };
        assert_eq!(pinned.resolve("avatars.example.com:443").unwrap(), expected);
    }

    #[test]
    fn redirects_reject_plaintext_private_and_excessive_hops() {
        // Redirect to plaintext HTTP is rejected.
        let err = fetch_avatar_bytes_with("https://avatars.example.com/start.png", |_| {
            Ok(HopOutcome::Redirect(Some(
                "http://avatars.example.com/final.png".into(),
            )))
        })
        .unwrap_err();
        assert_eq!(err, "Invalid avatar URL");

        // Redirect to private/loopback/metadata targets is rejected.
        for target in [
            "https://localhost/secret.png",
            "https://127.0.0.1/secret.png",
            "https://10.0.0.5/secret.png",
            "https://169.254.169.254/latest/meta-data/",
            "https://[::1]/secret.png",
            "https://[::ffff:127.0.0.1]/secret.png",
            "https://user:pass@avatars.example.com/secret.png",
        ] {
            assert!(
                fetch_avatar_bytes_with("https://avatars.example.com/start.png", |_| {
                    Ok(HopOutcome::Redirect(Some(target.into())))
                })
                .is_err(),
                "expected redirect rejection for {target}"
            );
        }

        // Missing Location header is rejected.
        assert!(
            fetch_avatar_bytes_with("https://avatars.example.com/start.png", |_| {
                Ok(HopOutcome::Redirect(None))
            })
            .is_err()
        );

        // Relative and public HTTPS redirects succeed up to MAX_REDIRECTS (5) hops.
        let mut hops = 0usize;
        let mut seen = Vec::new();
        let body = fetch_avatar_bytes_with("https://avatars.example.com/0.png", |url| {
            seen.push(url.as_str().to_string());
            hops += 1;
            if hops <= MAX_REDIRECTS {
                Ok(HopOutcome::Redirect(Some(format!("/{hops}.png"))))
            } else {
                Ok(HopOutcome::Body(b"ok".to_vec()))
            }
        })
        .expect("5 redirects should succeed");
        assert_eq!(body, b"ok");
        assert_eq!(seen.len(), MAX_REDIRECTS + 1);
        assert_eq!(seen.last().unwrap(), "https://avatars.example.com/5.png");

        // Exceeding MAX_REDIRECTS is rejected.
        let err = fetch_avatar_bytes_with("https://avatars.example.com/0.png", |_| {
            Ok(HopOutcome::Redirect(Some("/next.png".into())))
        })
        .unwrap_err();
        assert_eq!(err, "Too many avatar redirects");
    }
}
