use crate::db;
use crate::invites::InviteSettings;
use crate::levels::{self, LevelSettings};
use crate::moderation::ModerationSettings;
use crate::security::SecuritySettings;
use crate::web::auth;
use crate::web::{self, WebState};
use axum::extract::{Form, Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;

/// 設定モジュールの一覧（名前, 説明）。
const MODULES: [(&str, &str); 7] = [
    (
        "verify",
        "認証（CAPTCHA）のロール等 ※一部は config.toml と併用",
    ),
    ("greeter", "参加挨拶の送信先"),
    (
        "moderation",
        "モデレーション（警告ポイント・自動処分・ログ）",
    ),
    (
        "invites",
        "招待トラッキング（入退室ログ・フェイク判定・ランク）",
    ),
    ("levels", "XPレベル（発言・だーれだ・招待）"),
    (
        "security",
        "セキュリティ（隔離・AutoMod・Join Gate・Anti-Nuke）",
    ),
    ("music", "音楽再生（DJロール・デフォルト音量・自動退出）"),
];

fn module_known(module: &str) -> bool {
    MODULES.iter().any(|(name, _)| *name == module)
}

/// モジュールの現在値（未設定なら型付きデフォルト）を JSON で返す。
fn module_value(state: &WebState, module: &str) -> serde_json::Value {
    let guild = state.guild_id();
    if let Some(value) = state.settings.get::<serde_json::Value>(guild, module) {
        return value;
    }
    match module {
        "moderation" => serde_json::to_value(ModerationSettings::default()).unwrap_or_default(),
        "invites" => serde_json::to_value(InviteSettings::default()).unwrap_or_default(),
        "levels" => serde_json::to_value(LevelSettings::default()).unwrap_or_default(),
        "security" => serde_json::to_value(SecuritySettings::default()).unwrap_or_default(),
        _ => serde_json::json!({}),
    }
}

/// 保存前の検証。型付きモジュールは構造チェックまで行う。
fn validate_module_json(module: &str, text: &str) -> Result<serde_json::Value, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("JSON として不正です: {e}"))?;
    match module {
        "moderation" => {
            let parsed: ModerationSettings = serde_json::from_value(value.clone())
                .map_err(|e| format!("moderation 設定の検証エラー: {e}"))?;
            // Discord のタイムアウト上限は28日。それを超える自動処分は保存させない。
            for action in &parsed.warn_actions {
                if let Some(duration) = action.duration_secs
                    && !(1..=2_419_200).contains(&duration)
                {
                    return Err(format!(
                        "警告アクション（{}pt）の duration_secs は1〜2419200（28日）の範囲で指定してください",
                        action.points
                    ));
                }
            }
        }
        "invites" => {
            let parsed: InviteSettings = serde_json::from_value(value.clone())
                .map_err(|e| format!("invites 設定の検証エラー: {e}"))?;
            // ID 0 のまま保存すると、参加・退出のたびに ChannelId::new(0) で panic する。
            if parsed.join_log_channel_id == Some(0) || parsed.leave_log_channel_id == Some(0) {
                return Err(
                    "join_log_channel_id / leave_log_channel_id に 0 は指定できません（無効にするなら null）"
                        .to_string(),
                );
            }
        }
        "levels" => {
            let parsed: LevelSettings = serde_json::from_value(value.clone())
                .map_err(|e| format!("levels 設定の検証エラー: {e}"))?;
            if parsed.message_xp_min > parsed.message_xp_max {
                return Err("message_xp_min は message_xp_max 以下にしてください".to_string());
            }
            if parsed.message_xp_min < 0 || parsed.message_cooldown_secs < 0 {
                return Err("XP とクールダウンは0以上にしてください".to_string());
            }
        }
        "security" => {
            let parsed: SecuritySettings = serde_json::from_value(value.clone())
                .map_err(|e| format!("security 設定の検証エラー: {e}"))?;
            parsed.validate()?;
        }
        "music" => {
            let parsed: crate::music::MusicSettings = serde_json::from_value(value.clone())
                .map_err(|e| format!("music 設定の検証エラー: {e}"))?;
            if parsed.default_volume_percent > 200 {
                return Err("default_volume_percent は0〜200で指定してください".to_string());
            }
        }
        "verify" => {
            let parsed: crate::verify::VerifySettings = serde_json::from_value(value.clone())
                .map_err(|e| format!("verify 設定の検証エラー: {e}"))?;
            if parsed.verify_role_id == 0 {
                return Err("verify_role_id が未設定です".to_string());
            }
            if poise::serenity_prelude::Permissions::from_name(
                &parsed
                    .captcha_default_permission
                    .trim()
                    .to_ascii_uppercase(),
            )
            .is_none()
            {
                return Err("captcha_default_permission が不明な権限名です".to_string());
            }
        }
        "greeter" => {
            let parsed: crate::greeter::GreeterSettings = serde_json::from_value(value.clone())
                .map_err(|e| format!("greeter 設定の検証エラー: {e}"))?;
            if parsed.channel_id == 0 {
                return Err("channel_id が未設定です".to_string());
            }
        }
        _ => return Err("不明なモジュールです".to_string()),
    }
    Ok(value)
}

