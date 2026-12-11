pub mod assets;
pub mod auth;
pub mod pages;
pub mod security_form;

#[cfg(test)]
mod preview;

use crate::Error;
use crate::config::Config;
use crate::settings::Settings;
use axum::Router;
use axum::routing::{get, post};
use poise::serenity_prelude as serenity;
use sqlx::SqlitePool;
use std::sync::Arc;

/// Dashboard の共有状態。bot 本体と同じ DB・設定キャッシュを共有する。
#[derive(Clone)]
pub struct WebState {
    pub config: Config,
    pub db: SqlitePool,
    pub settings: Settings,
    /// Bot トークンで作った HTTP クライアント（スタッフ判定に使う）。
    pub http: Arc<serenity::Http>,
    pub client_id: String,
    pub client_secret: String,
    /// 公開 URL（末尾スラッシュなし）。OAuth の redirect_uri を組み立てる。
    pub public_url: String,
    /// セッション Cookie の署名鍵。
    pub session_secret: Vec<u8>,
    /// サーバーオーナー以外でオーナー扱いするユーザーID（環境変数 DASHBOARD_OWNER_IDS）。
    pub extra_owner_ids: Vec<u64>,
    /// プロセス起動時刻（unix）。
    pub started_at: i64,
}

impl WebState {
    pub fn guild_id(&self) -> u64 {
        self.config.guild.guild_id.get()
    }

    pub fn redirect_uri(&self) -> String {
        format!("{}/auth/callback", self.public_url)
    }
}

/// HTML エスケープ。
pub fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// パーセントエンコード（URL クエリ用）。
pub fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 管理画面の共通スタイル。illusion 公式サイト（MUI のダーク配色・紺の背景・
/// レンガ模様）に寄せている。フォントは bot が同梱して配信する（[`assets`]）。
const BASE_CSS: &str = r#"
:root {
  --bg: #000d1a;
  --paper: rgba(255,255,255,.05);
  --paper-strong: rgba(255,255,255,.08);
  --line: rgba(255,255,255,.12);
  --text: #fff;
  --text2: rgba(255,255,255,.7);
  --primary: #90caf9;
  --primary-hover: #42a5f5;
  --on-primary: rgba(0,0,0,.87);
  --error: #f44336;
  --success: #66bb6a;
  --gap: rgb(1,2,7);
  --brick: rgb(6,14,28);
  --brick-accent: rgb(4,10,28);
}
* { box-sizing: border-box; }
body { font-family: "M PLUS Rounded 1c", system-ui, sans-serif; background: var(--bg); color: var(--text); margin: 0; min-height: 100vh; line-height: 1.6; }
.brick { background:
    linear-gradient(to bottom, var(--bg) 0%, transparent 25%, transparent 75%, var(--bg) 100%),
    conic-gradient(at 5% 45%, var(--brick) 90deg, transparent 90deg) 0 0 / 40px 40px,
    conic-gradient(at 5% 45%, var(--brick-accent) 90deg, transparent 90deg) 20px 20px / 40px 40px,
    var(--gap); }
