//! SQLite storage: links, tags, link_tags. Single connection behind a
//! Mutex in the app state — plenty for a personal launcher, minimal memory.

use crate::pinyin_util;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize)]
pub struct Tag {
    pub id: i64,
    pub name: String,
    pub pinyin: String,
    pub initials: String,
    pub group_key: String,
    pub group_override: Option<String>,
    /// Effective group letter shown in the UI.
    pub group: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Link {
    pub id: i64,
    pub url: String,
    pub host: String,
    pub title: String,
    pub description: String,
    pub note: String,
    pub icon_path: Option<String>,
    pub title_source: String,
    pub description_source: String,
    pub icon_source: String,
    pub pinned: bool,
    pub click_count: i64,
    pub last_opened_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub tags: Vec<Tag>,
}

#[derive(Debug, Clone, Default)]
pub struct LinkInput {
    pub url: String,
    pub normalized_url: String,
    pub host: String,
    pub title: String,
    pub description: String,
    pub note: String,
    pub icon_path: Option<String>,
    pub title_source: String,
    pub description_source: String,
    pub icon_source: String,
    pub pinned: bool,
    pub tag_names: Vec<String>,
}

pub fn open_db(data_dir: &Path) -> Result<Connection, String> {
    std::fs::create_dir_all(data_dir.join("icons")).map_err(|e| e.to_string())?;
    let conn = Connection::open(data_dir.join("mezn-url.db")).map_err(|e| e.to_string())?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA foreign_keys=ON;
         PRAGMA busy_timeout=5000;
         CREATE TABLE IF NOT EXISTS links (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            url TEXT NOT NULL,
            normalized_url TEXT NOT NULL UNIQUE,
            host TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            description TEXT NOT NULL DEFAULT '',
            note TEXT NOT NULL DEFAULT '',
            icon_path TEXT,
            title_source TEXT NOT NULL DEFAULT 'manual',
            description_source TEXT NOT NULL DEFAULT 'manual',
            icon_source TEXT NOT NULL DEFAULT 'auto',
            pinned INTEGER NOT NULL DEFAULT 0,
            click_count INTEGER NOT NULL DEFAULT 0,
            last_opened_at INTEGER,
            search_text TEXT NOT NULL DEFAULT '',
            sort_key TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS tags (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            name_lower TEXT NOT NULL UNIQUE,
            pinyin TEXT NOT NULL DEFAULT '',
            initials TEXT NOT NULL DEFAULT '',
            group_key TEXT NOT NULL DEFAULT '#',
            group_override TEXT
         );
         CREATE TABLE IF NOT EXISTS link_tags (
            link_id INTEGER NOT NULL REFERENCES links(id) ON DELETE CASCADE,
            tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
            PRIMARY KEY (link_id, tag_id)
         );
         CREATE INDEX IF NOT EXISTS idx_link_tags_tag ON link_tags(tag_id);
         CREATE INDEX IF NOT EXISTS idx_links_pinned ON links(pinned, last_opened_at);",
    )
    .map_err(|e| e.to_string())?;
    delete_orphan_tags(&conn)?;
    Ok(conn)
}

fn tag_from_row(row: &Row) -> rusqlite::Result<Tag> {
    let group_key: String = row.get("group_key")?;
    let group_override: Option<String> = row.get("group_override")?;
    Ok(Tag {
        id: row.get("id")?,
        name: row.get("name")?,
        pinyin: row.get("pinyin")?,
        initials: row.get("initials")?,
        group: group_override.clone().unwrap_or_else(|| group_key.clone()),
        group_key,
        group_override,
        count: row.get("count").unwrap_or(0),
    })
}

pub fn tags_for_link(conn: &Connection, link_id: i64) -> Result<Vec<Tag>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT t.id, t.name, t.pinyin, t.initials, t.group_key, t.group_override,
                    (SELECT COUNT(*) FROM link_tags lt2 WHERE lt2.tag_id = t.id) AS count
             FROM tags t JOIN link_tags lt ON lt.tag_id = t.id
             WHERE lt.link_id = ?1
             ORDER BY t.group_key, t.pinyin, t.name",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![link_id], tag_from_row)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

fn link_from_row(conn: &Connection, row: &Row) -> Result<Link, String> {
    let id: i64 = row.get("id").map_err(|e| e.to_string())?;
    Ok(Link {
        id,
        url: row.get("url").map_err(|e| e.to_string())?,
        host: row.get("host").map_err(|e| e.to_string())?,
        title: row.get("title").map_err(|e| e.to_string())?,
        description: row.get("description").map_err(|e| e.to_string())?,
        note: row.get("note").map_err(|e| e.to_string())?,
        icon_path: row.get("icon_path").map_err(|e| e.to_string())?,
        title_source: row.get("title_source").map_err(|e| e.to_string())?,
        description_source: row.get("description_source").map_err(|e| e.to_string())?,
        icon_source: row.get("icon_source").map_err(|e| e.to_string())?,
        pinned: row.get::<_, i64>("pinned").map_err(|e| e.to_string())? != 0,
        click_count: row.get("click_count").map_err(|e| e.to_string())?,
        last_opened_at: row.get("last_opened_at").map_err(|e| e.to_string())?,
        created_at: row.get("created_at").map_err(|e| e.to_string())?,
        updated_at: row.get("updated_at").map_err(|e| e.to_string())?,
        tags: tags_for_link(conn, id)?,
    })
}

const LINK_COLS: &str = "id, url, host, title, description, note, icon_path,
    title_source, description_source, icon_source, pinned, click_count,
    last_opened_at, created_at, updated_at";

pub fn get_link(conn: &Connection, id: i64) -> Result<Option<Link>, String> {
    let mut stmt = conn
        .prepare(&format!("SELECT {LINK_COLS} FROM links WHERE id = ?1"))
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query(params![id]).map_err(|e| e.to_string())?;
    match rows.next().map_err(|e| e.to_string())? {
        Some(row) => Ok(Some(link_from_row(conn, row)?)),
        None => Ok(None),
    }
}

pub fn find_by_normalized(conn: &Connection, normalized: &str) -> Result<Option<Link>, String> {
    let id: Option<i64> = conn
        .query_row(
            "SELECT id FROM links WHERE normalized_url = ?1",
            params![normalized],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    match id {
        Some(id) => get_link(conn, id),
        None => Ok(None),
    }
}

pub fn list_links(
    conn: &Connection,
    query: &str,
    tag_ids: &[i64],
    sort: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<Link>, i64), String> {
    let mut conditions: Vec<String> = Vec::new();
    let mut args: Vec<rusqlite::types::Value> = Vec::new();
    for token in query.split_whitespace() {
        let escaped = token
            .to_lowercase()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        conditions.push("search_text LIKE ? ESCAPE '\\'".to_string());
        args.push(format!("%{escaped}%").into());
    }
    if !tag_ids.is_empty() {
        let placeholders = vec!["?"; tag_ids.len()].join(",");
        // Any selected tag matches (OR): selecting more tags widens the list.
        conditions.push(format!(
            "id IN (SELECT link_id FROM link_tags WHERE tag_id IN ({placeholders}))"
        ));
        for id in tag_ids {
            args.push((*id).into());
        }
    }
    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };
    let order = match sort {
        "recent" => "pinned DESC, created_at DESC, id DESC",
        "opened" => "pinned DESC, last_opened_at DESC NULLS LAST, created_at DESC",
        "clicks" => "pinned DESC, click_count DESC, last_opened_at DESC NULLS LAST",
        "title" => "pinned DESC, sort_key ASC, id ASC",
        // smart: pinned first, then frequently/recently used, then newest
        _ => "pinned DESC, (click_count > 0) DESC, last_opened_at DESC NULLS LAST, click_count DESC, created_at DESC",
    };

    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM links {where_clause}"),
            rusqlite::params_from_iter(args.iter()),
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;

    let mut page_args = args.clone();
    page_args.push(limit.into());
    page_args.push(offset.into());
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {LINK_COLS} FROM links {where_clause} ORDER BY {order} LIMIT ? OFFSET ?"
        ))
        .map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(page_args.iter()))
        .map_err(|e| e.to_string())?;
    let mut links = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        links.push(link_from_row(conn, row)?);
    }
    Ok((links, total))
}

