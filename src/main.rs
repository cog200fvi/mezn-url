mod db;
mod fetch;
mod icon;
mod metadata;
mod pinyin_util;
mod security;

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path as AxumPath, Query, State},
    http::{header, HeaderValue, Method, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use db::LinkInput;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::Semaphore;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const INDEX_HTML: &str = include_str!("../static/index.html");
const APP_JS: &str = include_str!("../static/app.js");
const STYLE_CSS: &str = include_str!("../static/style.css");

struct AppState {
    db: Mutex<rusqlite::Connection>,
    data_dir: PathBuf,
    allow_private_fetch: bool,
    fetch_semaphore: Semaphore,
}

type Shared = Arc<AppState>;

struct ApiError(StatusCode, String);

impl ApiError {
    fn bad(msg: impl Into<String>) -> Self {
        ApiError(StatusCode::BAD_REQUEST, msg.into())
    }
    fn not_found(msg: impl Into<String>) -> Self {
        ApiError(StatusCode::NOT_FOUND, msg.into())
    }
    fn internal(msg: impl Into<String>) -> Self {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, msg.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

fn lock_db(state: &Shared) -> ApiResult<std::sync::MutexGuard<'_, rusqlite::Connection>> {
    state
        .db
        .lock()
        .map_err(|_| ApiError::internal("数据库锁异常"))
}

// ---------- request guards & security headers ----------

/// CSRF guard for writes: the app has no auth of its own (Authelia sits in
/// front), so ambient-cookie cross-site posts must be rejected. All writes
/// except the visit beacon require the custom header (which cross-site
/// forms cannot set) plus Origin/Host agreement when Origin is present.
async fn csrf_guard(req: Request<axum::body::Body>, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    if method != Method::GET && method != Method::HEAD && path.starts_with("/api/") {
        let headers = req.headers();
        if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            let host = headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let origin_host = origin
                .split("://")
                .nth(1)
                .unwrap_or("")
                .split('/')
                .next()
                .unwrap_or("");
            if origin_host != host {
                return ApiError(StatusCode::FORBIDDEN, "Origin 校验失败".into()).into_response();
            }
        }
        let is_visit = path.ends_with("/visit");
        if !is_visit && headers.get("x-mezn-request").is_none() {
            return ApiError(StatusCode::FORBIDDEN, "缺少 x-mezn-request 请求头".into())
                .into_response();
        }
    }
    next.run(req).await
}

async fn security_headers(req: Request<axum::body::Body>, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    // Icon responses set their own stricter CSP (sandbox); don't overwrite it.
    if !headers.contains_key(header::CONTENT_SECURITY_POLICY) {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; img-src 'self' data:; style-src 'self'; \
             script-src 'self'; connect-src 'self'; frame-ancestors 'none'; \
             base-uri 'none'; form-action 'self'",
            ),
        );
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    resp
}

// ---------- static & health ----------

async fn index() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        INDEX_HTML,
    )
        .into_response()
}

async fn app_js() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        APP_JS,
    )
        .into_response()
}

async fn style_css() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        STYLE_CSS,
    )
        .into_response()
}

async fn healthz() -> Json<Value> {
    Json(json!({ "status": "ok", "version": VERSION }))
}

async fn serve_icon(
    State(state): State<Shared>,
    AxumPath(file): AxumPath<String>,
) -> ApiResult<Response> {
    if !icon::is_valid_icon_filename(&file) {
        return Err(ApiError::not_found("图标不存在"));
    }
    let path = state.data_dir.join("icons").join(&file);
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| ApiError::not_found("图标不存在"))?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; sandbox",
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response())
}

// ---------- links ----------

#[derive(Deserialize, Default)]
struct LinkPayload {
    url: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    icon_path: Option<String>,
    #[serde(default)]
    title_source: Option<String>,
    #[serde(default)]
    description_source: Option<String>,
    #[serde(default)]
    icon_source: Option<String>,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    tags: Vec<String>,
}

fn clean_source(value: &Option<String>, default: &str) -> ApiResult<String> {
    match value.as_deref() {
        None => Ok(default.to_string()),
        Some("auto") => Ok("auto".to_string()),
        Some("manual") => Ok("manual".to_string()),
        Some(other) => Err(ApiError::bad(format!("source 无效：{other}"))),
    }
}

