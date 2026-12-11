//! モデレーションケースの一覧・詳細・編集（/cases）。

use super::*;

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
