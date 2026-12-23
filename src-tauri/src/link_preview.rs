use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

use base64::Engine;
use serde::Serialize;
use url::{Host, Url};

const HTTP_TIMEOUT: Duration = Duration::from_secs(7);
const MAX_REDIRECTS: usize = 5;
const MAX_PAGE_BYTES: usize = 512 * 1024;
const MAX_ICON_BYTES: usize = 256 * 1024;
const USER_AGENT: &str = "Mozilla/5.0 (compatible; Natsu-LinkPreview/1.0)";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkPreviewMetadata {
    title: Option<String>,
    favicon_data_url: Option<String>,
}

struct FetchedResource {
    final_url: Url,
    content_type: Option<String>,
    bytes: Vec<u8>,
}

/// Fetch metadata in the native host so the webview's deliberately narrow CSP
/// can remain intact. Every hop is checked before a request is made.
#[tauri::command]
pub async fn fetch_link_preview(url: String) -> Result<LinkPreviewMetadata, String> {
    tauri::async_runtime::spawn_blocking(move || fetch_link_preview_sync(&url))
        .await
        .map_err(|error| error.to_string())?
}

fn fetch_link_preview_sync(raw: &str) -> Result<LinkPreviewMetadata, String> {
    let url = parse_public_url(raw)?;
    let page = fetch_resource(url, "text/html,application/xhtml+xml;q=0.9", MAX_PAGE_BYTES)?;
    if !is_html(&page.content_type) {
        return Ok(LinkPreviewMetadata {
            title: None,
            favicon_data_url: None,
        });
    }

    let html = String::from_utf8_lossy(&page.bytes);
    let title = document_title(&html);
    let default_icon = page
        .final_url
        .join("/favicon.ico")
        .map_err(|_| "Could not resolve this site's icon".to_string())?;
    let linked_icon = document_icon_href(&html)
        .and_then(|href| page.final_url.join(&href).ok())
        .filter(is_http_url);

    let favicon_data_url = linked_icon
        .and_then(fetch_icon_data_url)
        .or_else(|| fetch_icon_data_url(default_icon));

    Ok(LinkPreviewMetadata {
        title,
        favicon_data_url,
    })
}

fn fetch_icon_data_url(url: Url) -> Option<String> {
    let icon = fetch_resource(url, "image/*,*/*;q=0.1", MAX_ICON_BYTES).ok()?;
    let mime = image_mime(icon.content_type.as_deref(), &icon.bytes)?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(icon.bytes);
    Some(format!("data:{mime};base64,{encoded}"))
}

struct PinnedResolver {
    expected_netloc: String,
    addresses: Vec<SocketAddr>,
}

impl ureq::Resolver for PinnedResolver {
    fn resolve(&self, netloc: &str) -> io::Result<Vec<SocketAddr>> {
        if netloc.eq_ignore_ascii_case(&self.expected_netloc) {
            Ok(self.addresses.clone())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("Unexpected link preview target: {netloc}"),
            ))
        }
    }
}

fn expected_netloc(url: &Url) -> Result<String, String> {
    let host = url
        .host_str()
        .ok_or_else(|| "Link preview target is invalid".to_string())?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "Link preview target has no port".to_string())?;
    Ok(format!("{host}:{port}"))
}

fn build_pinned_agent(url: &Url, addresses: Vec<SocketAddr>) -> Result<ureq::Agent, String> {
    let resolver = PinnedResolver {
        expected_netloc: expected_netloc(url)?,
        addresses,
    };
    Ok(ureq::AgentBuilder::new()
        .timeout(HTTP_TIMEOUT)
        .redirects(0)
        .resolver(resolver)
        .build())
}

fn fetch_resource(mut url: Url, accept: &str, max_bytes: usize) -> Result<FetchedResource, String> {
    for _ in 0..=MAX_REDIRECTS {
        let addresses = validate_public_target(&url)?;
        let agent = build_pinned_agent(&url, addresses)?;
        let response = match agent
            .get(url.as_str())
            .set("Accept", accept)
            .set("User-Agent", USER_AGENT)
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(status, response)) if is_redirect(status) => response,
            Err(ureq::Error::Status(status, _)) => {
                return Err(format!("Link preview request failed ({status})"));
            }
            Err(_) => return Err("Could not load link preview".into()),
        };

        if is_redirect(response.status()) {
            let location = response
                .header("Location")
                .ok_or_else(|| "Link preview redirect has no destination".to_string())?;
            url = url
                .join(location)
                .map_err(|_| "Link preview redirect is invalid".to_string())?;
            if !is_http_url(&url) {
                return Err("Link preview redirect is not HTTP".into());
            }
            continue;
        }

        if !(200..300).contains(&response.status()) {
            return Err(format!(
                "Link preview request failed ({})",
                response.status()
            ));
        }
        if let Some(length) = response
            .header("Content-Length")
            .and_then(|value| value.parse::<usize>().ok())
        {
            if length > max_bytes {
                return Err("Link preview response is too large".into());
            }
        }
        let content_type = response.header("Content-Type").map(str::to_string);
        let mut reader = response.into_reader().take(max_bytes as u64 + 1);
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .map_err(|_| "Could not read link preview".to_string())?;
        if bytes.len() > max_bytes {
            return Err("Link preview response is too large".into());
        }
        return Ok(FetchedResource {
            final_url: url,
            content_type,
            bytes,
        });
    }

    Err("Too many link preview redirects".into())
}