/// Normalize a tag name typed by the user: trim, drop leading '#'.
pub fn normalize_tag_name(raw: &str) -> Option<String> {
    let name = raw.trim().trim_start_matches('#').trim();
    if name.is_empty() || name.chars().count() > 64 {
        return None;
    }
    Some(name.to_string())
}

fn ensure_tag(conn: &Connection, name: &str) -> Result<i64, String> {
    let lower = name.to_lowercase();
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM tags WHERE name_lower = ?1",
            params![lower],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
    {
        return Ok(id);
    }
    let (pinyin, initials) = pinyin_util::pinyin_parts(name);
    conn.execute(
        "INSERT INTO tags (name, name_lower, pinyin, initials, group_key) VALUES (?1,?2,?3,?4,?5)",
        params![name, lower, pinyin, initials, pinyin_util::group_key(name)],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

fn compute_search_text(input: &LinkInput, tag_names: &[String]) -> String {
    let mut parts: Vec<&str> = vec![
        &input.title,
        &input.description,
        &input.note,
        &input.host,
        &input.url,
    ];
    for t in tag_names {
        parts.push(t);
    }
    pinyin_util::search_index(&parts)
}

/// Tags no longer attached to any link are removed, so the tag panel
/// never shows leftovers with a count of 0.
fn delete_orphan_tags(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "DELETE FROM tags WHERE id NOT IN (SELECT tag_id FROM link_tags)",
        [],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn set_link_tags(
    conn: &Connection,
    link_id: i64,
    tag_names: &[String],
) -> Result<Vec<String>, String> {
    conn.execute("DELETE FROM link_tags WHERE link_id = ?1", params![link_id])
        .map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    let mut names = Vec::new();
    for raw in tag_names {
        let Some(name) = normalize_tag_name(raw) else {
            continue;
        };
        if !seen.insert(name.to_lowercase()) {
            continue;
        }
        let tag_id = ensure_tag(conn, &name)?;
        conn.execute(
            "INSERT OR IGNORE INTO link_tags (link_id, tag_id) VALUES (?1, ?2)",
            params![link_id, tag_id],
        )
        .map_err(|e| e.to_string())?;
        names.push(name);
    }
    delete_orphan_tags(conn)?;
    Ok(names)
}

pub fn create_link(conn: &mut Connection, input: &LinkInput) -> Result<Link, String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let ts = now();
    tx.execute(
        "INSERT INTO links (url, normalized_url, host, title, description, note, icon_path,
            title_source, description_source, icon_source, pinned, search_text, sort_key,
            created_at, updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'','',?12,?12)",
        params![
            input.url,
            input.normalized_url,
            input.host,
            input.title,
            input.description,
            input.note,
            input.icon_path,
            input.title_source,
            input.description_source,
            input.icon_source,
            input.pinned as i64,
            ts,
        ],
    )
    .map_err(|e| e.to_string())?;
    let id = tx.last_insert_rowid();
    let names = set_link_tags(&tx, id, &input.tag_names)?;
    let search = compute_search_text(input, &names);
    let sort = pinyin_util::sort_key(&input.title, &input.host);
    tx.execute(
        "UPDATE links SET search_text = ?1, sort_key = ?2 WHERE id = ?3",
        params![search, sort, id],
    )
    .map_err(|e| e.to_string())?;
    let link = get_link(&tx, id)?.ok_or("创建后读取失败")?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(link)
}

pub fn update_link(conn: &mut Connection, id: i64, input: &LinkInput) -> Result<Link, String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let changed = tx
        .execute(
            "UPDATE links SET url=?1, normalized_url=?2, host=?3, title=?4, description=?5,
                note=?6, icon_path=?7, title_source=?8, description_source=?9,
                icon_source=?10, pinned=?11, updated_at=?12
             WHERE id=?13",
            params![
                input.url,
                input.normalized_url,
                input.host,
                input.title,
                input.description,
                input.note,
                input.icon_path,
                input.title_source,
                input.description_source,
                input.icon_source,
                input.pinned as i64,
                now(),
                id,
            ],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("条目不存在".into());
    }
    let names = set_link_tags(&tx, id, &input.tag_names)?;
    let search = compute_search_text(input, &names);
    let sort = pinyin_util::sort_key(&input.title, &input.host);
    tx.execute(
        "UPDATE links SET search_text = ?1, sort_key = ?2 WHERE id = ?3",
        params![search, sort, id],
    )
    .map_err(|e| e.to_string())?;
    let link = get_link(&tx, id)?.ok_or("更新后读取失败")?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(link)
}