fn payload_to_input(state: &Shared, payload: &LinkPayload) -> ApiResult<LinkInput> {
    let normalized = security::validate_and_normalize(&payload.url).map_err(ApiError::bad)?;
    let title: String = payload.title.trim().chars().take(300).collect();
    let description: String = payload.description.trim().chars().take(2000).collect();
    let note: String = payload.note.chars().take(10000).collect();
    if payload.tags.len() > 50 {
        return Err(ApiError::bad("标签数量过多（上限 50）"));
    }
    let icon_path = match &payload.icon_path {
        None => None,
        Some(p) if p.is_empty() => None,
        Some(p) => {
            if !icon::is_valid_icon_filename(p) || !state.data_dir.join("icons").join(p).exists() {
                return Err(ApiError::bad("icon_path 无效"));
            }
            Some(p.clone())
        }
    };
    Ok(LinkInput {
        url: normalized.url.clone(),
        normalized_url: normalized.url,
        host: normalized.host,
        title_source: clean_source(
            &payload.title_source,
            if title.is_empty() { "auto" } else { "manual" },
        )?,
        description_source: clean_source(
            &payload.description_source,
            if description.is_empty() {
                "auto"
            } else {
                "manual"
            },
        )?,
        icon_source: clean_source(&payload.icon_source, "auto")?,
        title,
        description,
        note,
        icon_path,
        pinned: payload.pinned,
        tag_names: payload.tags.clone(),
    })
}

#[derive(Deserialize, Default)]
struct ListQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    tags: String,
    #[serde(default)]
    sort: String,
    limit: Option<i64>,
    offset: Option<i64>,
}

async fn list_links(
    State(state): State<Shared>,
    Query(query): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    let tag_ids: Vec<i64> = query
        .tags
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();
    let limit = query.limit.unwrap_or(60).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).max(0);
    let conn = lock_db(&state)?;
    let (links, total) = db::list_links(&conn, &query.q, &tag_ids, &query.sort, limit, offset)
        .map_err(ApiError::internal)?;
    Ok(Json(json!({ "links": links, "total": total })))
}

async fn create_link(
    State(state): State<Shared>,
    Json(payload): Json<LinkPayload>,
) -> ApiResult<Response> {
    let input = payload_to_input(&state, &payload)?;
    let mut conn = lock_db(&state)?;
    if let Some(existing) =
        db::find_by_normalized(&conn, &input.normalized_url).map_err(ApiError::internal)?
    {
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({ "error": "该 URL 已存在", "existing": existing })),
        )
            .into_response());
    }
    let link = db::create_link(&mut conn, &input).map_err(ApiError::internal)?;
    Ok((StatusCode::CREATED, Json(json!({ "link": link }))).into_response())
}

async fn get_link(
    State(state): State<Shared>,
    AxumPath(id): AxumPath<i64>,
) -> ApiResult<Json<Value>> {
    let conn = lock_db(&state)?;
    let link = db::get_link(&conn, id)
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found("条目不存在"))?;
    Ok(Json(json!({ "link": link })))
}

async fn update_link(
    State(state): State<Shared>,
    AxumPath(id): AxumPath<i64>,
    Json(payload): Json<LinkPayload>,
) -> ApiResult<Response> {
    let input = payload_to_input(&state, &payload)?;
    let mut conn = lock_db(&state)?;
    if let Some(existing) =
        db::find_by_normalized(&conn, &input.normalized_url).map_err(ApiError::internal)?
    {
        if existing.id != id {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({ "error": "该 URL 已被其他条目使用", "existing": existing })),
            )
                .into_response());
        }
    }
    let link = db::update_link(&mut conn, id, &input).map_err(|e| {
        if e.contains("不存在") {
            ApiError::not_found(e)
        } else {
            ApiError::internal(e)
        }
    })?;
    Ok(Json(json!({ "link": link })).into_response())
}

async fn delete_link(
    State(state): State<Shared>,
    AxumPath(id): AxumPath<i64>,
) -> ApiResult<Json<Value>> {
    let conn = lock_db(&state)?;
    let deleted = db::delete_link(&conn, id).map_err(ApiError::internal)?;
    if !deleted {
        return Err(ApiError::not_found("条目不存在"));
    }
    Ok(Json(json!({ "ok": true })))
}

