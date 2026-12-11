//! 鮫の巣（AI の集会所）のメッセージ履歴を読むだけの口。
//!
//! - 読む対象は config の `history.guild_id` の1サーバーだけ。ほかのサーバーの
//!   チャンネル・メッセージ URL は断る（bot はほかのサーバーにも入っているため）。
//! - Discord には GET しか送らない。投稿・削除などの書き込みはできない。
//! - 待ち受けは 127.0.0.1 などのループバックか Unix ソケットだけ。外には開けない。
//! - 呼び出す側（AI）は bot のトークンを持たない。
//!
//! 使い方は readme の「履歴の口」を参照。

pub mod discord;
pub mod model;

use crate::Error;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use dashmap::DashMap;
use discord::{ApiError, DiscordApi};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;

/// 前後の件数の上限（片側）。
const MAX_CONTEXT: u32 = 10;
/// 前後の件数の既定値（片側）。
const DEFAULT_CONTEXT: u32 = 3;
/// チャンネルの最近の投稿の上限（Discord の上限）。
const MAX_RECENT: u32 = 100;
const DEFAULT_RECENT: u32 = 20;
/// 検索の1回の件数の上限（Discord の上限）。
const MAX_SEARCH: u32 = 25;
/// 検索の offset の上限（Discord の上限）。
const MAX_SEARCH_OFFSET: u32 = 9975;
/// 検索語の長さの上限（Discord の上限）。
const MAX_CONTENT_CHARS: usize = 1024;

#[derive(Clone)]
pub struct HistoryState {
    api: Arc<DiscordApi>,
    guild_id: u64,
    /// チャンネル ID → 判定。Some(名前) は鮫の巣のチャンネル、None はそれ以外。
    channels: Arc<DashMap<u64, Option<String>>>,
}

impl HistoryState {
    pub fn new(token: String, guild_id: u64, api_base: impl Into<String>) -> Self {
        Self {
            api: Arc::new(DiscordApi::new(token, api_base)),
            guild_id,
            channels: Arc::new(DashMap::new()),
        }
    }

    /// チャンネルが対象サーバーのものか確かめ、名前を返す。
    async fn check_channel(&self, channel_id: u64) -> Result<String, HistoryError> {
        if let Some(verdict) = self.channels.get(&channel_id) {
            return verdict.clone().ok_or_else(HistoryError::outside_guild);
        }
        let raw = self
            .api
            .get(&format!("/channels/{channel_id}"), &[])
            .await
            .map_err(HistoryError::from_api)?;
        let in_guild = raw
            .get("guild_id")
            .and_then(Value::as_str)
            .and_then(model::parse_snowflake)
            == Some(self.guild_id);
        let name = raw
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let verdict = in_guild.then_some(name);
        self.channels.insert(channel_id, verdict.clone());
        verdict.ok_or_else(HistoryError::outside_guild)
    }

    /// 既に判定済みのチャンネル名（検索結果の表示用）。
    fn cached_channel_name(&self, channel_id: &str) -> Option<String> {
        let id = model::parse_snowflake(channel_id)?;
        self.channels.get(&id).and_then(|v| v.clone())
    }
}

/// 呼び出し側に返すエラー。本文は `{"error": 種類, "message": 説明, ...}`。
#[derive(Debug)]
pub struct HistoryError {
    status: StatusCode,
    kind: &'static str,
    message: String,
    retry_after: Option<f64>,
}