/// Apply freshly fetched metadata, touching only fields whose source is
/// "auto". Manual fields are never overwritten. Returns preserved field names.
pub fn apply_refresh(
    conn: &Connection,
    id: i64,
    fetched_title: Option<&str>,
    fetched_description: Option<&str>,
    fetched_icon: Option<&str>,
) -> Result<Vec<&'static str>, String> {
    let link = get_link(conn, id)?.ok_or("条目不存在")?;
    let mut preserved = Vec::new();
    let mut title = link.title.clone();
    let mut description = link.description.clone();
    let mut icon_path = link.icon_path.clone();

    if link.title_source == "auto" {
        if let Some(t) = fetched_title.filter(|t| !t.is_empty()) {
            title = t.to_string();
        }
    } else {
        preserved.push("title");
    }
    if link.description_source == "auto" {
        if let Some(d) = fetched_description {
            description = d.to_string();
        }
    } else {
        preserved.push("description");
    }
    if link.icon_source == "auto" {
        if let Some(icon) = fetched_icon {
            icon_path = Some(icon.to_string());
        }
    } else {
        preserved.push("icon");
    }

    let tag_names: Vec<String> = link.tags.iter().map(|t| t.name.clone()).collect();
    let input = LinkInput {
        url: link.url.clone(),
        normalized_url: String::new(),
        host: link.host.clone(),
        title: title.clone(),
        description: description.clone(),
        note: link.note.clone(),
        icon_path: icon_path.clone(),
        ..Default::default()
    };
    let search = compute_search_text(&input, &tag_names);
    let sort = pinyin_util::sort_key(&title, &link.host);
    conn.execute(
        "UPDATE links SET title=?1, description=?2, icon_path=?3, search_text=?4,
            sort_key=?5, updated_at=?6 WHERE id=?7",
        params![title, description, icon_path, search, sort, now(), id],
    )
    .map_err(|e| e.to_string())?;
    Ok(preserved)
}