fn duration_text(secs: i64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3600;
    let minutes = (secs % 3600) / 60;
    if days > 0 {
        format!("{days}日{hours}時間")
    } else if hours > 0 {
        format!("{hours}時間{minutes}分")
    } else {
        format!("{minutes}分")
    }
}

/// GET / — ホーム（未ログインならログイン案内）。
pub async fn home(State(state): State<WebState>, headers: HeaderMap) -> Response {
    let Some(user) = auth::current_user(&state, &headers) else {
        return auth::login_page();
    };
    // セッションが残っていても、スタッフでなくなったユーザーは閲覧できない
    if auth::access_level(&state, user.uid).await == auth::AccessLevel::None {
        return (
            axum::http::StatusCode::FORBIDDEN,
            Html(web::plain_page(
                "権限がありません",
                "<p>このギルドのスタッフ権限がないため、Dashboard を利用できません。</p>",
            )),
        )
            .into_response();
    }
    let guild = state.guild_id() as i64;
    let cases = db::count_mod_cases(&state.db, guild).await.unwrap_or(0);
    let xp_users = db::count_xp_users(&state.db, guild).await.unwrap_or(0);
    let quarantined = db::list_quarantine(&state.db, guild)
        .await
        .map(|rows| rows.len())
        .unwrap_or(0);
    let uptime = duration_text(db::now_unix() - state.started_at);
    let body = format!(
        r#"<div class="card"><h2>状態</h2>
<p>稼働時間: {uptime}（起動 <span class="muted">{started}</span>）</p>
<p>対象ギルド: {guild}</p></div>
<div class="card"><h2>集計</h2>
<p>モデレーションケース: {cases} 件</p>
<p>XP を持つユーザー: {xp_users} 人</p>
<p>隔離中メンバー: {quarantined} 人</p></div>"#,
        started = state.started_at,
    );
    Html(web::layout("ホーム", &user.name, &body)).into_response()
}

/// GET /settings — モジュール一覧。
pub async fn settings_index(State(state): State<WebState>, headers: HeaderMap) -> Response {
    // 閲覧もセッション任せにせず、その時点のスタッフ権限を実地で確認する
    let user = match auth::require_staff_live(&state, &headers).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    let mut rows = String::new();
    for (name, description) in MODULES {
        let value = module_value(&state, name);
        let enabled = value
            .get("enabled")
            .and_then(serde_json::Value::as_bool)
            .map(|b| if b { "有効" } else { "無効" })
            .unwrap_or("—");
        rows.push_str(&format!(
            "<tr><td><a href=\"/settings/{name}\">{name}</a></td><td>{}</td><td>{enabled}</td></tr>",
            web::esc(description)
        ));
    }
    let body =
        format!("<table><tr><th>モジュール</th><th>説明</th><th>状態</th></tr>{rows}</table>");
    Html(web::layout("機能設定", &user.name, &body)).into_response()
}

#[derive(Debug, Deserialize)]
pub struct EditQuery {
    pub saved: Option<String>,
    pub error: Option<String>,
}

/// GET /settings/{module} — 編集画面。
pub async fn settings_edit(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(module): Path<String>,
    Query(query): Query<EditQuery>,
) -> Response {
    // 閲覧もセッション任せにせず、その時点のスタッフ権限を実地で確認する
    let user = match auth::require_staff_live(&state, &headers).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    if !module_known(&module) {
        return Redirect::to("/settings").into_response();
    }
    if module == "security" {
        // security は JSON ではなくフォームで編集する
        let settings: crate::security::SecuritySettings =
            state.settings.get_or_default(state.guild_id(), "security");
        let mut notice = String::new();
        if query.saved.is_some() {
            notice.push_str("<p class=\"ok\">保存しました。bot へ即時反映されます。</p>");
        }
        if let Some(error) = &query.error {
            notice.push_str(&format!("<p class=\"error\">{}</p>", web::esc(error)));
        }
        return Html(web::security_form::render_page(
            &state, &user, &settings, &notice,
        ))
        .into_response();
    }
    render_settings_edit(&state, &user, &module, None, query)
}