fn parse_public_url(raw: &str) -> Result<Url, String> {
    let value = raw.trim();
    if value.is_empty() || value.len() > 8192 {
        return Err("Link preview URL is invalid".into());
    }
    let url = Url::parse(value).map_err(|_| "Link preview URL is invalid".to_string())?;
    if !is_http_url(&url) || !url.username().is_empty() || url.password().is_some() {
        return Err("Link preview URL is invalid".into());
    }
    match url
        .host()
        .ok_or_else(|| "Link preview URL is invalid".to_string())?
    {
        Host::Ipv4(ip) => public_ip_result(IpAddr::V4(ip))?,
        Host::Ipv6(ip) => public_ip_result(IpAddr::V6(ip))?,
        Host::Domain(host) if is_local_domain(host) => {
            return Err("Local addresses cannot be previewed".into());
        }
        Host::Domain(_) => {}
    }
    Ok(url)
}

fn is_http_url(url: &Url) -> bool {
    url.scheme() == "https" || url.scheme() == "http"
}

fn is_local_domain(host: &str) -> bool {
    let normalized = host.trim_end_matches('.').to_ascii_lowercase();
    normalized == "localhost"
        || normalized.ends_with(".localhost")
        || normalized.ends_with(".local")
}

fn validate_public_target(url: &Url) -> Result<Vec<SocketAddr>, String> {
    if !is_http_url(url) || !url.username().is_empty() || url.password().is_some() {
        return Err("Link preview target is invalid".into());
    }
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "Link preview target has no port".to_string())?;
    let host = match url
        .host()
        .ok_or_else(|| "Link preview target is invalid".to_string())?
    {
        Host::Ipv4(ip) => {
            let ip = IpAddr::V4(ip);
            public_ip_result(ip)?;
            return Ok(vec![SocketAddr::new(ip, port)]);
        }
        Host::Ipv6(ip) => {
            let ip = IpAddr::V6(ip);
            public_ip_result(ip)?;
            return Ok(vec![SocketAddr::new(ip, port)]);
        }
        Host::Domain(host) => host.trim_end_matches('.').to_ascii_lowercase(),
    };
    if is_local_domain(&host) {
        return Err("Local addresses cannot be previewed".into());
    }

    let addresses: Vec<SocketAddr> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|_| "Could not resolve link preview host".to_string())?
        .collect();
    if addresses.is_empty() || addresses.iter().any(|address| !is_public_ip(address.ip())) {
        return Err("Private addresses cannot be previewed".into());
    }
    Ok(addresses)
}

