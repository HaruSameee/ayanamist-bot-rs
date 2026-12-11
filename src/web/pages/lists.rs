//! 一覧ページ（レベル・招待・隔離）。

use super::*;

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