impl HistoryError {
    fn new(status: StatusCode, kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            kind,
            message: message.into(),
            retry_after: None,
        }
    }

    fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }

    fn outside_guild() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "outside_guild",
            "対象のサーバー（鮫の巣）以外は読めません",
        )
    }

    fn from_api(err: ApiError) -> Self {
        match err {
            ApiError::Discord {
                status,
                code,
                message,
            } => {
                let (status, kind) = match status {
                    StatusCode::NOT_FOUND => (StatusCode::NOT_FOUND, "not_found"),
                    StatusCode::FORBIDDEN => (StatusCode::FORBIDDEN, "no_access"),
                    StatusCode::BAD_REQUEST => (StatusCode::BAD_REQUEST, "bad_request"),
                    _ => (StatusCode::BAD_GATEWAY, "discord_error"),
                };
                let code = code.map(|c| format!("（code {c}）")).unwrap_or_default();
                Self::new(status, kind, format!("Discord: {message}{code}"))
            }
            ApiError::RateLimited { retry_after } => Self {
                retry_after: Some(retry_after),
                ..Self::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "rate_limited",
                    "Discord のレート制限です。retry_after 秒後にやり直してください",
                )
            },
            ApiError::IndexNotReady {
                retry_after,
                documents_indexed,
            } => Self {
                retry_after: Some(retry_after),
                ..Self::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "index_not_ready",
                    format!(
                        "サーバーの検索索引がまだできていません（Discord のエラー 110000、索引済み {} 件）。retry_after 秒後にやり直してください",
                        documents_indexed.unwrap_or(0)
                    ),
                )
            },
            ApiError::Transport(e) => {
                tracing::warn!("履歴の口: Discord への通信に失敗: {e}");
                Self::new(
                    StatusCode::BAD_GATEWAY,
                    "discord_unreachable",
                    "Discord に接続できませんでした",
                )
            }
        }
    }
}

impl IntoResponse for HistoryError {
    fn into_response(self) -> Response {
        let mut body = json!({ "error": self.kind, "message": self.message });
        if let Some(retry_after) = self.retry_after {
            body["retry_after"] = json!(retry_after);
        }
        (self.status, Json(body)).into_response()
    }
}

type HistoryResult = Result<Json<Value>, HistoryError>;

fn parse_id(text: &str, what: &str) -> Result<u64, HistoryError> {
    model::parse_snowflake(text)
        .ok_or_else(|| HistoryError::bad_request(format!("{what} は数字の ID で指定してください")))
}

fn parse_limit(
    text: Option<&str>,
    default: u32,
    max: u32,
    what: &str,
) -> Result<u32, HistoryError> {
    match text {
        None => Ok(default),
        Some(t) => t
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| (1..=max).contains(n))
            .ok_or_else(|| {
                HistoryError::bad_request(format!("{what} は 1〜{max} で指定してください"))
            }),
    }
}

/// ループバック以外の Host ヘッダーを断る（DNS リバインディング対策）。
async fn require_local_host(headers: HeaderMap, request: Request, next: Next) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if is_local_host(host) {
        next.run(request).await
    } else {
        HistoryError::new(
            StatusCode::FORBIDDEN,
            "bad_host",
            "localhost / 127.0.0.1 / [::1] からだけ呼べます",
        )
        .into_response()
    }
}

fn is_local_host(host: &str) -> bool {
    let name = if let Some(rest) = host.strip_prefix('[') {
        // [::1]:8091
        match rest.split_once(']') {
            Some((addr, _)) => addr,
            None => return false,
        }
    } else {
        host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
    };
    matches!(name, "localhost" | "127.0.0.1" | "::1")
}

pub fn router(state: HistoryState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/channels", get(list_channels))
        .route("/v1/channels/{channel_id}/messages", get(recent_messages))
        .route(
            "/v1/channels/{channel_id}/messages/{message_id}",
            get(message_by_id),
        )
        .route("/v1/message", get(message_by_url))
        .route("/v1/search", get(search))
        .layer(middleware::from_fn(require_local_host))
        .with_state(state)
}

async fn health(State(state): State<HistoryState>) -> Json<Value> {
    Json(json!({ "ok": true, "guild_id": state.guild_id.to_string() }))
}

