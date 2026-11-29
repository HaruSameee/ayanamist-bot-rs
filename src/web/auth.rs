use crate::db;
use crate::web::{self, WebState};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use hmac::{Hmac, Mac};
use poise::serenity_prelude as serenity;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

const SESSION_COOKIE: &str = "session";
const STATE_COOKIE: &str = "oauth_state";
const SESSION_TTL_SECS: i64 = 7 * 24 * 60 * 60;

/// ログイン中ユーザー（セッション Cookie の中身）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionUser {
    pub uid: u64,
    pub name: String,
    pub exp: i64,
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn b64url_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[n as usize & 63] as char);
        }
    }
    out
}

fn b64url_decode(text: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a') as u32 + 26),
            b'0'..=b'9' => Some((c - b'0') as u32 + 52),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    for chunk in bytes.chunks(4) {
        if chunk.len() < 2 {
            return None;
        }
        let mut n: u32 = 0;
        for (i, c) in chunk.iter().enumerate() {
            n |= value(*c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

fn sign(secret: &[u8], payload_b64: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC は任意長の鍵を受け付ける");
    mac.update(payload_b64.as_bytes());
    hex_encode(&mac.finalize().into_bytes())
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    // 非 ASCII が混ざると &text[i..i + 2] のスライスが境界で panic するため弾く
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// 署名を定数時間で検証する（`!=` 比較はタイミング攻撃に弱いため）。
fn mac_verify(secret: &[u8], payload: &str, signature_hex: &str) -> bool {
    let Some(signature) = hex_decode(signature_hex) else {
        return false;
    };
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC は任意長の鍵を受け付ける");
    mac.update(payload.as_bytes());
    mac.verify_slice(&signature).is_ok()
}

/// フォーム用 CSRF トークン（セッションのユーザーに紐付く HMAC）。
pub fn csrf_token(state: &WebState, uid: u64) -> String {
    sign(&state.session_secret, &format!("csrf:{uid}"))
}

/// CSRF トークンの検証（定数時間）。
pub fn csrf_valid(state: &WebState, user: &SessionUser, provided: &str) -> bool {
    mac_verify(
        &state.session_secret,
        &format!("csrf:{}", user.uid),
        provided,
    )
}

fn make_session_value(state: &WebState, user: &SessionUser) -> String {
    let payload = serde_json::to_string(user).unwrap_or_default();
    let b64 = b64url_encode(payload.as_bytes());
    format!("{b64}.{}", sign(&state.session_secret, &b64))
}

fn cookie_header_value(state: &WebState, name: &str, value: &str, max_age: i64) -> HeaderValue {
    let secure = if state.public_url.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    HeaderValue::from_str(&format!(
        "{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
    ))
    .expect("cookie 値は ASCII のみ")
}

fn read_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let header = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in header.split(';') {
        let part = part.trim();
        if let Some(value) = part.strip_prefix(&format!("{name}=")) {
            return Some(value.to_string());
        }
    }
    None
}

/// セッション Cookie を検証してログイン中ユーザーを返す。
pub fn current_user(state: &WebState, headers: &HeaderMap) -> Option<SessionUser> {
    let value = read_cookie(headers, SESSION_COOKIE)?;
    let (payload_b64, signature) = value.split_once('.')?;
    if !mac_verify(&state.session_secret, payload_b64, signature) {
        return None;
    }
    let payload = b64url_decode(payload_b64)?;
    let user: SessionUser = serde_json::from_slice(&payload).ok()?;
    if user.exp < db::now_unix() {
        return None;
    }
    Some(user)
}

/// ログイン必須ページ用。未ログインならログイン画面へリダイレクトする。
#[allow(clippy::result_large_err)]
pub fn require_user(state: &WebState, headers: &HeaderMap) -> Result<SessionUser, Response> {
    current_user(state, headers).ok_or_else(|| Redirect::to("/auth/login").into_response())
}

/// Dashboard のアクセスレベル。セッションではなく、その時点の
/// Discord 側の状態（Bot トークン経由）で判定する。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AccessLevel {
    None,
    Staff,
    Admin,
}

/// 環境変数 DASHBOARD_OWNER_IDS の値（カンマ区切りのユーザーID）を解釈する。
/// 解釈できたIDと、できなかった項目を返す（呼び出し側で警告を出すため）。
pub fn parse_owner_ids(raw: &str) -> (Vec<u64>, Vec<String>) {
    let mut ids = Vec::new();
    let mut invalid = Vec::new();
    for token in raw.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        match token.parse::<u64>() {
            Ok(id) => ids.push(id),
            Err(_) => invalid.push(token.to_string()),
        }
    }
    (ids, invalid)
}

/// Dashboard でオーナー扱いするか: サーバーオーナー本人か、追加オーナーIDに含まれるか。
fn is_dashboard_owner(extra_owner_ids: &[u64], guild_owner_id: u64, uid: u64) -> bool {
    uid == guild_owner_id || extra_owner_ids.contains(&uid)
}

/// ユーザーの現在のアクセスレベルを実地に判定する。
/// オーナーと ADMINISTRATOR は Admin、スタッフロールと MODERATE_MEMBERS は Staff。
pub async fn access_level(state: &WebState, uid: u64) -> AccessLevel {
    let guild_id = serenity::GuildId::new(state.guild_id());
    let user_id = serenity::UserId::new(uid);
    let Ok(guild) = state.http.get_guild(guild_id).await else {
        return AccessLevel::None;
    };
    if is_dashboard_owner(&state.extra_owner_ids, guild.owner_id.get(), uid) {
        return AccessLevel::Admin;
    }
    let Ok(member) = guild_id.member(state.http.as_ref(), user_id).await else {
        return AccessLevel::None;
    };
    let mut permissions = guild
        .roles
        .get(&serenity::RoleId::new(state.guild_id()))
        .map(|role| role.permissions)
        .unwrap_or(serenity::Permissions::empty());
    for role_id in &member.roles {
        if let Some(role) = guild.roles.get(role_id) {
            permissions |= role.permissions;
        }
    }
    if permissions.contains(serenity::Permissions::ADMINISTRATOR) {
        return AccessLevel::Admin;
    }
    if member.roles.contains(&state.config.guild.staff_role_id)
        || permissions.contains(serenity::Permissions::MODERATE_MEMBERS)
    {
        return AccessLevel::Staff;
    }
    AccessLevel::None
}

fn forbidden_page() -> Response {
    error_page(
        StatusCode::FORBIDDEN,
        "この操作には管理者権限（サーバーオーナーまたは ADMINISTRATOR）が必要です",
    )
}

/// 設定の書き換え用: セッションに加え、その時点の権限も実地で確認する。
/// スタッフを外された後の古いセッションで設定を書き換えられないようにするため。
#[allow(clippy::result_large_err)]
pub async fn require_admin(state: &WebState, headers: &HeaderMap) -> Result<SessionUser, Response> {
    let user = require_user(state, headers)?;
    if access_level(state, user.uid).await == AccessLevel::Admin {
        Ok(user)
    } else {
        Err(forbidden_page())
    }
}

/// サーバーオーナー本人だけを確認する。security モジュールの保存用:
/// 乗っ取られた管理者が Anti-Nuke を切ったり自分を信頼リストへ入れたり
/// できないよう、ADMINISTRATOR では足りない操作に使う。
#[allow(clippy::result_large_err)]
pub async fn require_owner(state: &WebState, headers: &HeaderMap) -> Result<SessionUser, Response> {
    let user = require_user(state, headers)?;
    let guild = state
        .http
        .get_guild(serenity::GuildId::new(state.guild_id()))
        .await;
    if guild.is_ok_and(|guild| {
        is_dashboard_owner(&state.extra_owner_ids, guild.owner_id.get(), user.uid)
    }) {
        Ok(user)
    } else {
        Err(error_page(
            StatusCode::FORBIDDEN,
            "この操作はサーバーオーナーのみが行えます",
        ))
    }
}

/// ケース編集などの書き込み用: スタッフ以上を実地で確認する。
#[allow(clippy::result_large_err)]
pub async fn require_staff_live(
    state: &WebState,
    headers: &HeaderMap,
) -> Result<SessionUser, Response> {
    let user = require_user(state, headers)?;
    if access_level(state, user.uid).await >= AccessLevel::Staff {
        Ok(user)
    } else {
        Err(forbidden_page())
    }
}

fn error_page(status: StatusCode, message: &str) -> Response {
    (
        status,
        Html(web::plain_page(
            "エラー",
            &format!(
                "<p class=\"error\">{}</p><p><a href=\"/\">トップへ</a></p>",
                web::esc(message)
            ),
        )),
    )
        .into_response()
}

/// GET /auth/login — Discord OAuth へリダイレクトする。
pub async fn login(State(state): State<WebState>) -> Response {
    let mut buf = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut buf);
    let state_token = hex_encode(&buf);
    let url = format!(
        "https://discord.com/oauth2/authorize?client_id={}&redirect_uri={}&response_type=code&scope=identify&state={}",
        state.client_id,
        web::percent_encode(&state.redirect_uri()),
        state_token
    );
    let mut response = Redirect::temporary(&url).into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie_header_value(&state, STATE_COOKIE, &state_token, 600),
    );
    response
}

