//! Static HTML metadata extraction (title / description / favicon candidates).
//! No JS execution, no DOM: a small tag scanner over the document head.

use url::Url;

#[derive(Debug, Default)]
pub struct Metadata {
    pub title: Option<String>,
    pub description: Option<String>,
    /// Absolute icon URLs, best first. SVG candidates are excluded.
    pub icon_candidates: Vec<String>,
}

/// Decode HTML bytes honoring the HTTP charset, then <meta charset>,
/// defaulting to UTF-8. GBK/GB2312 labels map to GB18030 via encoding_rs.
pub fn decode_html(bytes: &[u8], http_charset: Option<&str>) -> String {
    if let Some(label) = http_charset {
        if let Some(enc) = encoding_rs::Encoding::for_label(label.trim().as_bytes()) {
            return enc.decode(bytes).0.into_owned();
        }
    }
    // Sniff <meta charset=...> / http-equiv in the first 2KB (ASCII-safe scan).
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_lowercase();
    if let Some(pos) = head.find("charset") {
        let rest = &head[pos + "charset".len()..];
        let rest = rest.trim_start_matches(['=', ' ', '"', '\'']);
        let label: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if let Some(enc) = encoding_rs::Encoding::for_label(label.as_bytes()) {
            return enc.decode(bytes).0.into_owned();
        }
    }
    encoding_rs::UTF_8.decode(bytes).0.into_owned()
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            out.push(c);
            continue;
        }
        let mut ent = String::new();
        let mut closed = false;
        for _ in 0..12 {
            match chars.next() {
                Some(';') => {
                    closed = true;
                    break;
                }
                Some(ch) if ch.is_ascii_alphanumeric() || ch == '#' => ent.push(ch),
                Some(ch) => {
                    ent.push(ch);
                    break;
                }
                None => break,
            }
        }
        if !closed {
            out.push('&');
            out.push_str(&ent);
            continue;
        }
        match ent.as_str() {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            "nbsp" => out.push(' '),
            _ => {
                let code = if let Some(hex) = ent.strip_prefix("#x").or(ent.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16).ok()
                } else if let Some(dec) = ent.strip_prefix('#') {
                    dec.parse::<u32>().ok()
                } else {
                    None
                };
                match code.and_then(char::from_u32) {
                    Some(ch) => out.push(ch),
                    None => {
                        out.push('&');
                        out.push_str(&ent);
                        out.push(';');
                    }
                }
            }
        }
    }
    out
}

fn clean_text(s: &str, max_chars: usize) -> Option<String> {
    let decoded = decode_entities(s);
    let collapsed: String = decoded
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed.chars().take(max_chars).collect())
    }
}

/// Parse attributes of a single tag's inner text (after the tag name).
fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let bytes: Vec<char> = s.chars().collect();
    let mut attrs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_whitespace() || bytes[i] == '/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_whitespace() && bytes[i] != '=' && bytes[i] != '>' {
            i += 1;
        }
        let name: String = bytes[start..i].iter().collect::<String>().to_lowercase();
        while i < bytes.len() && bytes[i].is_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == '=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == '"' || bytes[i] == '\'') {
                let quote = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = bytes[vstart..i].iter().collect();
                i += 1;
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_whitespace() && bytes[i] != '>' {
                    i += 1;
                }
                value = bytes[vstart..i].iter().collect();
            }
        }
        if !name.is_empty() {
            attrs.push((name, decode_entities(&value)));
        }
    }
    attrs
}

fn attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn icon_score(rel: &str, href: &str, sizes: Option<&str>, ty: Option<&str>) -> Option<i32> {
    let rel = rel.to_lowercase();
    let href_lower = href.to_lowercase();
    if rel.contains("mask-icon") {
        return None;
    }
    if ty
        .map(|t| t.to_lowercase().contains("svg"))
        .unwrap_or(false)
        || href_lower.split('?').next().unwrap_or("").ends_with(".svg")
    {
        return None; // SVG icons are never fetched.
    }
    let mut score = if rel.contains("apple-touch-icon") {
        80
    } else if rel.split_whitespace().any(|t| t == "icon") {
        50
    } else {
        return None;
    };
    if let Some(sizes) = sizes {
        if let Some(px) = sizes
            .split_whitespace()
            .filter_map(|s| s.split('x').next()?.parse::<i32>().ok())
            .max()
        {
            score += px.min(192) / 4;
        }
    }
    let path = href_lower.split('?').next().unwrap_or("");
    if path.ends_with(".png") || path.ends_with(".webp") {
        score += 20;
    } else if path.ends_with(".jpg") || path.ends_with(".jpeg") || path.ends_with(".gif") {
        score += 10;
    } else if path.ends_with(".ico") {
        score += 5;
    }
    Some(score)
}

