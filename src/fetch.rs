//! SSRF-hardened fetching for metadata and icons.
//!
//! Every hop (including redirects): validate scheme/host, resolve DNS,
//! check *all* resolved IPs against the blocklist, then pin the connection
//! to a validated IP via reqwest's resolve override (TLS SNI and certificate
//! verification still use the original hostname). Response bodies are
//! streamed with a hard cap on decompressed bytes; HTML reading stops at
//! </head>. No cookies are ever sent or stored.

use crate::icon;
use crate::metadata;
use crate::security;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::time::Duration;
use url::Url;

const MAX_REDIRECTS: usize = 3;
const HTML_MAX_BYTES: usize = 512 * 1024;
const ICON_MAX_BYTES: usize = 1024 * 1024;
const TOTAL_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Default)]
pub struct FetchedMetadata {
    pub title: Option<String>,
    pub description: Option<String>,
    pub icon_path: Option<String>,
    pub final_url: String,
}

struct Fetched {
    final_url: Url,
    body: Vec<u8>,
    content_type: Option<String>,
}

async fn resolve_and_validate(
    url: &Url,
    allow_private: bool,
) -> Result<Option<(String, SocketAddr)>, String> {
    let host = url.host_str().ok_or("URL 缺少主机名")?.to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    if let Ok(ip) = host.parse::<IpAddr>() {
        if let Some(reason) = security::ip_block_reason(ip, allow_private) {
            return Err(format!("拒绝抓取{reason}：{host}"));
        }
        return Ok(None); // IP literal: nothing to pin
    }
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| format!("DNS 解析失败（{host}）：{e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("DNS 解析无结果：{host}"));
    }
    // If *any* answer is blocked, refuse: mixed answers are a rebinding smell.
    for addr in &addrs {
        if let Some(reason) = security::ip_block_reason(addr.ip(), allow_private) {
            return Err(format!("拒绝抓取{reason}：{host} 解析到 {}", addr.ip()));
        }
    }
    // Prefer IPv4 for reachability.
    let chosen = addrs
        .iter()
        .find(|a| a.is_ipv4())
        .copied()
        .unwrap_or(addrs[0]);
    Ok(Some((host, chosen)))
}

async fn fetch_bytes(
    start: &Url,
    allow_private: bool,
    max_bytes: usize,
    accept: &str,
    html_mode: bool,
) -> Result<Fetched, String> {
    let work = async {
        let mut url = start.clone();
        for hop in 0..=MAX_REDIRECTS {
            match url.scheme() {
                "http" | "https" => {}
                _ => return Err("只允许 http/https 抓取".to_string()),
            }
            if !url.username().is_empty() || url.password().is_some() {
                return Err("URL 不能包含账号密码".to_string());
            }
            let pin = resolve_and_validate(&url, allow_private).await?;
            let mut builder = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(5))
                .user_agent(concat!(
                    "Mozilla/5.0 (compatible; mezn-url/",
                    env!("CARGO_PKG_VERSION"),
                    "; +https://github.com/cog200fvi/mezn-url)"
                ));
            if let Some((host, addr)) = pin {
                builder = builder.resolve(&host, addr);
            }
            let client = builder.build().map_err(|e| e.to_string())?;
            let mut resp = client
                .get(url.clone())
                .header(reqwest::header::ACCEPT, accept)
                .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
                .send()
                .await
                .map_err(|e| format!("抓取失败：{}", root_cause(&e)))?;

            let status = resp.status();
            if status.is_redirection() {
                if hop == MAX_REDIRECTS {
                    return Err("重定向次数过多".to_string());
                }
                let location = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or("重定向缺少 Location")?;
                url = url
                    .join(location)
                    .map_err(|_| "重定向地址无效".to_string())?;
                continue;
            }
            if !status.is_success() {
                return Err(format!("站点返回 HTTP {}", status.as_u16()));
            }
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            if html_mode {
                if let Some(ct) = &content_type {
                    let ct_lower = ct.to_lowercase();
                    if !ct_lower.contains("text/html")
                        && !ct_lower.contains("application/xhtml")
                        && !ct_lower.contains("text/plain")
                    {
                        return Err(format!("目标不是网页（{ct}），无法抓取标题"));
                    }
                }
            }

            let mut body: Vec<u8> = Vec::new();
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| format!("读取响应失败：{}", root_cause(&e)))?
            {
                body.extend_from_slice(&chunk);
                if html_mode {
                    if let Some(end) = find_head_end(&body) {
                        body.truncate(end);
                        break;
                    }
                    if body.len() >= max_bytes {
                        body.truncate(max_bytes);
                        break;
                    }
                } else if body.len() > max_bytes {
                    return Err("响应内容过大".to_string());
                }
            }
            return Ok(Fetched {
                final_url: url,
                body,
                content_type,
            });
        }
        Err("重定向次数过多".to_string())
    };
    tokio::time::timeout(TOTAL_TIMEOUT, work)
        .await
        .map_err(|_| "抓取超时".to_string())?
}