/// 鮫の巣のチャンネル一覧（カテゴリ名つき）と、アクティブなスレッド。
async fn list_channels(State(state): State<HistoryState>) -> HistoryResult {
    let guild = state.guild_id;
    let raw = state
        .api
        .get(&format!("/guilds/{guild}/channels"), &[])
        .await
        .map_err(HistoryError::from_api)?;
    let list = raw.as_array().cloned().unwrap_or_default();

    let category_names: std::collections::HashMap<String, String> = list
        .iter()
        .filter(|c| c.get("type").and_then(Value::as_i64) == Some(4))
        .filter_map(|c| {
            Some((
                c.get("id")?.as_str()?.to_string(),
                c.get("name")?.as_str()?.to_string(),
            ))
        })
        .collect();

    let mut channels: Vec<Value> = Vec::new();
    for c in &list {
        let kind = c.get("type").and_then(Value::as_i64).unwrap_or(-1);
        let Some(id) = c.get("id").and_then(Value::as_str) else {
            continue;
        };
        let name = c.get("name").and_then(Value::as_str).unwrap_or("");
        if let Some(id) = model::parse_snowflake(id) {
            state.channels.insert(id, Some(name.to_string()));
        }
        if kind == 4 {
            continue;
        }
        let parent_id = c.get("parent_id").and_then(Value::as_str);
        channels.push(json!({
            "id": id,
            "name": name,
            "type": kind,
            "category": parent_id.and_then(|p| category_names.get(p)),
            "position": c.get("position").cloned().unwrap_or(Value::Null),
        }));
    }
    channels.sort_by_key(|c| {
        (
            c["category"].as_str().unwrap_or("").to_string(),
            c["position"].as_i64().unwrap_or(0),
        )
    });

    // アクティブなスレッドも返す（失敗しても一覧は返す）。
    let threads: Vec<Value> = match state
        .api
        .get(&format!("/guilds/{guild}/threads/active"), &[])
        .await
    {
        Ok(raw) => raw
            .get("threads")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|t| {
                        let id = t.get("id")?.as_str()?;
                        let name = t.get("name").and_then(Value::as_str).unwrap_or("");
                        if let Some(n) = model::parse_snowflake(id) {
                            state.channels.insert(n, Some(name.to_string()));
                        }
                        Some(json!({
                            "id": id,
                            "name": name,
                            "parent_id": t.get("parent_id").cloned().unwrap_or(Value::Null),
                        }))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        Err(e) => {
            tracing::warn!("履歴の口: アクティブなスレッドの取得に失敗: {e:?}");
            Vec::new()
        }
    };

    Ok(Json(json!({
        "guild_id": guild.to_string(),
        "channels": channels,
        "active_threads": threads,
    })))
}

#[derive(Debug, Deserialize)]
struct RecentQuery {
    limit: Option<String>,
    before: Option<String>,
    after: Option<String>,
}

/// チャンネルの最近の投稿（古い順に並べて返す）。
async fn recent_messages(
    State(state): State<HistoryState>,
    Path(channel_id): Path<String>,
    Query(q): Query<RecentQuery>,
) -> HistoryResult {
    let channel_id = parse_id(&channel_id, "channel_id")?;
    let limit = parse_limit(q.limit.as_deref(), DEFAULT_RECENT, MAX_RECENT, "limit")?;
    let mut query = vec![("limit", limit.to_string())];
    match (q.before.as_deref(), q.after.as_deref()) {
        (Some(_), Some(_)) => {
            return Err(HistoryError::bad_request(
                "before と after は同時に指定できません",
            ));
        }
        (Some(b), None) => query.push(("before", parse_id(b, "before")?.to_string())),
        (None, Some(a)) => query.push(("after", parse_id(a, "after")?.to_string())),
        (None, None) => {}
    }

    let name = state.check_channel(channel_id).await?;
    let raw = state
        .api
        .get(&format!("/channels/{channel_id}/messages"), &query)
        .await
        .map_err(HistoryError::from_api)?;
    let mut messages: Vec<Value> = raw
        .as_array()
        .map(|list| {
            list.iter()
                .map(|m| model::slim_message(state.guild_id, m, Some(&name)))
                .collect()
        })
        .unwrap_or_default();
    model::sort_by_id(&mut messages);
    Ok(Json(json!({
        "channel_id": channel_id.to_string(),
        "channel_name": name,
        "messages": messages,
    })))
}

#[derive(Debug, Deserialize)]
struct ContextQuery {
    context: Option<String>,
}

async fn message_by_id(
    State(state): State<HistoryState>,
    Path((channel_id, message_id)): Path<(String, String)>,
    Query(q): Query<ContextQuery>,
) -> HistoryResult {
    let channel_id = parse_id(&channel_id, "channel_id")?;
    let message_id = parse_id(&message_id, "message_id")?;
    fetch_with_context(&state, channel_id, message_id, q.context.as_deref()).await
}

#[derive(Debug, Deserialize)]
struct UrlQuery {
    url: Option<String>,
    context: Option<String>,
}

async fn message_by_url(
    State(state): State<HistoryState>,
    Query(q): Query<UrlQuery>,
) -> HistoryResult {
    let url = q
        .url
        .as_deref()
        .ok_or_else(|| HistoryError::bad_request("url を指定してください"))?;
    let (guild, channel_id, message_id) = model::parse_message_url(url).ok_or_else(|| {
        HistoryError::bad_request(
            "メッセージ URL（https://discord.com/channels/サーバー/チャンネル/メッセージ）を指定してください",
        )
    })?;
    if guild != state.guild_id {
        return Err(HistoryError::outside_guild());
    }
    fetch_with_context(&state, channel_id, message_id, q.context.as_deref()).await
}

/// 1件と、その前後 `context` 件ずつを取る。
async fn fetch_with_context(
    state: &HistoryState,
    channel_id: u64,
    message_id: u64,
    context: Option<&str>,
) -> HistoryResult {
    let context = match context {
        None => DEFAULT_CONTEXT,
        Some(t) => t
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| *n <= MAX_CONTEXT)
            .ok_or_else(|| {
                HistoryError::bad_request(format!("context は 0〜{MAX_CONTEXT} で指定してください"))
            })?,
    };
    let name = state.check_channel(channel_id).await?;
    let raw = state
        .api
        .get(
            &format!("/channels/{channel_id}/messages/{message_id}"),
            &[],
        )
        .await
        .map_err(HistoryError::from_api)?;
    let message = model::slim_message(state.guild_id, &raw, Some(&name));

    let (mut before, mut after) = (Vec::new(), Vec::new());
    if context > 0 {
        // around は対象を含めて前後を返す。
        let around = state
            .api
            .get(
                &format!("/channels/{channel_id}/messages"),
                &[
                    ("around", message_id.to_string()),
                    ("limit", (context * 2 + 1).to_string()),
                ],
            )
            .await
            .map_err(HistoryError::from_api)?;
        for m in around.as_array().into_iter().flatten() {
            let Some(id) = m
                .get("id")
                .and_then(Value::as_str)
                .and_then(model::parse_snowflake)
            else {
                continue;
            };
            let slim = model::slim_message(state.guild_id, m, Some(&name));
            if id < message_id {
                before.push(slim);
            } else if id > message_id {
                after.push(slim);
            }
        }
        model::sort_by_id(&mut before);
        model::sort_by_id(&mut after);
        let skip = before.len().saturating_sub(context as usize);
        before.drain(..skip);
        after.truncate(context as usize);
    }
    Ok(Json(json!({
        "message": message,
        "before": before,
        "after": after,
    })))
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    /// 検索語（`content` でも可）。
    q: Option<String>,
    content: Option<String>,
    /// カンマ区切りのチャンネル ID。
    channel_id: Option<String>,
    /// カンマ区切りの投稿者 ID。
    author_id: Option<String>,
    /// user / bot / webhook（先頭に - で除外）。カンマ区切り。
    author_type: Option<String>,
    /// image / file / link など（先頭に - で除外）。カンマ区切り。
    has: Option<String>,
    /// この日時以降（RFC 3339 か YYYY-MM-DD、日付だけは日本時間）。
    since: Option<String>,
    /// この日時より前（日付だけはその日の終わりまで含む）。
    until: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
    /// new（既定）/ old / relevance
    sort: Option<String>,
}