/// POST /settings/security/form — フォームからの保存（オーナーのみ）。
pub async fn settings_save_security_form(
    State(state): State<WebState>,
    headers: HeaderMap,
    Form(map): Form<std::collections::HashMap<String, String>>,
) -> Response {
    let user = match auth::require_owner(&state, &headers).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    let current: crate::security::SecuritySettings =
        state.settings.get_or_default(state.guild_id(), "security");
    let csrf = map.get("csrf").cloned().unwrap_or_default();
    if !auth::csrf_valid(&state, &user, &csrf) {
        let notice =
            "<p class=\"error\">CSRF トークンが不正です。再読み込みしてやり直してください</p>";
        return Html(web::security_form::render_page(
            &state, &user, &current, notice,
        ))
        .into_response();
    }
    let (parsed, errors) = web::security_form::parse_form(&map, &current);
    if !errors.is_empty() {
        let notice = format!(
            "<p class=\"error\">入力を解釈できない項目があります: {}</p>",
            web::esc(&errors.join(", "))
        );
        return Html(web::security_form::render_page(
            &state, &user, &parsed, &notice,
        ))
        .into_response();
    }
    // 念のため、従来の typed 検証も通してから保存する
    let json = serde_json::to_string(&parsed).unwrap_or_default();
    match validate_module_json("security", &json) {
        Ok(value) => {
            if let Err(e) = state
                .settings
                .set(state.guild_id(), "security", &value)
                .await
            {
                let notice = format!(
                    "<p class=\"error\">保存に失敗しました: {}</p>",
                    web::esc(&e.to_string())
                );
                return Html(web::security_form::render_page(
                    &state, &user, &parsed, &notice,
                ))
                .into_response();
            }
            Redirect::to("/settings/security?saved=1").into_response()
        }
        Err(e) => {
            let notice = format!("<p class=\"error\">{}</p>", web::esc(&e));
            Html(web::security_form::render_page(
                &state, &user, &parsed, &notice,
            ))
            .into_response()
        }
    }
}

fn render_settings_edit(
    state: &WebState,
    user: &auth::SessionUser,
    module: &str,
    submitted: Option<&str>,
    query: EditQuery,
) -> Response {
    let user_name = user.name.as_str();
    let csrf = auth::csrf_token(state, user.uid);
    let value = module_value(state, module);
    let json_text = submitted.map(str::to_string).unwrap_or_else(|| {
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
    });
    let enabled = value.get("enabled").and_then(serde_json::Value::as_bool);
    let mut notices = String::new();
    if query.saved.is_some() {
        notices.push_str("<p class=\"ok\">保存しました。bot へ即時反映されます。</p>");
    }
    if let Some(error) = &query.error {
        notices.push_str(&format!("<p class=\"error\">{}</p>", web::esc(error)));
    }
    let toggle = if let Some(enabled) = enabled {
        format!(
            "<form method=\"post\" action=\"/settings/{module}/toggle\"><input type=\"hidden\" name=\"csrf\" value=\"{csrf}\"><button class=\"subtle\" type=\"submit\">現在: {}（切り替える）</button></form>",
            if enabled { "有効" } else { "無効" }
        )
    } else {
        String::new()
    };
    let body = format!(
        r#"{notices}
{toggle}
<form method="post" action="/settings/{module}">
<input type="hidden" name="csrf" value="{csrf}">
<p class="muted">設定は JSON で編集します。保存時に構造チェックを行い、不正な値は弾きます。設定の保存には管理者権限（オーナーまたは ADMINISTRATOR）が必要です。</p>
<textarea name="settings_json">{json}</textarea>
<p><button type="submit">保存する</button></p>
</form>"#,
        json = web::esc(&json_text)
    );
    Html(web::layout(&format!("設定: {module}"), user_name, &body)).into_response()
}

#[derive(Debug, Deserialize)]
pub struct SaveForm {
    pub settings_json: String,
    pub csrf: String,
}

#[derive(Debug, Deserialize)]
pub struct CsrfForm {
    pub csrf: String,
}