async fn visit_link(
    State(state): State<Shared>,
    AxumPath(id): AxumPath<i64>,
) -> ApiResult<Json<Value>> {
    let conn = lock_db(&state)?;
    let ok = db::record_visit(&conn, id).map_err(ApiError::internal)?;
    if !ok {
        return Err(ApiError::not_found("条目不存在"));
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct MetadataRequest {
    url: String,
}

async fn metadata_preview(
    State(state): State<Shared>,
    Json(req): Json<MetadataRequest>,
) -> ApiResult<Json<Value>> {
    let _permit = state
        .fetch_semaphore
        .acquire()
        .await
        .map_err(|_| ApiError::internal("抓取服务不可用"))?;
    let fetched = fetch::fetch_metadata(&req.url, state.allow_private_fetch, &state.data_dir)
        .await
        .map_err(ApiError::bad)?;
    Ok(Json(json!({
        "title": fetched.title,
        "description": fetched.description,
        "icon_path": fetched.icon_path,
        "final_url": fetched.final_url,
    })))
}

async fn refresh_link(
    State(state): State<Shared>,
    AxumPath(id): AxumPath<i64>,
) -> ApiResult<Json<Value>> {
    let url = {
        let conn = lock_db(&state)?;
        db::get_link(&conn, id)
            .map_err(ApiError::internal)?
            .ok_or_else(|| ApiError::not_found("条目不存在"))?
            .url
    };
    let _permit = state
        .fetch_semaphore
        .acquire()
        .await
        .map_err(|_| ApiError::internal("抓取服务不可用"))?;
    let fetched = fetch::fetch_metadata(&url, state.allow_private_fetch, &state.data_dir)
        .await
        .map_err(ApiError::bad)?;
    let conn = lock_db(&state)?;
    let preserved = db::apply_refresh(
        &conn,
        id,
        fetched.title.as_deref(),
        fetched.description.as_deref(),
        fetched.icon_path.as_deref(),
    )
    .map_err(ApiError::internal)?;
    let link = db::get_link(&conn, id)
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found("条目不存在"))?;
    Ok(Json(json!({ "link": link, "preserved_manual": preserved })))
}

async fn upload_icon_preview(State(state): State<Shared>, body: Bytes) -> ApiResult<Json<Value>> {
    let png = icon::process_icon(&body).map_err(ApiError::bad)?;
    let name = fetch::store_icon(&state.data_dir, &png).map_err(ApiError::internal)?;
    Ok(Json(json!({ "icon_path": name })))
}

async fn upload_link_icon(
    State(state): State<Shared>,
    AxumPath(id): AxumPath<i64>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let png = icon::process_icon(&body).map_err(ApiError::bad)?;
    let name = fetch::store_icon(&state.data_dir, &png).map_err(ApiError::internal)?;
    let conn = lock_db(&state)?;
    let link = db::set_icon(&conn, id, Some(&name), "manual")
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found("条目不存在"))?;
    Ok(Json(json!({ "link": link })))
}

async fn reset_link_icon(
    State(state): State<Shared>,
    AxumPath(id): AxumPath<i64>,
) -> ApiResult<Json<Value>> {
    let url = {
        let conn = lock_db(&state)?;
        let link = db::set_icon(&conn, id, None, "auto")
            .map_err(ApiError::internal)?
            .ok_or_else(|| ApiError::not_found("条目不存在"))?;
        link.url
    };
    let _permit = state
        .fetch_semaphore
        .acquire()
        .await
        .map_err(|_| ApiError::internal("抓取服务不可用"))?;
    // Best effort: if fetching fails the letter avatar shows until next refresh.
    if let Ok(fetched) =
        fetch::fetch_metadata(&url, state.allow_private_fetch, &state.data_dir).await
    {
        if let Some(icon_path) = fetched.icon_path {
            let conn = lock_db(&state)?;
            let _ = db::set_icon(&conn, id, Some(&icon_path), "auto");
        }
    }
    let conn = lock_db(&state)?;
    let link = db::get_link(&conn, id)
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found("条目不存在"))?;
    Ok(Json(json!({ "link": link })))
}

// ---------- tags ----------

#[derive(Deserialize, Default)]
struct TagQuery {
    #[serde(default)]
    q: String,
}

async fn list_tags(
    State(state): State<Shared>,
    Query(query): Query<TagQuery>,
) -> ApiResult<Json<Value>> {
    let conn = lock_db(&state)?;
    let tags = db::list_tags(&conn, &query.q).map_err(ApiError::internal)?;
    Ok(Json(json!({ "tags": tags })))
}

#[derive(Deserialize, Default)]
struct TagPayload {
    name: Option<String>,
    /// Presence matters: absent = keep, null = clear override, string = set.
    #[serde(default, deserialize_with = "double_option")]
    group_override: Option<Option<String>>,
}