pub fn delete_link(conn: &Connection, id: i64) -> Result<bool, String> {
    let n = conn
        .execute("DELETE FROM links WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    if n > 0 {
        delete_orphan_tags(conn)?;
    }
    Ok(n > 0)
}

pub fn record_visit(conn: &Connection, id: i64) -> Result<bool, String> {
    let n = conn
        .execute(
            "UPDATE links SET click_count = click_count + 1, last_opened_at = ?1 WHERE id = ?2",
            params![now(), id],
        )
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

pub fn set_icon(
    conn: &Connection,
    id: i64,
    icon_path: Option<&str>,
    source: &str,
) -> Result<Option<Link>, String> {
    let n = conn
        .execute(
            "UPDATE links SET icon_path = ?1, icon_source = ?2, updated_at = ?3 WHERE id = ?4",
            params![icon_path, source, now(), id],
        )
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(None);
    }
    get_link(conn, id)
}

pub fn list_tags(conn: &Connection, query: &str) -> Result<Vec<Tag>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT t.id, t.name, t.pinyin, t.initials, t.group_key, t.group_override,
                    COUNT(lt.link_id) AS count
             FROM tags t JOIN link_tags lt ON lt.tag_id = t.id
             GROUP BY t.id
             ORDER BY CASE COALESCE(t.group_override, t.group_key)
                        WHEN '@' THEN 0 WHEN '#' THEN 2 ELSE 1 END,
                      COALESCE(t.group_override, t.group_key), t.pinyin, t.name",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], tag_from_row)
        .map_err(|e| e.to_string())?;
    let tags: Vec<Tag> = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Ok(tags);
    }
    Ok(tags
        .into_iter()
        .filter(|t| {
            t.name.to_lowercase().contains(&q) || t.pinyin.contains(&q) || t.initials.contains(&q)
        })
        .collect())
}

