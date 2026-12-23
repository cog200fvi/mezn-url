//! URL validation/normalization and SSRF IP classification.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use url::Url;

#[derive(Debug, Clone)]
pub struct NormalizedUrl {
    pub url: String,
    pub host: String,
}

/// Validate a user-supplied URL and produce its canonical form for dedupe.
/// Only http/https, no embedded credentials. Query string is preserved,
/// fragment dropped, default port dropped, trailing slashes trimmed.
pub fn validate_and_normalize(input: &str) -> Result<NormalizedUrl, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("URL 不能为空".into());
    }
    if input.chars().any(|c| c.is_control() || c == ' ') {
        return Err("URL 包含非法字符".into());
    }
    let mut url = Url::parse(input).map_err(|_| "URL 格式无效".to_string())?;
    match url.scheme() {
        "http" | "https" => {}
        _ => return Err("只允许 http/https URL".into()),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("URL 不能包含账号密码".into());
    }
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or("URL 缺少主机名")?
        .to_lowercase();
    // Drop default port.
    let default_port = if url.scheme() == "https" { 443 } else { 80 };
    if url.port() == Some(default_port) {
        let _ = url.set_port(None);
    }
    url.set_fragment(None);
    // Trim trailing slashes (but keep root "/").
    let path = url.path().to_string();
    if path.len() > 1 {
        let trimmed = path.trim_end_matches('/');
        let new_path = if trimmed.is_empty() { "/" } else { trimmed };
        url.set_path(new_path);
    }
    Ok(NormalizedUrl {
        url: url.to_string(),
        host,
    })
}

/// Hostnames that must never be sent to third-party icon services
/// (would leak internal naming) and never treated as public.
pub fn is_private_hostname(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_lowercase();
    if host.parse::<IpAddr>().is_ok() {
        return true;
    }
    if !host.contains('.') {
        return true;
    }
    const SUFFIXES: &[&str] = &[
        ".local",
        ".lan",
        ".internal",
        ".home",
        ".corp",
        ".intranet",
        ".localhost",
        ".localdomain",
    ];
    host == "localhost" || SUFFIXES.iter().any(|s| host.ends_with(s))
}

fn unwrap_v6(ip: Ipv6Addr) -> IpAddr {
    let seg = ip.segments();
    // IPv4-mapped ::ffff:a.b.c.d
    if seg[..5] == [0, 0, 0, 0, 0] && seg[5] == 0xffff {
        return IpAddr::V4(Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        ));
    }
    // NAT64 well-known prefix 64:ff9b::/96 embeds an IPv4 address.
    if seg[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return IpAddr::V4(Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        ));
    }
    // 6to4 2002::/16 embeds an IPv4 address in the next 32 bits.
    if seg[0] == 0x2002 {
        return IpAddr::V4(Ipv4Addr::new(
            (seg[1] >> 8) as u8,
            seg[1] as u8,
            (seg[2] >> 8) as u8,
            seg[2] as u8,
        ));
    }
    IpAddr::V6(ip)
}