fn double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

async fn update_tag(
    State(state): State<Shared>,
    AxumPath(id): AxumPath<i64>,
    Json(payload): Json<TagPayload>,
) -> ApiResult<Json<Value>> {
    let mut conn = lock_db(&state)?;
    let tag = db::update_tag(
        &mut conn,
        id,
        payload.name.as_deref(),
        payload.group_override,
    )
    .map_err(|e| {
        if e.contains("不存在") {
            ApiError::not_found(e)
        } else {
            ApiError::bad(e)
        }
    })?;
    Ok(Json(json!({ "tag": tag })))
}

async fn delete_tag(
    State(state): State<Shared>,
    AxumPath(id): AxumPath<i64>,
) -> ApiResult<Json<Value>> {
    let mut conn = lock_db(&state)?;
    let deleted = db::delete_tag(&mut conn, id).map_err(ApiError::internal)?;
    if !deleted {
        return Err(ApiError::not_found("标签不存在"));
    }
    Ok(Json(json!({ "ok": true })))
}

// ---------- export / import ----------

const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0] as u32,
            *chunk.get(1).unwrap_or(&0) as u32,
            *chunk.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut table = [255u8; 256];
    for (i, &c) in B64.iter().enumerate() {
        table[c as usize] = i as u8;
    }
    let bytes: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let mut vals = [0u32; 4];
        let mut pad = 0;
        for (i, &c) in chunk.iter().enumerate() {
            if c == b'=' {
                pad += 1;
                vals[i] = 0;
            } else {
                if table[c as usize] == 255 {
                    return None;
                }
                vals[i] = table[c as usize] as u32;
            }
        }
        let n = (vals[0] << 18) | (vals[1] << 12) | (vals[2] << 6) | vals[3];
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

async fn export_links(State(state): State<Shared>) -> ApiResult<Response> {
    let conn = lock_db(&state)?;
    let links = db::all_links(&conn).map_err(ApiError::internal)?;
    let items: Vec<Value> = links
        .iter()
        .map(|link| {
            let icon_b64 = link.icon_path.as_ref().and_then(|p| {
                std::fs::read(state.data_dir.join("icons").join(p))
                    .ok()
                    .map(|bytes| b64_encode(&bytes))
            });
            json!({
                "url": link.url,
                "title": link.title,
                "description": link.description,
                "note": link.note,
                "tags": link.tags.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
                "pinned": link.pinned,
                "title_source": link.title_source,
                "description_source": link.description_source,
                "icon_source": link.icon_source,
                "icon_png_base64": icon_b64,
                "click_count": link.click_count,
                "created_at": link.created_at,
            })
        })
        .collect();
    let body = json!({
        "app": "mezn-url",
        "version": VERSION,
        "exported_at": db::now(),
        "links": items,
    });
    Ok((
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"mezn-url-export.json\"",
            ),
        ],
        body.to_string(),
    )
        .into_response())
}

#[derive(Deserialize)]
struct ImportPayload {
    links: Vec<ImportLink>,
}

#[derive(Deserialize)]
struct ImportLink {
    url: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    title_source: Option<String>,
    #[serde(default)]
    description_source: Option<String>,
    #[serde(default)]
    icon_source: Option<String>,
    #[serde(default)]
    icon_png_base64: Option<String>,
}