fn root_cause(e: &reqwest::Error) -> String {
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        msg = s.to_string();
        source = s.source();
    }
    msg
}

fn find_head_end(body: &[u8]) -> Option<usize> {
    let needle = b"</head";
    if body.len() < needle.len() {
        return None;
    }
    body.windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
        .map(|pos| pos + needle.len())
}

pub fn store_icon(data_dir: &Path, png: &[u8]) -> Result<String, String> {
    let name = icon::icon_filename(png);
    let dir = data_dir.join("icons");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(&name);
    if !path.exists() {
        let tmp = dir.join(format!(".tmp-{name}"));
        std::fs::write(&tmp, png).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    }
    Ok(name)
}

async fn fetch_and_store_icon(
    icon_url: &str,
    allow_private: bool,
    data_dir: &Path,
) -> Result<String, String> {
    let url = Url::parse(icon_url).map_err(|_| "图标地址无效".to_string())?;
    let fetched = fetch_bytes(
        &url,
        allow_private,
        ICON_MAX_BYTES,
        "image/png,image/jpeg,image/gif,image/webp,image/x-icon,*/*;q=0.5",
        false,
    )
    .await?;
    if let Some(ct) = &fetched.content_type {
        if ct.to_lowercase().contains("svg") {
            return Err("站点图标是 SVG，已跳过".to_string());
        }
    }
    let png = icon::process_icon(&fetched.body)?;
    store_icon(data_dir, &png)
}

/// Fetch title/description/icon for a URL. Icon priority:
/// site raster favicon -> DuckDuckGo icon service (public hosts only,
/// fetched server-side and cached locally) -> None (letter avatar).
pub async fn fetch_metadata(
    raw_url: &str,
    allow_private: bool,
    data_dir: &Path,
) -> Result<FetchedMetadata, String> {
    let normalized = security::validate_and_normalize(raw_url)?;
    let url = Url::parse(&normalized.url).map_err(|e| e.to_string())?;
    let fetched = fetch_bytes(
        &url,
        allow_private,
        HTML_MAX_BYTES,
        "text/html,application/xhtml+xml",
        true,
    )
    .await?;

    let charset = fetched.content_type.as_deref().and_then(|ct| {
        ct.split(';').find_map(|part| {
            part.trim()
                .strip_prefix("charset=")
                .map(|c| c.trim_matches('"').to_string())
        })
    });
    let html = metadata::decode_html(&fetched.body, charset.as_deref());
    let meta = metadata::parse_metadata(&html, &fetched.final_url);

    let mut icon_path = None;
    for candidate in meta.icon_candidates.iter().take(4) {
        if let Ok(path) = fetch_and_store_icon(candidate, allow_private, data_dir).await {
            icon_path = Some(path);
            break;
        }
    }
    if icon_path.is_none() {
        // Conventional location before asking DuckDuckGo.
        if let Ok(fallback) = fetched.final_url.join("/favicon.ico") {
            if let Ok(path) = fetch_and_store_icon(fallback.as_str(), allow_private, data_dir).await
            {
                icon_path = Some(path);
            }
        }
    }
    if icon_path.is_none() && !security::is_private_hostname(&normalized.host) {
        // Public host only: never leak internal hostnames to DuckDuckGo.
        let mut domains = vec![normalized.host.clone()];
        let labels: Vec<&str> = normalized.host.split('.').collect();
        if labels.len() > 2 {
            domains.push(labels[labels.len() - 2..].join("."));
        }
        for domain in domains {
            let ddg = format!("https://icons.duckduckgo.com/ip3/{domain}.ico");
            if let Ok(path) = fetch_and_store_icon(&ddg, allow_private, data_dir).await {
                icon_path = Some(path);
                break;
            }
        }
    }

    Ok(FetchedMetadata {
        title: meta.title,
        description: meta.description,
        icon_path,
        final_url: fetched.final_url.to_string(),
    })
}