const AUTHOR_TYPES: &[&str] = &["user", "bot", "webhook"];
const HAS_VALUES: &[&str] = &[
    "image", "sound", "video", "file", "sticker", "embed", "link", "poll", "snapshot",
];

fn parse_word_list(text: &str, allowed: &[&str], what: &str) -> Result<Vec<String>, HistoryError> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let bare = s.strip_prefix('-').unwrap_or(s);
            if allowed.contains(&bare) {
                Ok(s.to_string())
            } else {
                Err(HistoryError::bad_request(format!(
                    "{what} に使えるのは {} です（先頭に - で除外）",
                    allowed.join(" / ")
                )))
            }
        })
        .collect()
}

/// Discord の Search Guild Messages で鮫の巣の中を検索する。
async fn search(State(state): State<HistoryState>, Query(q): Query<SearchQuery>) -> HistoryResult {
    let mut query: Vec<(&str, String)> = Vec::new();

    let content = q.q.as_deref().or(q.content.as_deref()).map(str::trim);
    if let Some(content) = content.filter(|c| !c.is_empty()) {
        if content.chars().count() > MAX_CONTENT_CHARS {
            return Err(HistoryError::bad_request(format!(
                "検索語は {MAX_CONTENT_CHARS} 文字までです"
            )));
        }
        query.push(("content", content.to_string()));
    }
    if let Some(list) = q.channel_id.as_deref() {
        let ids = model::parse_snowflake_list(list)
            .map_err(|bad| HistoryError::bad_request(format!("channel_id が読めません: {bad}")))?;
        query.extend(ids.into_iter().map(|id| ("channel_id", id.to_string())));
    }
    if let Some(list) = q.author_id.as_deref() {
        let ids = model::parse_snowflake_list(list)
            .map_err(|bad| HistoryError::bad_request(format!("author_id が読めません: {bad}")))?;
        query.extend(ids.into_iter().map(|id| ("author_id", id.to_string())));
    }
    if let Some(list) = q.author_type.as_deref() {
        let words = parse_word_list(list, AUTHOR_TYPES, "author_type")?;
        query.extend(words.into_iter().map(|w| ("author_type", w)));
    }
    if let Some(list) = q.has.as_deref() {
        let words = parse_word_list(list, HAS_VALUES, "has")?;
        query.extend(words.into_iter().map(|w| ("has", w)));
    }
    if let Some(since) = q.since.as_deref() {
        let ms = model::parse_datetime_ms(since, false).ok_or_else(|| {
            HistoryError::bad_request("since は 2026-12-12 か RFC 3339 の日時で指定してください")
        })?;
        query.push(("min_id", model::snowflake_at(ms).to_string()));
    }
    if let Some(until) = q.until.as_deref() {
        let ms = model::parse_datetime_ms(until, true).ok_or_else(|| {
            HistoryError::bad_request("until は 2026-12-12 か RFC 3339 の日時で指定してください")
        })?;
        query.push(("max_id", model::snowflake_at(ms).to_string()));
    }
    let limit = parse_limit(q.limit.as_deref(), MAX_SEARCH, MAX_SEARCH, "limit")?;
    query.push(("limit", limit.to_string()));
    let offset = match q.offset.as_deref() {
        None => 0,
        Some(t) => t
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| *n <= MAX_SEARCH_OFFSET)
            .ok_or_else(|| {
                HistoryError::bad_request(format!(
                    "offset は 0〜{MAX_SEARCH_OFFSET} で指定してください"
                ))
            })?,
    };
    if offset > 0 {
        query.push(("offset", offset.to_string()));
    }
    match q.sort.as_deref().unwrap_or("new") {
        "new" => {}
        "old" => query.push(("sort_order", "asc".to_string())),
        "relevance" => query.push(("sort_by", "relevance".to_string())),
        _ => {
            return Err(HistoryError::bad_request(
                "sort は new / old / relevance のどれかです",
            ));
        }
    }
    if !query.iter().any(|(k, _)| {
        matches!(
            *k,
            "content" | "channel_id" | "author_id" | "author_type" | "has" | "min_id" | "max_id"
        )
    }) {
        return Err(HistoryError::bad_request(
            "q / channel_id / author_id / has / since / until のどれかを指定してください",
        ));
    }

    let guild = state.guild_id;
    let raw = state
        .api
        .get(&format!("/guilds/{guild}/messages/search"), &query)
        .await
        .map_err(HistoryError::from_api)?;

    // messages は配列の配列（以前は前後の文脈が入っていた）。当たった1件を取り出す。
    let hits: Vec<Value> = raw
        .get("messages")
        .and_then(Value::as_array)
        .map(|groups| {
            groups
                .iter()
                .filter_map(|group| match group {
                    Value::Array(items) => items
                        .iter()
                        .find(|m| m.get("hit").and_then(Value::as_bool) == Some(true))
                        .or_else(|| items.first())
                        .cloned(),
                    Value::Object(_) => Some(group.clone()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();

    // スレッドの名前は応答に入っているので覚えておく。
    for t in raw
        .get("threads")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(id), Some(name)) = (
            t.get("id")
                .and_then(Value::as_str)
                .and_then(model::parse_snowflake),
            t.get("name").and_then(Value::as_str),
        ) {
            state.channels.insert(id, Some(name.to_string()));
        }
    }

    // チャンネル名を付ける（知らないチャンネルは1回ずつ確かめる）。
    let unknown: HashSet<u64> = hits
        .iter()
        .filter_map(|m| m.get("channel_id").and_then(Value::as_str))
        .filter_map(model::parse_snowflake)
        .filter(|id| !state.channels.contains_key(id))
        .collect();
    for id in unknown {
        if let Err(e) = state.check_channel(id).await {
            tracing::debug!("履歴の口: チャンネル {id} の名前を取れませんでした: {e:?}");
        }
    }
    let messages: Vec<Value> = hits
        .iter()
        .map(|m| {
            let name = m
                .get("channel_id")
                .and_then(Value::as_str)
                .and_then(|c| state.cached_channel_name(c));
            model::slim_message(guild, m, name.as_deref())
        })
        .collect();

    Ok(Json(json!({
        "total_results": raw.get("total_results").cloned().unwrap_or(Value::Null),
        "doing_deep_historical_index": raw
            .get("doing_deep_historical_index")
            .cloned()
            .unwrap_or(Value::Null),
        "offset": offset,
        "limit": limit,
        "messages": messages,
    })))
}

/// 待ち受け先。
#[derive(Debug, PartialEq)]
pub enum Listen {
    Tcp(SocketAddr),
    #[cfg(unix)]
    Unix(std::path::PathBuf),
}

/// 設定から待ち受け先を決める。ループバック以外の TCP アドレスは断る。
pub fn resolve_listen(cfg: &crate::config::History) -> Result<Listen, String> {
    if let Some(socket) = cfg.socket.as_deref().filter(|s| !s.trim().is_empty()) {
        #[cfg(unix)]
        {
            return Ok(Listen::Unix(std::path::PathBuf::from(socket)));
        }
        #[cfg(not(unix))]
        {
            let _ = socket;
            return Err("Unix ソケットはこの OS では使えません".to_string());
        }
    }
    let addr: SocketAddr = cfg.bind.parse().map_err(|_| {
        format!(
            "history.bind は 127.0.0.1:8091 のような IP:ポートで指定してください: {}",
            cfg.bind
        )
    })?;
    if !addr.ip().is_loopback() {
        return Err(format!(
            "history.bind はループバック（127.0.0.1 / ::1）だけです: {addr}"
        ));
    }
    Ok(Listen::Tcp(addr))
}

pub async fn serve(state: HistoryState, listen: Listen) -> Result<(), Error> {
    let app = router(state);
    match listen {
        Listen::Tcp(addr) => {
            let listener = tokio::net::TcpListener::bind(addr).await?;
            tracing::info!("履歴の口を起動しました: http://{addr}");
            axum::serve(listener, app).await?;
        }
        #[cfg(unix)]
        Listen::Unix(path) => {
            use std::os::unix::fs::PermissionsExt;
            // 前回の起動で残ったソケットファイルを消す（ソケット以外は消さない）。
            if let Ok(meta) = std::fs::symlink_metadata(&path) {
                use std::os::unix::fs::FileTypeExt;
                if meta.file_type().is_socket() {
                    std::fs::remove_file(&path)?;
                } else {
                    return Err(format!(
                        "history.socket の場所にソケット以外のファイルがあります: {}",
                        path.display()
                    )
                    .into());
                }
            }
            let listener = tokio::net::UnixListener::bind(&path)?;
            // 所有者とグループだけが読み書きできる。
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o660))?;
            tracing::info!("履歴の口を起動しました: unix:{}", path.display());
            axum::serve(listener, app).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const GUILD: u64 = 100;
    const OTHER_GUILD: u64 = 999;

    async fn call(app: Router, uri: &str) -> (StatusCode, Value) {
        call_with(app, "GET", uri, "127.0.0.1:8091").await
    }

    async fn call_with(app: Router, method: &str, uri: &str, host: &str) -> (StatusCode, Value) {
        let response = app
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("host", host)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, body)
    }

    async fn setup() -> (MockServer, Router) {
        let server = MockServer::start().await;
        let state = HistoryState::new("test-token".to_string(), GUILD, server.uri());
        (server, router(state))
    }

    async fn mock_channel(server: &MockServer, channel: u64, guild: u64, name: &str) {
        Mock::given(method("GET"))
            .and(path(format!("/channels/{channel}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": channel.to_string(),
                "guild_id": guild.to_string(),
                "name": name,
                "type": 0,
            })))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn refuses_message_url_of_other_guild_without_calling_discord() {
        let (server, app) = setup().await;
        let (status, body) = call(
            app,
            &format!("/v1/message?url=https://discord.com/channels/{OTHER_GUILD}/2/3"),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["error"], "outside_guild");
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn refuses_channel_of_other_guild() {
        let (server, app) = setup().await;
        mock_channel(&server, 7, OTHER_GUILD, "illusion-general").await;
        let (status, body) = call(app.clone(), "/v1/channels/7/messages").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["error"], "outside_guild");
        // 判定は覚えていて、メッセージの取得は一度も呼ばない。
        let (status, _) = call(app, "/v1/channels/7/messages/8").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url.path(), "/channels/7");
    }

    #[tokio::test]
    async fn refuses_dm_channel() {
        let (server, app) = setup().await;
        Mock::given(method("GET"))
            .and(path("/channels/7"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "7", "type": 1})))
            .mount(&server)
            .await;
        let (status, _) = call(app, "/v1/channels/7/messages").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn reads_recent_messages_in_order() {
        let (server, app) = setup().await;
        mock_channel(&server, 7, GUILD, "general").await;
        Mock::given(method("GET"))
            .and(path("/channels/7/messages"))
            .and(query_param("limit", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": "12", "channel_id": "7", "content": "新しい", "author": {"id": "1", "username": "a"}},
                {"id": "11", "channel_id": "7", "content": "古い", "author": {"id": "1", "username": "a"}},
            ])))
            .mount(&server)
            .await;
        let (status, body) = call(app, "/v1/channels/7/messages?limit=2").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["channel_name"], "general");
        assert_eq!(body["messages"][0]["content"], "古い");
        assert_eq!(body["messages"][1]["content"], "新しい");
        assert_eq!(
            body["messages"][0]["url"],
            format!("https://discord.com/channels/{GUILD}/7/11")
        );
        // 送ったのは GET だけ。
        for r in server.received_requests().await.unwrap() {
            assert_eq!(r.method.as_str(), "GET");
            assert_eq!(r.headers.get("authorization").unwrap(), "Bot test-token");
        }
    }

    #[tokio::test]
    async fn reads_message_with_context() {
        let (server, app) = setup().await;
        mock_channel(&server, 7, GUILD, "general").await;
        Mock::given(method("GET"))
            .and(path("/channels/7/messages/20"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"id": "20", "channel_id": "7", "content": "本体", "author": {"id": "1"}}),
            ))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/channels/7/messages"))
            .and(query_param("around", "20"))
            .and(query_param("limit", "3"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": "21", "channel_id": "7", "content": "後", "author": {"id": "1"}},
                {"id": "20", "channel_id": "7", "content": "本体", "author": {"id": "1"}},
                {"id": "19", "channel_id": "7", "content": "前", "author": {"id": "1"}},
            ])))
            .mount(&server)
            .await;
        let (status, body) = call(
            app,
            &format!("/v1/message?url=https://discord.com/channels/{GUILD}/7/20&context=1"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["message"]["content"], "本体");
        assert_eq!(body["before"][0]["content"], "前");
        assert_eq!(body["after"][0]["content"], "後");
    }

    #[tokio::test]
    async fn search_is_fixed_to_the_guild() {
        let (server, app) = setup().await;
        mock_channel(&server, 7, GUILD, "general").await;
        Mock::given(method("GET"))
            .and(path(format!("/guilds/{GUILD}/messages/search")))
            .and(query_param("content", "サーバー"))
            .and(query_param("author_id", "5"))
            .and(query_param("limit", "10"))
            .and(query_param("sort_order", "asc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "total_results": 1,
                "doing_deep_historical_index": false,
                "messages": [[{"id": "30", "channel_id": "7", "content": "ホームサーバー届いた", "author": {"id": "5"}, "hit": true}]],
            })))
            .mount(&server)
            .await;
        let (status, body) = call(
            app,
            "/v1/search?q=%E3%82%B5%E3%83%BC%E3%83%90%E3%83%BC&author_id=5&limit=10&sort=old",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["total_results"], 1);
        assert_eq!(body["messages"][0]["content"], "ホームサーバー届いた");
        assert_eq!(body["messages"][0]["channel_name"], "general");
    }

    #[tokio::test]
    async fn search_reports_index_not_ready() {
        let (server, app) = setup().await;
        Mock::given(method("GET"))
            .and(path(format!("/guilds/{GUILD}/messages/search")))
            .respond_with(ResponseTemplate::new(202).set_body_json(json!({
                "message": "Index not yet available. Try again later",
                "code": 110000,
                "documents_indexed": 0,
                "retry_after": 2
            })))
            .mount(&server)
            .await;
        let (status, body) = call(app, "/v1/search?q=test").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "index_not_ready");
        assert_eq!(body["retry_after"], 2.0);
    }

    #[tokio::test]
    async fn search_needs_a_condition_and_valid_values() {
        let (_server, app) = setup().await;
        let (status, _) = call(app.clone(), "/v1/search").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = call(app.clone(), "/v1/search?q=a&limit=26").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = call(app.clone(), "/v1/search?has=evil").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = call(app, "/v1/search?since=yesterday").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn only_get_from_local_host() {
        let (_server, app) = setup().await;
        let (status, body) = call_with(app.clone(), "GET", "/health", "evil.example").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["error"], "bad_host");
        let (status, _) = call_with(app.clone(), "GET", "/health", "localhost").await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call_with(app.clone(), "GET", "/health", "[::1]:8091").await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call_with(app, "POST", "/v1/channels/7/messages", "127.0.0.1:8091").await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    }

    #[test]
    fn local_host_check() {
        assert!(is_local_host("127.0.0.1:8091"));
        assert!(is_local_host("localhost"));
        assert!(is_local_host("[::1]:80"));
        assert!(!is_local_host("127.0.0.1.evil.example"));
        assert!(!is_local_host("evil.example:8091"));
        assert!(!is_local_host(""));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn serves_on_unix_socket() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = std::env::temp_dir().join(format!("ayanamist-history-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("history.sock");
        let state = HistoryState::new("t".to_string(), GUILD, "http://127.0.0.1:9");
        tokio::spawn(serve(state, Listen::Unix(sock.clone())));
        let mut stream = None;
        for _ in 0..50 {
            if let Ok(s) = tokio::net::UnixStream::connect(&sock).await {
                stream = Some(s);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let mut stream = stream.expect("ソケットに接続できない");
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains(&format!("\"guild_id\":\"{GUILD}\"")));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o660);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listen_must_be_loopback() {
        let mut cfg = crate::config::History::default();
        assert_eq!(
            resolve_listen(&cfg),
            Ok(Listen::Tcp("127.0.0.1:8091".parse().unwrap()))
        );
        cfg.bind = "0.0.0.0:8091".to_string();
        assert!(resolve_listen(&cfg).is_err());
        cfg.bind = "localhost:8091".to_string();
        assert!(resolve_listen(&cfg).is_err());
        cfg.bind = "[::1]:8091".to_string();
        assert!(resolve_listen(&cfg).is_ok());
    }
}