/// POST /settings/{module} — 保存。
pub async fn settings_save(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(module): Path<String>,
    Form(form): Form<SaveForm>,
) -> Response {
    // 設定の書き換えはオーナー / ADMINISTRATOR のみ（その時点の権限で判定）。
    // security モジュールだけはオーナー限定（乗っ取られた管理者対策）。
    let user = match if module == "security" {
        auth::require_owner(&state, &headers).await
    } else {
        auth::require_admin(&state, &headers).await
    } {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    if !module_known(&module) {
        return Redirect::to("/settings").into_response();
    }
    if !auth::csrf_valid(&state, &user, &form.csrf) {
        return render_settings_edit(
            &state,
            &user,
            &module,
            Some(&form.settings_json),
            EditQuery {
                saved: None,
                error: Some(
                    "CSRF トークンが不正です。再読み込みしてやり直してください".to_string(),
                ),
            },
        );
    }
    match validate_module_json(&module, &form.settings_json) {
        Ok(value) => {
            if let Err(e) = state.settings.set(state.guild_id(), &module, &value).await {
                return render_settings_edit(
                    &state,
                    &user,
                    &module,
                    Some(&form.settings_json),
                    EditQuery {
                        saved: None,
                        error: Some(format!("保存に失敗しました: {e}")),
                    },
                );
            }
            Redirect::to(&format!("/settings/{module}?saved=1")).into_response()
        }
        Err(error) => render_settings_edit(
            &state,
            &user,
            &module,
            Some(&form.settings_json),
            EditQuery {
                saved: None,
                error: Some(error),
            },
        ),
    }
}

/// POST /settings/{module}/toggle — enabled の切り替え。
pub async fn settings_toggle(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(module): Path<String>,
    Form(form): Form<CsrfForm>,
) -> Response {
    let user = match if module == "security" {
        auth::require_owner(&state, &headers).await
    } else {
        auth::require_admin(&state, &headers).await
    } {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    if !auth::csrf_valid(&state, &user, &form.csrf) {
        tracing::warn!("settings_toggle: CSRF トークン不一致");
        return Redirect::to(&format!("/settings/{module}")).into_response();
    }
    if !module_known(&module) {
        return Redirect::to("/settings").into_response();
    }
    let mut value = module_value(&state, &module);
    if let Some(object) = value.as_object_mut()
        && let Some(enabled) = object.get("enabled").and_then(serde_json::Value::as_bool)
    {
        object.insert("enabled".to_string(), serde_json::Value::Bool(!enabled));
        if let Err(e) = state.settings.set(state.guild_id(), &module, &value).await {
            tracing::error!("設定トグルの保存に失敗: {e}");
        }
    }
    Redirect::to(&format!("/settings/{module}")).into_response()
}

#[derive(Debug, Deserialize)]
pub struct CasesQuery {
    pub user_id: Option<String>,
    pub action: Option<String>,
    pub page: Option<u32>,
}

/// GET /cases — モデレーション履歴。
pub async fn cases(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<CasesQuery>,
) -> Response {
    // 閲覧もセッション任せにせず、その時点のスタッフ権限を実地で確認する
    let user = match auth::require_staff_live(&state, &headers).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    let guild = state.guild_id() as i64;
    let page = query.page.unwrap_or(1).max(1);
    let user_filter = query
        .user_id
        .as_deref()
        .and_then(|text| text.parse::<i64>().ok());
    let action_filter = query.action.as_deref().filter(|text| !text.is_empty());
    let rows = db::list_mod_cases(
        &state.db,
        guild,
        user_filter,
        action_filter,
        20,
        (page as i64 - 1) * 20,
    )
    .await
    .unwrap_or_default();
    let mut table = String::new();
    for case in &rows {
        table.push_str(&format!(
            "<tr><td><a href=\"/cases/{id}\">#{id}</a></td><td><@{uid}></td><td>{action}</td><td>{reason}</td><td>{points}</td><td>{active}</td><td>{created}</td></tr>",
            id = case.id,
            uid = case.user_id,
            action = web::esc(&case.action),
            reason = web::esc(case.reason.as_deref().unwrap_or("")),
            points = case.points,
            active = if case.active { "有効" } else { "無効" },
            created = case.created_at,
        ));
    }
    let body = format!(
        r#"<form method="get" action="/cases">
<input type="text" name="user_id" placeholder="ユーザーID" value="{uid}">
<input type="text" name="action" placeholder="アクション（warn 等）" value="{action}">
<button type="submit">絞り込む</button></form>
<table><tr><th>ケース</th><th>対象</th><th>種別</th><th>理由</th><th>pt</th><th>状態</th><th>日時（unix）</th></tr>{table}</table>
<p><a href="/cases?page={prev}">前へ</a> / <a href="/cases?page={next}">次へ</a>（ページ {page}）</p>"#,
        uid = web::esc(query.user_id.as_deref().unwrap_or("")),
        action = web::esc(query.action.as_deref().unwrap_or("")),
        prev = page.saturating_sub(1).max(1),
        next = page + 1,
    );
    Html(web::layout("モデレーション履歴", &user.name, &body)).into_response()
}

/// GET /cases/{id} — ケース詳細。
pub async fn case_detail(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    // 閲覧もセッション任せにせず、その時点のスタッフ権限を実地で確認する
    let user = match auth::require_staff_live(&state, &headers).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    let case = db::get_mod_case(&state.db, id).await.ok().flatten();
    let Some(case) = case.filter(|case| case.guild_id == state.guild_id() as i64) else {
        return Html(web::layout(
            "ケース詳細",
            &user.name,
            "<p class=\"error\">ケースが見つかりません。</p>",
        ))
        .into_response();
    };
    let moderator = if case.moderator_id == 0 {
        "自動（bot）".to_string()
    } else {
        format!("<@{}>", case.moderator_id)
    };
    let body = format!(
        r#"<div class="card">
<p>ケース #{id}</p>
<p>対象: <@{uid}>（{uid}）</p>
<p>種別: {action} / ポイント: {points} / 状態: {active}</p>
<p>実行者: {moderator}</p>
<p>日時（unix）: {created}</p>
<form method="post" action="/cases/{id}/reason">
<input type="hidden" name="csrf" value="{csrf}">
<label>理由 <input type="text" name="reason" value="{reason}" size="60"></label>
<button type="submit">理由を更新</button></form>
<form method="post" action="/cases/{id}/toggle">
<input type="hidden" name="csrf" value="{csrf}">
<button class="subtle" type="submit">有効/無効を切り替える</button></form>
</div>"#,
        id = case.id,
        uid = case.user_id,
        action = web::esc(&case.action),
        points = case.points,
        active = if case.active { "有効" } else { "無効" },
        created = case.created_at,
        reason = web::esc(case.reason.as_deref().unwrap_or("")),
        csrf = auth::csrf_token(&state, user.uid),
    );
    Html(web::layout(
        &format!("ケース #{}", case.id),
        &user.name,
        &body,
    ))
    .into_response()
}

#[derive(Debug, Deserialize)]
pub struct ReasonForm {
    pub reason: String,
    pub csrf: String,
}

/// POST /cases/{id}/reason — 理由の編集。
pub async fn case_reason(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(form): Form<ReasonForm>,
) -> Response {
    let user = match auth::require_staff_live(&state, &headers).await {
        Ok(user) => user,
        Err(_) => return Redirect::to("/auth/login").into_response(),
    };
    if !auth::csrf_valid(&state, &user, &form.csrf) {
        tracing::warn!("case_reason: CSRF トークン不一致");
        return Redirect::to(&format!("/cases/{id}")).into_response();
    }
    let reason = if form.reason.trim().is_empty() {
        None
    } else {
        Some(form.reason.trim())
    };
    if let Err(e) = db::update_mod_case_reason(&state.db, id, reason).await {
        tracing::error!("理由の更新に失敗: {e}");
    }
    Redirect::to(&format!("/cases/{id}")).into_response()
}

/// POST /cases/{id}/toggle — 有効/無効の切り替え。
pub async fn case_toggle(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Form(form): Form<CsrfForm>,
) -> Response {
    let user = match auth::require_staff_live(&state, &headers).await {
        Ok(user) => user,
        Err(_) => return Redirect::to("/auth/login").into_response(),
    };
    if !auth::csrf_valid(&state, &user, &form.csrf) {
        tracing::warn!("case_toggle: CSRF トークン不一致");
        return Redirect::to(&format!("/cases/{id}")).into_response();
    }
    if let Ok(Some(case)) = db::get_mod_case(&state.db, id).await
        && case.guild_id == state.guild_id() as i64
        && let Err(e) = db::set_mod_case_active(&state.db, id, !case.active).await
    {
        tracing::error!("ケース状態の切り替えに失敗: {e}");
    }
    Redirect::to(&format!("/cases/{id}")).into_response()
}

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    pub page: Option<u32>,
}

/// GET /levels — XPランキング。
pub async fn levels_page(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<PageQuery>,
) -> Response {
    // 閲覧もセッション任せにせず、その時点のスタッフ権限を実地で確認する
    let user = match auth::require_staff_live(&state, &headers).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    let page = query.page.unwrap_or(1).max(1);
    let rows = db::xp_leaderboard(
        &state.db,
        state.guild_id() as i64,
        20,
        (page as i64 - 1) * 20,
    )
    .await
    .unwrap_or_default();
    let mut table = String::new();
    for (i, (user_id, xp)) in rows.iter().enumerate() {
        table.push_str(&format!(
            "<tr><td>{}</td><td><@{user_id}></td><td>{}</td><td>{xp}</td></tr>",
            (page as usize - 1) * 20 + i + 1,
            levels::level_from_xp(*xp)
        ));
    }
    let body = format!(
        "<table><tr><th>順位</th><th>ユーザー</th><th>レベル</th><th>総XP</th></tr>{table}</table><p><a href=\"/levels?page={}\">前へ</a> / <a href=\"/levels?page={}\">次へ</a></p>",
        page.saturating_sub(1).max(1),
        page + 1
    );
    Html(web::layout("レベルランキング", &user.name, &body)).into_response()
}

/// GET /invites — 招待ランキング。
pub async fn invites_page(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<PageQuery>,
) -> Response {
    // 閲覧もセッション任せにせず、その時点のスタッフ権限を実地で確認する
    let user = match auth::require_staff_live(&state, &headers).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    let page = query.page.unwrap_or(1).max(1);
    let rows = db::invite_leaderboard(
        &state.db,
        state.guild_id() as i64,
        20,
        (page as i64 - 1) * 20,
    )
    .await
    .unwrap_or_default();
    let mut table = String::new();
    for (i, row) in rows.iter().enumerate() {
        table.push_str(&format!(
            "<tr><td>{}</td><td><@{uid}></td><td>{total}</td><td>{valid}</td><td>{fake}</td><td>{bonus}</td><td>{leaves}</td></tr>",
            (page as usize - 1) * 20 + i + 1,
            uid = row.user_id,
            total = row.counts.total(),
            valid = row.counts.valid,
            fake = row.counts.fake,
            bonus = row.counts.bonus,
            leaves = row.counts.leaves,
        ));
    }
    let body = format!(
        "<table><tr><th>順位</th><th>ユーザー</th><th>合計</th><th>valid</th><th>fake</th><th>bonus</th><th>退出</th></tr>{table}</table><p><a href=\"/invites?page={}\">前へ</a> / <a href=\"/invites?page={}\">次へ</a></p>",
        page.saturating_sub(1).max(1),
        page + 1
    );
    Html(web::layout("招待ランキング", &user.name, &body)).into_response()
}

/// GET /quarantine — 隔離中一覧。
pub async fn quarantine_page(State(state): State<WebState>, headers: HeaderMap) -> Response {
    // 閲覧もセッション任せにせず、その時点のスタッフ権限を実地で確認する
    let user = match auth::require_staff_live(&state, &headers).await {
        Ok(user) => user,
        Err(resp) => return resp,
    };
    let rows = db::list_quarantine(&state.db, state.guild_id() as i64)
        .await
        .unwrap_or_default();
    let mut table = String::new();
    for (user_id, reason, author_id, created_at) in &rows {
        table.push_str(&format!(
            "<tr><td><@{user_id}></td><td>{}</td><td><@{author_id}></td><td>{created_at}</td></tr>",
            web::esc(reason.as_deref().unwrap_or(""))
        ));
    }
    let body = if rows.is_empty() {
        "<p>隔離中のメンバーはいません。</p>".to_string()
    } else {
        format!(
            "<table><tr><th>ユーザー</th><th>理由</th><th>実行者</th><th>日時（unix）</th></tr>{table}</table>"
        )
    };
    Html(web::layout("隔離中メンバー", &user.name, &body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::validate_module_json;

    #[test]
    fn invites_rejects_zero_channel_ids() {
        assert!(validate_module_json("invites", r#"{"join_log_channel_id": 0}"#).is_err());
        assert!(validate_module_json("invites", r#"{"leave_log_channel_id": 0}"#).is_err());
        assert!(validate_module_json("invites", r#"{"join_log_channel_id": 123}"#).is_ok());
        assert!(validate_module_json("invites", r#"{"join_log_channel_id": null}"#).is_ok());
    }
}