pub fn parse_metadata(html: &str, base: &Url) -> Metadata {
    let lower = html.to_lowercase();
    let mut title_tag: Option<String> = None;
    let mut og_title: Option<String> = None;
    let mut twitter_title: Option<String> = None;
    let mut meta_desc: Option<String> = None;
    let mut og_desc: Option<String> = None;
    let mut twitter_desc: Option<String> = None;
    let mut icons: Vec<(i32, String)> = Vec::new();

    let mut pos = 0usize;
    while pos < html.len() {
        let Some(rel_lt) = html[pos..].find('<') else {
            break;
        };
        let lt = pos + rel_lt;
        if lower[lt..].starts_with("<!--") {
            match lower[lt..].find("-->") {
                Some(end) => {
                    pos = lt + end + 3;
                    continue;
                }
                None => break,
            }
        }
        // Tag name.
        let name_start = lt + 1;
        let mut name_end = name_start;
        while name_end < html.len() && html.as_bytes()[name_end].is_ascii_alphanumeric() {
            name_end += 1;
        }
        if name_end == name_start {
            pos = lt + 1;
            continue;
        }
        let tag = &lower[name_start..name_end];
        // Find closing '>' respecting quotes.
        let mut i = name_end;
        let mut quote: Option<u8> = None;
        while i < html.len() {
            let b = html.as_bytes()[i];
            match quote {
                Some(q) if b == q => quote = None,
                Some(_) => {}
                None if b == b'"' || b == b'\'' => quote = Some(b),
                None if b == b'>' => break,
                None => {}
            }
            i += 1;
        }
        let inner = &html[name_end..i.min(html.len())];
        pos = (i + 1).min(html.len());

        match tag {
            "title" if title_tag.is_none() => {
                if let Some(end) = lower[pos..].find("</title") {
                    title_tag = clean_text(&html[pos..pos + end], 300);
                    pos += end;
                }
            }
            "meta" => {
                let attrs = parse_attrs(inner);
                let key = attr(&attrs, "property")
                    .or_else(|| attr(&attrs, "name"))
                    .unwrap_or("")
                    .to_lowercase();
                let Some(content) = attr(&attrs, "content") else {
                    continue;
                };
                match key.as_str() {
                    "og:title" => og_title = og_title.or_else(|| clean_text(content, 300)),
                    "twitter:title" => {
                        twitter_title = twitter_title.or_else(|| clean_text(content, 300))
                    }
                    "description" => meta_desc = meta_desc.or_else(|| clean_text(content, 1000)),
                    "og:description" => og_desc = og_desc.or_else(|| clean_text(content, 1000)),
                    "twitter:description" => {
                        twitter_desc = twitter_desc.or_else(|| clean_text(content, 1000))
                    }
                    _ => {}
                }
            }
            "link" => {
                let attrs = parse_attrs(inner);
                let (Some(rel), Some(href)) = (attr(&attrs, "rel"), attr(&attrs, "href")) else {
                    continue;
                };
                if let Some(score) =
                    icon_score(rel, href, attr(&attrs, "sizes"), attr(&attrs, "type"))
                {
                    if let Ok(abs) = base.join(href.trim()) {
                        if matches!(abs.scheme(), "http" | "https") {
                            icons.push((score, abs.to_string()));
                        }
                    }
                }
            }
            "body" => break, // head is done; nothing more we need
            _ => {}
        }
    }

    icons.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut seen = std::collections::HashSet::new();
    let icon_candidates = icons
        .into_iter()
        .map(|(_, u)| u)
        .filter(|u| seen.insert(u.clone()))
        .collect();

    Metadata {
        title: title_tag.or(og_title).or(twitter_title),
        description: meta_desc.or(og_desc).or(twitter_desc),
        icon_candidates,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_title_description_icons() {
        let html = r#"<html><head>
            <title>  Example &amp; Tools </title>
            <meta name="description" content="A &quot;great&quot; tool">
            <meta property="og:title" content="OG Title">
            <link rel="icon" type="image/svg+xml" href="/favicon.svg">
            <link rel="icon" type="image/png" sizes="32x32" href="/favicon-32.png">
            <link rel="apple-touch-icon" sizes="180x180" href="/apple.png">
            <link rel="shortcut icon" href="/favicon.ico">
        </head><body><title>Body Title</title></body></html>"#;
        let base = Url::parse("https://example.com/page").unwrap();
        let m = parse_metadata(html, &base);
        assert_eq!(m.title.as_deref(), Some("Example & Tools"));
        assert_eq!(m.description.as_deref(), Some("A \"great\" tool"));
        assert!(!m.icon_candidates.iter().any(|u| u.ends_with(".svg")));
        assert_eq!(m.icon_candidates[0], "https://example.com/apple.png");
        assert!(m
            .icon_candidates
            .contains(&"https://example.com/favicon-32.png".to_string()));
    }

    #[test]
    fn og_fallback_and_relative_icons() {
        let html = r#"<head><meta property="og:title" content="只有OG">
            <meta property="og:description" content="描述">
            <link rel="icon" href="icons/f.png"></head>"#;
        let base = Url::parse("https://example.com/app/").unwrap();
        let m = parse_metadata(html, &base);
        assert_eq!(m.title.as_deref(), Some("只有OG"));
        assert_eq!(m.description.as_deref(), Some("描述"));
        assert_eq!(
            m.icon_candidates,
            vec!["https://example.com/app/icons/f.png"]
        );
    }

    #[test]
    fn gbk_decoding() {
        // "工具标题" in GBK.
        let mut bytes = b"<html><head><meta charset=gbk><title>".to_vec();
        bytes.extend_from_slice(&[0xb9, 0xa4, 0xbe, 0xdf, 0xb1, 0xea, 0xcc, 0xe2]);
        bytes.extend_from_slice(b"</title></head>");
        let html = decode_html(&bytes, None);
        let base = Url::parse("https://example.com/").unwrap();
        let m = parse_metadata(&html, &base);
        assert_eq!(m.title.as_deref(), Some("工具标题"));
    }
}