fn refresh_search_for_tag(conn: &Connection, tag_id: i64) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT link_id FROM link_tags WHERE tag_id = ?1")
        .map_err(|e| e.to_string())?;
    let ids: Vec<i64> = stmt
        .query_map(params![tag_id], |r| r.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    for link_id in ids {
        if let Some(link) = get_link(conn, link_id)? {
            let tag_names: Vec<String> = link.tags.iter().map(|t| t.name.clone()).collect();
            let input = LinkInput {
                url: link.url.clone(),
                host: link.host.clone(),
                title: link.title.clone(),
                description: link.description.clone(),
                note: link.note.clone(),
                ..Default::default()
            };
            let search = compute_search_text(&input, &tag_names);
            conn.execute(
                "UPDATE links SET search_text = ?1 WHERE id = ?2",
                params![search, link_id],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Rename a tag; renaming onto an existing tag merges into it.
/// `group_override`: Some(Some("X")) set, Some(None) clear, None keep.
pub fn update_tag(
    conn: &mut Connection,
    id: i64,
    new_name: Option<&str>,
    group_override: Option<Option<String>>,
) -> Result<Tag, String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut effective_id = id;
    if let Some(raw) = new_name {
        let name = normalize_tag_name(raw).ok_or("标签名无效")?;
        let lower = name.to_lowercase();
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM tags WHERE name_lower = ?1 AND id != ?2",
                params![lower, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(other_id) = existing {
            // Merge: move links, drop the old tag.
            tx.execute(
                "INSERT OR IGNORE INTO link_tags (link_id, tag_id)
                 SELECT link_id, ?1 FROM link_tags WHERE tag_id = ?2",
                params![other_id, id],
            )
            .map_err(|e| e.to_string())?;
            tx.execute("DELETE FROM tags WHERE id = ?1", params![id])
                .map_err(|e| e.to_string())?;
            effective_id = other_id;
            refresh_search_for_tag(&tx, effective_id)?;
        } else {
            let (pinyin, initials) = pinyin_util::pinyin_parts(&name);
            let changed = tx
                .execute(
                    "UPDATE tags SET name=?1, name_lower=?2, pinyin=?3, initials=?4, group_key=?5
                     WHERE id=?6",
                    params![
                        name,
                        lower,
                        pinyin,
                        initials,
                        pinyin_util::group_key(&name),
                        id
                    ],
                )
                .map_err(|e| e.to_string())?;
            if changed == 0 {
                return Err("标签不存在".into());
            }
            refresh_search_for_tag(&tx, id)?;
        }
    }
    if let Some(override_value) = group_override {
        if let Some(ref g) = override_value {
            let valid = g == "@"
                || g == "#"
                || (g.len() == 1 && g.chars().next().unwrap().is_ascii_uppercase());
            if !valid {
                return Err("分组只能是 A-Z、@ 或 #".into());
            }
        }
        tx.execute(
            "UPDATE tags SET group_override = ?1 WHERE id = ?2",
            params![override_value, effective_id],
        )
        .map_err(|e| e.to_string())?;
    }
    let tag = tx
        .query_row(
            "SELECT t.id, t.name, t.pinyin, t.initials, t.group_key, t.group_override,
                    (SELECT COUNT(*) FROM link_tags lt WHERE lt.tag_id = t.id) AS count
             FROM tags t WHERE t.id = ?1",
            params![effective_id],
            tag_from_row,
        )
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or("标签不存在")?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(tag)
}

pub fn delete_tag(conn: &mut Connection, id: i64) -> Result<bool, String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    // Refresh search text of affected links after removal.
    let mut stmt = tx
        .prepare("SELECT link_id FROM link_tags WHERE tag_id = ?1")
        .map_err(|e| e.to_string())?;
    let link_ids: Vec<i64> = stmt
        .query_map(params![id], |r| r.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    let n = tx
        .execute("DELETE FROM tags WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    for link_id in link_ids {
        if let Some(link) = get_link(&tx, link_id)? {
            let tag_names: Vec<String> = link.tags.iter().map(|t| t.name.clone()).collect();
            let input = LinkInput {
                url: link.url.clone(),
                host: link.host.clone(),
                title: link.title.clone(),
                description: link.description.clone(),
                note: link.note.clone(),
                ..Default::default()
            };
            let search = compute_search_text(&input, &tag_names);
            tx.execute(
                "UPDATE links SET search_text = ?1 WHERE id = ?2",
                params![search, link_id],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(n > 0)
}

pub fn all_links(conn: &Connection) -> Result<Vec<Link>, String> {
    let (links, _) = list_links(conn, "", &[], "recent", i64::MAX / 2, 0)?;
    Ok(links)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> Connection {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("mezn-url-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        open_db(&dir).unwrap()
    }

    fn sample_input() -> LinkInput {
        LinkInput {
            url: "https://example.com/".into(),
            normalized_url: "https://example.com/".into(),
            host: "example.com".into(),
            title: "网络工具箱".into(),
            description: "常用工具集合".into(),
            note: "账号在密码管理器里，备用域名 example.org".into(),
            icon_path: None,
            title_source: "auto".into(),
            description_source: "manual".into(),
            icon_source: "manual".into(),
            pinned: false,
            tag_names: vec!["工具".into(), "@常用工具".into()],
        }
    }

    #[test]
    fn crud_search_and_note() {
        let mut conn = test_db();
        let link = create_link(&mut conn, &sample_input()).unwrap();
        assert_eq!(link.tags.len(), 2);
        let groups: Vec<&str> = link.tags.iter().map(|t| t.group.as_str()).collect();
        assert!(groups.contains(&"G"));
        assert!(groups.contains(&"@"));

        for q in [
            "工具",
            "gongju",
            "gj",
            "wangluo",
            "密码管理器",
            "mimaguanliqi",
        ] {
            let (found, total) = list_links(&conn, q, &[], "smart", 10, 0).unwrap();
            assert_eq!(total, 1, "query {q} should match");
            assert_eq!(found[0].id, link.id);
        }
        // Multi-token AND: both must match.
        let (_, total) = list_links(&conn, "工具 example", &[], "smart", 10, 0).unwrap();
        assert_eq!(total, 1);
        let (_, total) = list_links(&conn, "工具 nonexistent", &[], "smart", 10, 0).unwrap();
        assert_eq!(total, 0);

        // Tag filter: any selected tag matches.
        let tag_ids: Vec<i64> = link.tags.iter().map(|t| t.id).collect();
        let (_, total) = list_links(&conn, "", &tag_ids, "smart", 10, 0).unwrap();
        assert_eq!(total, 1);

        assert!(record_visit(&conn, link.id).unwrap());
        let after = get_link(&conn, link.id).unwrap().unwrap();
        assert_eq!(after.click_count, 1);
        assert!(after.last_opened_at.is_some());
    }

    #[test]
    fn tag_filter_is_or_and_orphan_tags_are_removed() {
        let mut conn = test_db();
        let mk = |conn: &mut Connection, url: &str, tags: Vec<&str>| {
            let mut input = sample_input();
            input.url = url.into();
            input.normalized_url = url.into();
            input.tag_names = tags.into_iter().map(String::from).collect();
            create_link(conn, &input).unwrap()
        };
        let a = mk(&mut conn, "https://a.example.com/", vec!["工具"]);
        mk(&mut conn, "https://b.example.com/", vec!["动画"]);
        mk(&mut conn, "https://c.example.com/", vec!["工具", "动画"]);
        let tags = list_tags(&conn, "").unwrap();
        assert_eq!(tags.len(), 2);
        let ids: Vec<i64> = tags.iter().map(|t| t.id).collect();
        // OR: all three links match at least one selected tag.
        let (_, total) = list_links(&conn, "", &ids, "smart", 10, 0).unwrap();
        assert_eq!(total, 3);

        // Removing the last use of a tag removes the tag itself.
        let mut input = sample_input();
        input.url = a.url.clone();
        input.normalized_url = a.url.clone();
        input.tag_names = vec![];
        update_link(&mut conn, a.id, &input).unwrap();
        let names: Vec<String> = list_tags(&conn, "")
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert!(names.contains(&"工具".to_string())); // still used by c
                                                      // Deleting links drops their now-unused tags too.
        let (links, _) = list_links(&conn, "", &[], "smart", 10, 0).unwrap();
        for link in links {
            delete_link(&conn, link.id).unwrap();
        }
        assert!(list_tags(&conn, "").unwrap().is_empty());
        // A pre-existing orphan row is hidden from the list.
        conn.execute(
            "INSERT INTO tags (name, name_lower, pinyin, initials, group_key)
             VALUES ('测试工具', '测试工具', 'ceshigongju', 'csgj', 'C')",
            [],
        )
        .unwrap();
        assert!(list_tags(&conn, "").unwrap().is_empty());
    }

    #[test]
    fn refresh_never_overwrites_manual() {
        let mut conn = test_db();
        let link = create_link(&mut conn, &sample_input()).unwrap();
        // title=auto, description=manual, icon=manual in the fixture.
        let preserved = apply_refresh(
            &conn,
            link.id,
            Some("新标题"),
            Some("新描述不应覆盖"),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.png"),
        )
        .unwrap();
        assert!(preserved.contains(&"description"));
        assert!(preserved.contains(&"icon"));
        let after = get_link(&conn, link.id).unwrap().unwrap();
        assert_eq!(after.title, "新标题");
        assert_eq!(after.description, "常用工具集合");
        assert_eq!(after.icon_path, None);
        assert_eq!(after.note, "账号在密码管理器里，备用域名 example.org");
    }

    #[test]
    fn tag_rename_merge_and_override() {
        let mut conn = test_db();
        let link = create_link(&mut conn, &sample_input()).unwrap();
        let tool_tag = link.tags.iter().find(|t| t.name == "工具").unwrap().clone();
        // Override group (polyphone fix), rename keeps override.
        let updated = update_tag(&mut conn, tool_tag.id, None, Some(Some("X".into()))).unwrap();
        assert_eq!(updated.group, "X");
        let renamed = update_tag(&mut conn, tool_tag.id, Some("实用工具"), None).unwrap();
        assert_eq!(renamed.group, "X");
        assert_eq!(renamed.pinyin, "shiyonggongju");
        // Rename onto existing tag merges.
        let merged = update_tag(&mut conn, tool_tag.id, Some("@常用工具"), None).unwrap();
        assert_eq!(merged.name, "@常用工具");
        let after = get_link(&conn, link.id).unwrap().unwrap();
        assert_eq!(after.tags.len(), 1);
    }
}