#[derive(Debug, Deserialize)]
pub struct CallbackParams {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

/// GET /auth/callback — コードを交換し、スタッフ権限を確認してセッションを張る。
pub async fn callback(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(params): Query<CallbackParams>,
) -> Response {
    if let Some(error) = &params.error {
        return error_page(StatusCode::BAD_REQUEST, &format!("OAuth エラー: {error}"));
    }
    let (Some(code), Some(returned_state)) = (&params.code, &params.state) else {
        return error_page(StatusCode::BAD_REQUEST, "パラメータが不足しています");
    };
    if read_cookie(&headers, STATE_COOKIE).as_deref() != Some(returned_state.as_str()) {
        return error_page(StatusCode::BAD_REQUEST, "state が一致しません");
    }

    let client = reqwest::Client::new();
    let token_response = client
        .post("https://discord.com/api/oauth2/token")
        .form(&[
            ("client_id", state.client_id.as_str()),
            ("client_secret", state.client_secret.as_str()),
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", state.redirect_uri().as_str()),
        ])
        .send()
        .await;
    let access_token = match token_response {
        Ok(resp) if resp.status().is_success() => match resp.json::<serde_json::Value>().await {
            Ok(json) => json["access_token"].as_str().map(str::to_string),
            Err(_) => None,
        },
        _ => None,
    };
    let Some(access_token) = access_token else {
        return error_page(StatusCode::BAD_GATEWAY, "トークン交換に失敗しました");
    };

    let me = client
        .get("https://discord.com/api/users/@me")
        .bearer_auth(&access_token)
        .send()
        .await
        .and_then(|resp| resp.error_for_status());
    let me_json = match me {
        Ok(resp) => resp.json::<serde_json::Value>().await.ok(),
        Err(_) => None,
    };
    let Some(me_json) = me_json else {
        return error_page(StatusCode::BAD_GATEWAY, "ユーザー情報の取得に失敗しました");
    };
    let Some(uid) = me_json["id"].as_str().and_then(|id| id.parse::<u64>().ok()) else {
        return error_page(StatusCode::BAD_GATEWAY, "ユーザーIDの解析に失敗しました");
    };
    let name = me_json["username"]
        .as_str()
        .unwrap_or("unknown")
        .to_string();

    // スタッフ判定（Bot トークンで対象ギルドのメンバー情報を引く）
    if access_level(&state, uid).await == AccessLevel::None {
        return error_page(
            StatusCode::FORBIDDEN,
            "このギルドのスタッフ権限がないため、Dashboard を利用できません",
        );
    }

    let user = SessionUser {
        uid,
        name,
        exp: db::now_unix() + SESSION_TTL_SECS,
    };
    let value = make_session_value(&state, &user);
    let mut response = Redirect::to("/").into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie_header_value(&state, SESSION_COOKIE, &value, SESSION_TTL_SECS),
    );
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie_header_value(&state, STATE_COOKIE, "", 0),
    );
    response
}

