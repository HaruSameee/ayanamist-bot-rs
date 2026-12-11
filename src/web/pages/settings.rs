//! 設定の一覧・編集・保存（/settings）。

use super::*;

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
        let settings: crate::security::SecuritySettings = state.settings.module(state.guild_id());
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
    let current: crate::security::SecuritySettings = state.settings.module(state.guild_id());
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