header { padding: 18px 20px; display: flex; gap: 6px 18px; align-items: center; flex-wrap: wrap; border-bottom: 1px solid var(--line); }
header strong { font-size: 1.15em; letter-spacing: .04em; margin-right: 6px; }
header a { color: var(--text2); text-decoration: none; padding: 2px 0; border-bottom: 2px solid transparent; }
header a:hover { color: var(--primary); border-bottom-color: var(--primary); }
header .user { margin-left: auto; color: var(--text2); font-size: .9em; }
main { max-width: 960px; margin: 0 auto; padding: 24px 20px 48px; }
h1 { font-weight: 700; letter-spacing: .02em; }
h2 { font-size: 1.15em; margin: 0 0 8px; }
a { color: var(--primary); }
a:hover { color: var(--primary-hover); }
table { border-collapse: collapse; width: 100%; margin: 12px 0; background: var(--paper); border-radius: 4px; overflow: hidden; }
th, td { border-bottom: 1px solid var(--line); padding: 8px 12px; text-align: left; font-size: .95em; }
th { color: var(--text2); font-weight: 500; background: var(--paper-strong); }
tr:last-child td { border-bottom: none; }
.card { background: var(--paper); border: 1px solid var(--line); border-radius: 4px; padding: 16px; margin: 12px 0; box-shadow: 0 2px 1px -1px rgba(0,0,0,.2), 0 1px 1px 0 rgba(0,0,0,.14), 0 1px 3px 0 rgba(0,0,0,.12); }
textarea { width: 100%; min-height: 320px; background: rgba(0,0,0,.25); color: var(--text); border: 1px solid rgba(255,255,255,.23); border-radius: 4px; padding: 10px; font-family: Kosugi, ui-monospace, monospace; }
textarea.small { min-height: 90px; }
input[type=text], input[type=number], select { background: rgba(0,0,0,.25); color: var(--text); border: 1px solid rgba(255,255,255,.23); border-radius: 4px; padding: 6px 10px; font: inherit; }
textarea:focus, input:focus, select:focus { outline: none; border-color: var(--primary); box-shadow: 0 0 0 1px var(--primary); }
button { background: var(--primary); color: var(--on-primary); border: none; border-radius: 4px; padding: 6px 16px; font: inherit; font-weight: 500; letter-spacing: .02em; cursor: pointer; }
button:hover { background: var(--primary-hover); }
button.subtle { background: transparent; color: var(--primary); border: 1px solid rgba(144,202,249,.5); }
button.subtle:hover { background: rgba(144,202,249,.08); border-color: var(--primary); }
.error { background: rgba(244,67,54,.12); border-left: 4px solid var(--error); padding: 10px 14px; border-radius: 4px; }
.ok { background: rgba(102,187,106,.12); border-left: 4px solid var(--success); padding: 10px 14px; border-radius: 4px; }
.muted { color: var(--text2); }
fieldset { border: 1px solid var(--line); border-radius: 4px; margin: 16px 0; padding: 8px 16px 16px; background: var(--paper); }
legend { color: var(--text); font-weight: 600; padding: 0 8px; }
.field { margin: 10px 0; display: flex; gap: 12px; align-items: center; flex-wrap: wrap; }
.field label, .flabel { min-width: 280px; }
.field input[type=text], .field input[type=number], .field select, .field textarea { flex: 1; min-width: 160px; width: auto; }
.pair input { width: 90px; }
label.check { display: block; margin: 10px 0; cursor: pointer; }
input[type=checkbox] { accent-color: var(--primary); width: 16px; height: 16px; vertical-align: -3px; }
.plain { max-width: 640px; margin: 0 auto; padding: 80px 20px; text-align: center; }
a.button { display: inline-block; background: var(--primary); color: var(--on-primary); padding: 10px 24px; border-radius: 4px; text-decoration: none; font-weight: 500; }
a.button:hover { background: var(--primary-hover); color: var(--on-primary); }
"#;

/// 共通レイアウト。
pub fn layout(title: &str, user_name: &str, body: &str) -> String {
    format!(
        r##"<!DOCTYPE html>
<html lang="ja">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="theme-color" content="#000d1a">
<title>{title} — ayanamist-bot Dashboard</title>
<style>
{fonts}{css}
</style>
</head>
<body>
<header class="brick">
<strong>ayanamist-bot</strong>
<a href="/">ホーム</a>
<a href="/settings">機能設定</a>
<a href="/cases">モデレーション履歴</a>
<a href="/levels">レベル</a>
<a href="/invites">招待</a>
<a href="/quarantine">隔離中</a>
<span class="user">{user} <form method="post" action="/auth/logout" style="display:inline"><button class="subtle" type="submit">ログアウト</button></form></span>
</header>
<main>
<h1>{title}</h1>
{body}
</main>
</body>
</html>"##,
        title = esc(title),
        user = esc(user_name),
        body = body,
        fonts = assets::FONT_FACE_CSS,
        css = BASE_CSS
    )
}