/// POST /auth/logout — セッションを破棄する。
pub async fn logout(State(state): State<WebState>) -> Response {
    let mut response = Redirect::to("/").into_response();
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie_header_value(&state, SESSION_COOKIE, "", 0),
    );
    response
}

/// GET / （未ログイン時）— ログイン案内。
pub fn login_page() -> Response {
    Html(web::plain_page(
        "ayanamist-bot Dashboard",
        "<p>管理画面の利用には Discord ログインが必要です。</p><p><a class=\"button\" href=\"/auth/login\">Discord でログイン</a></p>",
    ))
    .into_response()
}

#[cfg(test)]
mod tests {
    #[test]
    fn parse_owner_ids_accepts_comma_separated_ids() {
        let (ids, invalid) = parse_owner_ids("452496068064837642, 1116533126726963241");
        assert_eq!(ids, vec![452496068064837642, 1116533126726963241]);
        assert!(invalid.is_empty());
    }

    #[test]
    fn parse_owner_ids_skips_empty_and_collects_invalid() {
        let (ids, invalid) = parse_owner_ids(" ,123,abc,,");
        assert_eq!(ids, vec![123]);
        assert_eq!(invalid, vec!["abc".to_string()]);
    }

    #[test]
    fn dashboard_owner_matches_guild_owner_or_extra_ids() {
        let extra = vec![452496068064837642];
        assert!(is_dashboard_owner(
            &extra,
            1116533126726963241,
            1116533126726963241
        ));
        assert!(is_dashboard_owner(
            &extra,
            1116533126726963241,
            452496068064837642
        ));
        assert!(!is_dashboard_owner(&extra, 1116533126726963241, 999));
        assert!(!is_dashboard_owner(
            &[],
            1116533126726963241,
            452496068064837642
        ));
    }

    use super::*;

    #[test]
    fn b64url_roundtrip() {
        for input in [
            &b""[..],
            b"a",
            b"ab",
            b"abc",
            b"hello world",
            &[0u8, 255, 128, 64],
        ] {
            let encoded = b64url_encode(input);
            assert_eq!(b64url_decode(&encoded).unwrap(), input);
        }
    }

    #[test]
    fn sign_is_stable() {
        let a = sign(b"secret", "payload");
        let b = sign(b"secret", "payload");
        assert_eq!(a, b);
        assert_ne!(a, sign(b"other", "payload"));
    }
}