fn public_ip_result(ip: IpAddr) -> Result<(), String> {
    if is_public_ip(ip) {
        Ok(())
    } else {
        Err("Private addresses cannot be previewed".into())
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
    if let Some(ipv4) = ip.to_ipv4_mapped() {
        return is_public_ipv4(ipv4);
    }
    let segments = ip.segments();
    // Only IANA Global Unicast (2000::/3) is eligible. This rejects
    // unspecified (::), loopback (::1), IPv4-compatible (::/96),
    // IPv4-translated (::ffff:0:0:0/96), NAT64 (64:ff9b::/96, 64:ff9b:1::/48),
    // discard-only (100::/64), unique local (fc00::/7), link-local (fe80::/10),
    // site-local (fec0::/10), multicast (ff00::/8), and unassigned ranges.
    if segments[0] & 0xe000 != 0x2000 {
        return false;
    }
    let is_teredo = segments[0] == 0x2001 && segments[1] == 0x0000;
    let is_benchmarking = segments[0] == 0x2001 && segments[1] == 0x0002 && segments[2] == 0x0000;
    let is_orchid = segments[0] == 0x2001
        && ((segments[1] & 0xfff0) == 0x0010 || (segments[1] & 0xfff0) == 0x0020);
    let is_documentation = (segments[0] == 0x2001 && segments[1] == 0x0db8)
        || (segments[0] == 0x3fff && (segments[1] & 0xf000) == 0x0000);
    let is_6to4 = segments[0] == 0x2002;

    !(is_teredo || is_benchmarking || is_orchid || is_documentation || is_6to4)
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn is_html(content_type: &Option<String>) -> bool {
    content_type.as_deref().is_none_or(|value| {
        let mime = value.split(';').next().unwrap_or("").trim();
        mime.eq_ignore_ascii_case("text/html") || mime.eq_ignore_ascii_case("application/xhtml+xml")
    })
}

fn image_mime(content_type: Option<&str>, bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(&[0, 0, 1, 0]) {
        return Some("image/x-icon");
    }
    match content_type
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("image/vnd.microsoft.icon") | Some("image/x-icon") => Some("image/x-icon"),
        _ => None,
    }
}

fn document_title(html: &str) -> Option<String> {
    for key in ["og:title", "twitter:title"] {
        for tag in opening_tags(html, "meta") {
            let marker = attribute(tag, "property").or_else(|| attribute(tag, "name"));
            if marker
                .as_deref()
                .is_some_and(|value| value.eq_ignore_ascii_case(key))
            {
                if let Some(value) = attribute(tag, "content").and_then(clean_text) {
                    return Some(value);
                }
            }
        }
    }

    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let opening_end = tag_end(html, start)?;
    let close = lower[opening_end + 1..].find("</title>")? + opening_end + 1;
    clean_text(html[opening_end + 1..close].to_string())
}

fn document_icon_href(html: &str) -> Option<String> {
    opening_tags(html, "link").into_iter().find_map(|tag| {
        let rel = attribute(tag, "rel")?;
        if !rel
            .split_ascii_whitespace()
            .any(|part| part.eq_ignore_ascii_case("icon"))
        {
            return None;
        }
        attribute(tag, "href").filter(|href| !href.trim().is_empty())
    })
}

fn opening_tags<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    let lower = html.to_ascii_lowercase();
    let needle = format!("<{name}");
    let mut tags = Vec::new();
    let mut offset = 0;
    while let Some(relative) = lower[offset..].find(&needle) {
        let start = offset + relative;
        let after = start + needle.len();
        let boundary = lower.as_bytes().get(after).copied();
        if boundary.is_some_and(|byte| byte.is_ascii_whitespace() || byte == b'/' || byte == b'>') {
            if let Some(end) = tag_end(html, start) {
                tags.push(&html[start..=end]);
                offset = end + 1;
                continue;
            }
        }
        offset = after;
    }
    tags
}

fn tag_end(html: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (relative, byte) in html.as_bytes()[start..].iter().copied().enumerate() {
        match (quote, byte) {
            (Some(expected), value) if value == expected => quote = None,
            (None, b'\'' | b'"') => quote = Some(byte),
            (None, b'>') => return Some(start + relative),
            _ => {}
        }
    }
    None
}

fn attribute(tag: &str, wanted: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut cursor = 1;
    while cursor < bytes.len() && is_attribute_name_byte(bytes[cursor]) {
        cursor += 1;
    }
    while cursor < bytes.len() {
        while cursor < bytes.len() && (bytes[cursor].is_ascii_whitespace() || bytes[cursor] == b'/')
        {
            cursor += 1;
        }
        let name_start = cursor;
        while cursor < bytes.len() && is_attribute_name_byte(bytes[cursor]) {
            cursor += 1;
        }
        if cursor == name_start {
            cursor += 1;
            continue;
        }
        let name = &tag[name_start..cursor];
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'=') {
            continue;
        }
        cursor += 1;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        let (value_start, value_end) = match bytes.get(cursor).copied() {
            Some(quote @ (b'\'' | b'"')) => {
                cursor += 1;
                let start = cursor;
                while cursor < bytes.len() && bytes[cursor] != quote {
                    cursor += 1;
                }
                (start, cursor)
            }
            Some(_) => {
                let start = cursor;
                while cursor < bytes.len()
                    && !bytes[cursor].is_ascii_whitespace()
                    && bytes[cursor] != b'>'
                {
                    cursor += 1;
                }
                (start, cursor)
            }
            None => return None,
        };
        if name.eq_ignore_ascii_case(wanted) {
            return Some(decode_entities(&tag[value_start..value_end]));
        }
        cursor = cursor.saturating_add(1);
    }
    None
}

fn is_attribute_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':')
}

fn clean_text(value: String) -> Option<String> {
    let mut without_tags = String::with_capacity(value.len());
    let mut in_tag = false;
    for character in value.chars() {
        match character {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => without_tags.push(character),
            _ => {}
        }
    }
    let decoded = decode_entities(&without_tags);
    let collapsed = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(collapsed.chars().take(240).collect())
}

