use std::net::{Ipv4Addr, Ipv6Addr};

use url::{Host, Url};

use crate::error::MarinError;

/// Maximum permitted length for external URLs accepted by MARIN BOT.
pub const MAX_URL_LENGTH: usize = 2_048;

/// Validates that a URL is a safe public `http://` or `https://` URL.
///
/// Blocks common SSRF vectors including:
/// - Non-HTTP(S) schemes (`file:`, `ftp:`, `javascript:`, etc.)
/// - Embedded user credentials (`user:pass@host`)
/// - `localhost`, `.localhost`, `.local`, `.internal` hostnames
/// - Loopback, RFC1918 private, link-local / cloud metadata (`169.254.0.0/16`),
///   unspecified, multicast, broadcast, documentation, and CGNAT (`100.64.0.0/10`) IPv4 ranges
/// - Loopback, unspecified, multicast, ULA (`fc00::/7`), link-local (`fe80::/10`),
///   and IPv4-mapped IPv6 addresses resolving to blocked IPv4 ranges
pub fn validate_public_http_url(raw: &str) -> Result<Url, MarinError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(MarinError::InvalidInput("URL cannot be empty".into()));
    }
    if trimmed.len() > MAX_URL_LENGTH {
        return Err(MarinError::InvalidInput(format!(
            "URL exceeds maximum length of {MAX_URL_LENGTH} characters"
        )));
    }

    let url = Url::parse(trimmed)
        .map_err(|err| MarinError::InvalidInput(format!("malformed URL: {err}")))?;

    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(MarinError::InvalidInput(format!(
                "unsupported URL scheme: {other}"
            )));
        }
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err(MarinError::InvalidInput(
            "URLs with embedded credentials are not permitted".into(),
        ));
    }

    let Some(host) = url.host() else {
        return Err(MarinError::InvalidInput("URL must contain a host".into()));
    };

    match host {
        Host::Domain(domain) => validate_domain(domain)?,
        Host::Ipv4(ip) => validate_public_ipv4(ip)?,
        Host::Ipv6(ip) => validate_public_ipv6(ip)?,
    }

    Ok(url)
}

fn validate_domain(domain: &str) -> Result<(), MarinError> {
    let normalized = domain.trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty() {
        return Err(MarinError::InvalidInput("URL host cannot be empty".into()));
    }
    let is_disallowed_tld = normalized
        .rsplit('.')
        .next()
        .is_some_and(|tld| matches!(tld, "localhost" | "local" | "internal"));
    if is_disallowed_tld {
        return Err(MarinError::InvalidInput(
            "URL points to a disallowed local or internal host".into(),
        ));
    }
    Ok(())
}

fn validate_public_ipv4(ip: Ipv4Addr) -> Result<(), MarinError> {
    let octets = ip.octets();
    let is_cgnat = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64;

    if ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || is_cgnat
    {
        return Err(MarinError::InvalidInput(
            "URL points to a disallowed private or reserved IPv4 address".into(),
        ));
    }

    Ok(())
}

fn validate_public_ipv6(ip: Ipv6Addr) -> Result<(), MarinError> {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return validate_public_ipv4(mapped);
    }

    let segments = ip.segments();
    let is_ula = (segments[0] & 0xfe00) == 0xfc00;
    let is_link_local = (segments[0] & 0xffc0) == 0xfe80;

    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || is_ula || is_link_local {
        return Err(MarinError::InvalidInput(
            "URL points to a disallowed private or reserved IPv6 address".into(),
        ));
    }

    Ok(())
}

/// Strips ASCII/Unicode control characters and safely truncates on a UTF-8 char boundary.
pub fn sanitize_display_text(input: &str, max_len: usize) -> String {
    let cleaned: String = input
        .chars()
        .filter(|ch| !ch.is_control() || *ch == ' ')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_len {
        return trimmed.to_owned();
    }
    if max_len == 0 {
        return String::new();
    }
    trimmed.chars().take(max_len).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_valid_public_urls() {
        assert!(validate_public_http_url("https://example.com/audio.mp3").is_ok());
        assert!(validate_public_http_url("http://93.184.216.34/stream.ogg").is_ok());
        assert!(validate_public_http_url("https://[2606:2800:220:1:248:1893:25c8:1946]/a").is_ok());
        assert!(validate_public_http_url("https://www.youtube.com/playlist?list=PL123456").is_ok());
    }

    #[test]
    fn blocks_ssrf_and_invalid_urls() {
        let blocked = [
            "",
            "file:///etc/passwd",
            "ftp://example.com/file.mp3",
            "javascript:alert(1)",
            "https://user:pass@example.com/audio.mp3",
            "https://user@example.com/audio.mp3",
            "http://localhost/admin",
            "http://LOCALHOST./admin",
            "http://api.internal/secret",
            "http://printer.local/status",
            "http://127.0.0.1/status",
            "http://10.0.0.1/internal",
            "http://172.16.0.5/internal",
            "http://192.168.1.1/router",
            "http://169.254.169.254/latest/meta-data/",
            "http://0.0.0.0/",
            "http://100.64.0.1/",
            "http://[::1]/",
            "http://[fc00::1]/",
            "http://[fe80::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:169.254.169.254]/",
        ];

        for raw in blocked {
            assert!(
                validate_public_http_url(raw).is_err(),
                "expected URL to be blocked: {raw}"
            );
        }
    }

    #[test]
    fn blocks_overly_long_urls() {
        let long_url = format!("https://example.com/{}", "a".repeat(MAX_URL_LENGTH));
        assert!(validate_public_http_url(&long_url).is_err());
    }

    #[test]
    fn sanitize_strips_controls_and_truncates_utf8() {
        let raw = "  Hello\x00\n\x07 গান World  ";
        assert_eq!(sanitize_display_text(raw, 50), "Hello গান World");
        assert_eq!(sanitize_display_text("গানবাজনা", 3), "গান");
        assert_eq!(sanitize_display_text("hello", 0), "");
    }
}
