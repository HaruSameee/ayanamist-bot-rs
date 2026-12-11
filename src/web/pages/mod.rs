//! ダッシュボードのページ。画面のまとまりごとにファイルを分ける。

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

mod cases;
mod lists;
mod settings;

pub use cases::*;
pub use lists::*;
pub use settings::*;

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