fn decode_entities(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(index) = rest.find('&') {
        result.push_str(&rest[..index]);
        let entity_start = &rest[index + 1..];
        let Some(end) = entity_start.find(';').filter(|end| *end <= 12) else {
            result.push('&');
            rest = entity_start;
            continue;
        };
        let entity = &entity_start[..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some(' '),
            value if value.starts_with("#x") || value.starts_with("#X") => {
                u32::from_str_radix(&value[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            value if value.starts_with('#') => value[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        if let Some(character) = decoded {
            result.push(character);
        } else {
            result.push('&');
            result.push_str(entity);
            result.push(';');
        }
        rest = &entity_start[end + 1..];
    }
    result.push_str(rest);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_social_title_and_icon_attributes_in_any_order() {
        let html = r#"
          <html><head>
            <title>Fallback &amp; title</title>
            <meta content="A nicer &quot;title&quot;" property="og:title">
            <link href="/assets/icon.png" sizes="32x32" rel="shortcut icon">
          </head></html>
        "#;
        assert_eq!(document_title(html).as_deref(), Some("A nicer \"title\""));
        assert_eq!(
            document_icon_href(html).as_deref(),
            Some("/assets/icon.png")
        );
    }

    #[test]
    fn falls_back_to_the_document_title() {
        let html = "<TITLE>  Example <b>docs</b> &amp; API  </TITLE>";
        assert_eq!(document_title(html).as_deref(), Some("Example docs & API"));
    }

    #[test]
    fn rejects_local_and_special_networks() {
        for address in [
            "127.0.0.1",
            "10.0.0.1",
            "169.254.1.1",
            "172.20.1.1",
            "192.168.1.1",
            "100.64.0.1",
            "192.0.2.1",
            "::1",
            "::127.0.0.1",
            "::ffff:127.0.0.1",
            "::ffff:0:127.0.0.1",
            "64:ff9b::127.0.0.1",
            "64:ff9b:1::1",
            "100::1",
            "2001::1",
            "2001:2::1",
            "2001:10::1",
            "2001:20::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "3fff::1",
            "fc00::1",
            "fe80::1",
        ] {
            assert!(!is_public_ip(address.parse().unwrap()), "{address}");
        }
        assert!(is_public_ip("8.8.8.8".parse().unwrap()));
        assert!(is_public_ip("2606:4700:4700::1111".parse().unwrap()));
        assert!(is_public_ip("2001:4860:4860::8888".parse().unwrap()));
    }

    #[test]
    fn accepts_only_plain_http_urls() {
        assert!(parse_public_url("file:///tmp/page.html").is_err());
        assert!(parse_public_url("https://user:secret@example.com").is_err());
        assert!(parse_public_url("http://localhost:3000").is_err());
        assert!(parse_public_url("http://[::1]:3000").is_err());
    }

    #[test]
    fn pinned_resolver_rejects_mismatched_netloc_and_preserves_ipv6_brackets() {
        use ureq::Resolver;

        let domain_url = Url::parse("https://example.invalid/path").unwrap();
        let pinned_v4: SocketAddr = "93.184.216.34:443".parse().unwrap();
        let domain_resolver = PinnedResolver {
            expected_netloc: expected_netloc(&domain_url).unwrap(),
            addresses: vec![pinned_v4],
        };
        assert_eq!(
            domain_resolver.resolve("example.invalid:443").unwrap(),
            vec![pinned_v4]
        );
        assert_eq!(
            domain_resolver
                .resolve("other.invalid:443")
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            domain_resolver
                .resolve("example.invalid:80")
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );

        let ipv6_url = Url::parse("http://[2606:4700:4700::1111]:8080/").unwrap();
        let pinned_v6: SocketAddr = "[2606:4700:4700::1111]:8080".parse().unwrap();
        let ipv6_resolver = PinnedResolver {
            expected_netloc: expected_netloc(&ipv6_url).unwrap(),
            addresses: vec![pinned_v6],
        };
        assert_eq!(
            ipv6_resolver
                .resolve("[2606:4700:4700::1111]:8080")
                .unwrap(),
            vec![pinned_v6]
        );
        assert_eq!(
            ipv6_resolver
                .resolve("2606:4700:4700::1111:8080")
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn pinned_agent_uses_pinned_socket_without_system_dns() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let expected_host = format!("rebind-test.invalid:{}", addr.port());

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let read = stream.read(&mut request).unwrap();
            let request_text = String::from_utf8_lossy(&request[..read]).to_string();
            let body = "<html><head><title>Pinned OK</title></head></html>";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
            request_text
        });

        let url = Url::parse(&format!("http://{expected_host}/page")).unwrap();
        let agent = build_pinned_agent(&url, vec![addr]).unwrap();
        let response = agent.get(url.as_str()).call().unwrap();
        assert_eq!(response.status(), 200);
        let body = response.into_string().unwrap();
        assert_eq!(document_title(&body).as_deref(), Some("Pinned OK"));

        let request_text = server.join().unwrap();
        assert!(
            request_text
                .lines()
                .any(|line| line.eq_ignore_ascii_case(&format!("Host: {expected_host}"))),
            "expected Host header for {expected_host}, got:\n{request_text}"
        );
    }
}