/// Returns Some(reason) if fetching this IP is forbidden.
/// Loopback / link-local / cloud-metadata / multicast / reserved are always
/// forbidden. Private ranges are forbidden unless `allow_private` is set.
pub fn ip_block_reason(ip: IpAddr, allow_private: bool) -> Option<&'static str> {
    let ip = match ip {
        IpAddr::V6(v6) => unwrap_v6(v6),
        v4 => v4,
    };
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            // Cloud metadata endpoints: always blocked, even with allow_private.
            if v4 == Ipv4Addr::new(169, 254, 169, 254) || v4 == Ipv4Addr::new(100, 100, 100, 200) {
                return Some("云元数据地址");
            }
            if o[0] == 127 || o[0] == 0 {
                return Some("回环/未指定地址");
            }
            if o[0] == 169 && o[1] == 254 {
                return Some("链路本地地址");
            }
            if o[0] >= 224 {
                return Some("组播/保留地址");
            }
            // Documentation / benchmarking / reserved ranges.
            if (o[0] == 192 && o[1] == 0 && o[2] == 2)
                || (o[0] == 198 && o[1] == 51 && o[2] == 100)
                || (o[0] == 203 && o[1] == 0 && o[2] == 113)
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
            {
                return Some("保留地址");
            }
            let private = o[0] == 10
                || (o[0] == 172 && (16..=31).contains(&o[1]))
                || (o[0] == 192 && o[1] == 168)
                || (o[0] == 100 && (64..=127).contains(&o[1])) // CGNAT / Tailscale
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19)); // benchmarking / fake-IP DNS
            if private && !allow_private {
                return Some("私有网段（未启用 ALLOW_PRIVATE_FETCH）");
            }
            None
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() || v6.is_unspecified() {
                return Some("回环/未指定地址");
            }
            let seg = v6.segments();
            if seg[0] & 0xffc0 == 0xfe80 {
                return Some("链路本地地址");
            }
            if seg[0] & 0xff00 == 0xff00 {
                return Some("组播地址");
            }
            if seg[0] == 0x2001 && seg[1] == 0x0db8 {
                return Some("保留地址");
            }
            // AWS IMDS over IPv6 fd00:ec2::254 lives inside ULA; block exactly.
            if v6 == "fd00:ec2::254".parse::<Ipv6Addr>().unwrap() {
                return Some("云元数据地址");
            }
            let ula = seg[0] & 0xfe00 == 0xfc00;
            if ula && !allow_private {
                return Some("私有网段（未启用 ALLOW_PRIVATE_FETCH）");
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_url() {
        let n = validate_and_normalize("HTTPS://Example.COM:443/path/?a=1#frag").unwrap();
        assert_eq!(n.url, "https://example.com/path?a=1");
        assert_eq!(n.host, "example.com");
        let n = validate_and_normalize("http://example.com:80/").unwrap();
        assert_eq!(n.url, "http://example.com/");
        let n = validate_and_normalize("https://example.com/a/b///").unwrap();
        assert_eq!(n.url, "https://example.com/a/b");
        // Non-default port and query kept.
        let n = validate_and_normalize("http://192.168.1.10:8080/ui?x=1").unwrap();
        assert_eq!(n.url, "http://192.168.1.10:8080/ui?x=1");
    }

    #[test]
    fn reject_bad_urls() {
        for bad in [
            "javascript:alert(1)",
            "data:text/html,hi",
            "file:///etc/passwd",
            "ftp://example.com/",
            "https://user:pass@example.com/",
            "https://user@example.com/",
            "not a url",
            "",
        ] {
            assert!(validate_and_normalize(bad).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn ip_classification() {
        let blocked_always = [
            "127.0.0.1",
            "0.0.0.0",
            "169.254.169.254",
            "100.100.100.200",
            "224.0.0.1",
            "::1",
            "fe80::1",
            "ff02::1",
            "fd00:ec2::254",
            "::ffff:127.0.0.1",       // v4-mapped loopback
            "::ffff:169.254.169.254", // v4-mapped metadata
            "64:ff9b::a9fe:a9fe",     // NAT64-embedded metadata
        ];
        for s in blocked_always {
            let ip: IpAddr = s.parse().unwrap();
            assert!(ip_block_reason(ip, false).is_some(), "{s} default");
            assert!(ip_block_reason(ip, true).is_some(), "{s} allow_private");
        }
        for s in [
            "10.0.0.5",
            "172.16.1.1",
            "192.168.1.1",
            "100.64.1.1",
            "fd00::1",
        ] {
            let ip: IpAddr = s.parse().unwrap();
            assert!(ip_block_reason(ip, false).is_some(), "{s} default blocked");
            assert!(
                ip_block_reason(ip, true).is_none(),
                "{s} allowed when enabled"
            );
        }
        for s in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"] {
            let ip: IpAddr = s.parse().unwrap();
            assert!(ip_block_reason(ip, false).is_none(), "{s} public");
        }
    }

    #[test]
    fn private_hostnames() {
        assert!(is_private_hostname("nas.lan"));
        assert!(is_private_hostname("localhost"));
        assert!(is_private_hostname("192.168.1.1"));
        assert!(is_private_hostname("router"));
        assert!(!is_private_hostname("example.com"));
        assert!(!is_private_hostname("sub.example.co.uk"));
    }
}