/// ログイン前の単独ページ。
pub fn plain_page(title: &str, body: &str) -> String {
    format!(
        r##"<!DOCTYPE html>
<html lang="ja">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="theme-color" content="#000d1a">
<title>{title} — ayanamist-bot Dashboard</title>
<style>
{fonts}{css}
</style>
</head>
<body class="brick"><main class="plain"><h1>{title}</h1>{body}</main></body>
</html>"##,
        title = esc(title),
        body = body,
        fonts = assets::FONT_FACE_CSS,
        css = BASE_CSS
    )
}

/// ルーターを構築する。
pub fn router(state: WebState) -> Router {
    Router::new()
        .route("/", get(pages::home))
        .route("/assets/fonts/{name}", get(assets::font))
        .route("/auth/login", get(auth::login))
        .route("/auth/callback", get(auth::callback))
        .route("/auth/logout", post(auth::logout))
        .route("/settings", get(pages::settings_index))
        .route(
            "/settings/{module}",
            get(pages::settings_edit).post(pages::settings_save),
        )
        .route("/settings/{module}/toggle", post(pages::settings_toggle))
        .route(
            "/settings/security/form",
            post(pages::settings_save_security_form),
        )
        .route("/cases", get(pages::cases))
        .route("/cases/{id}", get(pages::case_detail))
        .route("/cases/{id}/reason", post(pages::case_reason))
        .route("/cases/{id}/toggle", post(pages::case_toggle))
        .route("/levels", get(pages::levels_page))
        .route("/invites", get(pages::invites_page))
        .route("/quarantine", get(pages::quarantine_page))
        .with_state(state)
}

/// Dashboard サーバーを起動する（戻らない）。
pub async fn serve(state: WebState, bind: &str) -> Result<(), Error> {
    let listener = tokio::net::TcpListener::bind(bind).await?;
    tracing::info!(
        "Dashboard を起動しました: {bind}（公開 URL: {}）",
        state.public_url
    );
    axum::serve(listener, router(state)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    async fn test_state() -> WebState {
        // テストごとに一意なディレクトリにする。同じ DB ファイルを共有すると
        // 並行実行でマイグレーションが競合して失敗する。
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ayanamist-web-test-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.db");
        let pool = crate::db::connect(db_path.to_str().unwrap()).await.unwrap();
        let settings = crate::settings::Settings::load(pool.clone()).await.unwrap();
        let config = Config {
            guild: crate::config::Guild {
                guild_id: serenity::GuildId::new(1),
                staff_role_id: serenity::RoleId::new(2),
            },
            verify: crate::config::Verify {
                captcha_default_permission: "0".to_string(),
                verify_role_id: serenity::RoleId::new(3),
            },
            greeter: crate::config::Greeter {
                channel_id: serenity::ChannelId::new(4),
            },
            pokemon: crate::config::Pokemon {
                max_retry: 3,
                time_limit: std::time::Duration::from_secs(60),
            },
            database: Default::default(),
            dashboard: Default::default(),
            history: Default::default(),
        };
        WebState {
            config,
            db: pool,
            settings,
            http: Arc::new(serenity::Http::new("dummy-token")),
            client_id: "1".to_string(),
            client_secret: "secret".to_string(),
            public_url: "http://localhost:8080".to_string(),
            session_secret: vec![7u8; 32],
            extra_owner_ids: Vec::new(),
            started_at: 0,
        }
    }

    #[tokio::test]
    async fn home_shows_login_page_when_logged_out() {
        let app = router(test_state().await);
        let response = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&body).contains("Discord でログイン"));
    }

    #[tokio::test]
    async fn protected_page_redirects_to_login() {
        let app = router(test_state().await);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/settings")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(response.status().is_redirection());
        assert_eq!(response.headers().get("location").unwrap(), "/auth/login");
    }
}