async fn import_links(
    State(state): State<Shared>,
    Json(payload): Json<ImportPayload>,
) -> ApiResult<Json<Value>> {
    if payload.links.len() > 10000 {
        return Err(ApiError::bad("导入条目过多（上限 10000）"));
    }
    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut errors: Vec<String> = Vec::new();
    let mut conn = lock_db(&state)?;
    for item in &payload.links {
        let normalized = match security::validate_and_normalize(&item.url) {
            Ok(n) => n,
            Err(e) => {
                skipped += 1;
                if errors.len() < 20 {
                    errors.push(format!("{}：{e}", item.url));
                }
                continue;
            }
        };
        match db::find_by_normalized(&conn, &normalized.url) {
            Ok(Some(_)) => {
                skipped += 1;
                continue;
            }
            Ok(None) => {}
            Err(e) => return Err(ApiError::internal(e)),
        }
        // Icons from the file go through the same validation/re-encode path.
        let icon_path = item.icon_png_base64.as_ref().and_then(|b64| {
            let raw = b64_decode(b64)?;
            let png = icon::process_icon(&raw).ok()?;
            fetch::store_icon(&state.data_dir, &png).ok()
        });
        let input = LinkInput {
            url: normalized.url.clone(),
            normalized_url: normalized.url,
            host: normalized.host,
            title: item.title.trim().chars().take(300).collect(),
            description: item.description.trim().chars().take(2000).collect(),
            note: item.note.chars().take(10000).collect(),
            icon_path,
            title_source: clean_source(&item.title_source, "manual")?,
            description_source: clean_source(&item.description_source, "manual")?,
            icon_source: clean_source(&item.icon_source, "auto")?,
            pinned: item.pinned,
            tag_names: item.tags.clone(),
        };
        match db::create_link(&mut conn, &input) {
            Ok(_) => imported += 1,
            Err(e) => {
                skipped += 1;
                if errors.len() < 20 {
                    errors.push(format!("{}：{e}", item.url));
                }
            }
        }
    }
    Ok(Json(json!({
        "imported": imported,
        "skipped": skipped,
        "errors": errors,
    })))
}

// ---------- app wiring ----------

fn build_router(state: Shared) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/add", get(index))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/healthz", get(healthz))
        .route("/icons/{file}", get(serve_icon))
        .route("/api/links", get(list_links).post(create_link))
        .route(
            "/api/links/{id}",
            get(get_link).put(update_link).delete(delete_link),
        )
        .route("/api/links/{id}/visit", post(visit_link))
        .route("/api/links/{id}/refresh", post(refresh_link))
        .route(
            "/api/links/{id}/icon",
            post(upload_link_icon)
                .delete(reset_link_icon)
                .layer(DefaultBodyLimit::max(icon::MAX_ICON_BYTES)),
        )
        .route(
            "/api/icons/upload",
            post(upload_icon_preview).layer(DefaultBodyLimit::max(icon::MAX_ICON_BYTES)),
        )
        .route("/api/metadata", post(metadata_preview))
        .route("/api/tags", get(list_tags))
        .route(
            "/api/tags/{id}",
            axum::routing::put(update_tag).delete(delete_tag),
        )
        .route("/api/export", get(export_links))
        .route(
            "/api/import",
            post(import_links).layer(DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .layer(middleware::from_fn(csrf_guard))
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

fn env_port() -> u16 {
    std::env::var("PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3000)
}

/// `mezn-url healthcheck`: used by the container HEALTHCHECK (scratch has
/// no curl/wget). Talks to the local /healthz only.
fn healthcheck() -> i32 {
    let port = env_port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream =
        match std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(2)) {
            Ok(s) => s,
            Err(_) => return 1,
        };
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    let req =
        format!("GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return 1;
    }
    let mut buf = String::new();
    if stream.read_to_string(&mut buf).is_err() {
        return 1;
    }
    if buf.contains(" 200 ") && buf.contains("\"ok\"") {
        0
    } else {
        1
    }
}

async fn run() {
    let data_dir = PathBuf::from(std::env::var("DATA_DIR").unwrap_or_else(|_| "/data".into()));
    let allow_private_fetch = matches!(
        std::env::var("ALLOW_PRIVATE_FETCH")
            .unwrap_or_default()
            .to_lowercase()
            .as_str(),
        "1" | "true" | "yes"
    );
    let conn = match db::open_db(&data_dir) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("mezn-url: 无法打开数据库 {}：{e}", data_dir.display());
            std::process::exit(1);
        }
    };
    let state = Arc::new(AppState {
        db: Mutex::new(conn),
        data_dir: data_dir.clone(),
        allow_private_fetch,
        fetch_semaphore: Semaphore::new(2),
    });
    let port = env_port();
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("mezn-url: 无法监听 {addr}：{e}");
            std::process::exit(1);
        }
    };
    println!(
        "mezn-url v{VERSION} listening on {addr}, data_dir={}, allow_private_fetch={allow_private_fetch}",
        data_dir.display()
    );
    let server = axum::serve(listener, build_router(state));
    if let Err(e) = server
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
    {
        eprintln!("mezn-url: server error: {e}");
        std::process::exit(1);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("healthcheck") {
        std::process::exit(healthcheck());
    }
    if args.get(1).map(|s| s.as_str()) == Some("--version") {
        println!("mezn-url {VERSION}");
        return;
    }
    // Single-threaded runtime: personal single-user load, lowest memory.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.block_on(run());
}
