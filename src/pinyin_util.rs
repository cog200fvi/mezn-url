//! Pinyin conversion for tag grouping and search indexing.
//!
//! Everything is computed at write time and stored in SQLite, so searching
//! never pays conversion cost at query time.

use pinyin::ToPinyin;

/// Pinyin (no tones, ü -> v) for a single Chinese character.
fn char_pinyin(c: char) -> Option<String> {
    let s = c.to_string();
    let p = s.as_str().to_pinyin().next().flatten()?;
    let plain: String = p
        .plain()
        .chars()
        .map(|ch| if ch == 'ü' { 'v' } else { ch })
        .filter(|ch| ch.is_ascii_alphabetic())
        .collect();
    if plain.is_empty() {
        None
    } else {
        Some(plain)
    }
}

/// (full pinyin concatenated, initials concatenated) for arbitrary text.
/// ASCII alphanumerics pass through lowercased; everything else is dropped.
pub fn pinyin_parts(text: &str) -> (String, String) {
    let mut full = String::new();
    let mut initials = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            let lc = c.to_ascii_lowercase();
            full.push(lc);
            initials.push(lc);
        } else if let Some(py) = char_pinyin(c) {
            if let Some(first) = py.chars().next() {
                initials.push(first);
            }
            full.push_str(&py);
        }
    }
    (full, initials)
}

/// Search index text: original (lowercased) + full pinyin + initials,
/// so "工具", "gongju" and "gj" all match the same row via LIKE.
pub fn search_index(parts: &[&str]) -> String {
    let mut out = String::new();
    for part in parts {
        if part.is_empty() {
            continue;
        }
        out.push_str(&part.to_lowercase());
        out.push(' ');
        let (full, initials) = pinyin_parts(part);
        if !full.is_empty() {
            out.push_str(&full);
            out.push(' ');
            out.push_str(&initials);
            out.push(' ');
        }
    }
    out
}

/// Group letter for a tag name:
/// "@常用工具" -> "@", "工具" -> "G", "AI工具" -> "A", "123" -> "#".
pub fn group_key(name: &str) -> String {
    let Some(first) = name.trim().chars().next() else {
        return "#".to_string();
    };
    if first == '@' {
        return "@".to_string();
    }
    if first.is_ascii_alphabetic() {
        return first.to_ascii_uppercase().to_string();
    }
    if let Some(py) = char_pinyin(first) {
        if let Some(letter) = py.chars().next() {
            return letter.to_ascii_uppercase().to_string();
        }
    }
    "#".to_string()
}

/// Sort key so Chinese titles order by pinyin instead of code point.
pub fn sort_key(title: &str, fallback: &str) -> String {
    let (full, _) = pinyin_parts(title);
    if full.is_empty() {
        fallback.to_lowercase()
    } else {
        full
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_letters() {
        assert_eq!(group_key("工具"), "G");
        assert_eq!(group_key("动画"), "D");
        assert_eq!(group_key("数据"), "S");
        assert_eq!(group_key("论坛"), "L");
        assert_eq!(group_key("AI工具"), "A");
        assert_eq!(group_key("ai-chat"), "A");
        assert_eq!(group_key("@常用工具"), "@");
        assert_eq!(group_key("123"), "#");
        assert_eq!(group_key(""), "#");
    }

    #[test]
    fn pinyin_full_and_initials() {
        let (full, initials) = pinyin_parts("工具");
        assert_eq!(full, "gongju");
        assert_eq!(initials, "gj");
        let (full, initials) = pinyin_parts("AI工具-网络");
        assert_eq!(full, "aigongjuwangluo");
        assert_eq!(initials, "aigjwl");
    }

    #[test]
    fn search_index_matches_all_forms() {
        let idx = search_index(&["网络工具", "https://example.com"]);
        assert!(idx.contains("工具"));
        assert!(idx.contains("wangluogongju"));
        assert!(idx.contains("wlgj"));
    }
}
