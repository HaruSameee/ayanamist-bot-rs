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

/// 共通レイアウト。
pub fn layout(title: &str, user_name: &str, body: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="ja">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} — ayanamist-bot Dashboard</title>
<style>
body {{ font-family: system-ui, sans-serif; background: radial-gradient(600px 300px at 15% -50px, rgba(181,64,74,.25), transparent 70%), radial-gradient(800px 400px at 90% -80px, rgba(143,37,53,.18), transparent 70%), linear-gradient(180deg, #380a15 0%, #22060f 45%, #12030a 100%); background-attachment: fixed; color: #f1e6e8; margin: 0; min-height: 100vh; }}
header {{ background: rgba(18,3,10,.85); border-bottom: 1px solid #561124; padding: 12px 20px; display: flex; gap: 16px; align-items: center; flex-wrap: wrap; }}
header a {{ color: #e0808c; text-decoration: none; }}
header a:hover {{ text-decoration: underline; }}
header .user {{ margin-left: auto; color: #c9a3ab; font-size: 0.9em; }}
main {{ max-width: 960px; margin: 0 auto; padding: 20px; }}
a {{ color: #e0808c; }}
table {{ border-collapse: collapse; width: 100%; margin: 12px 0; }}
th, td {{ border: 1px solid #561124; padding: 6px 10px; text-align: left; font-size: 0.95em; }}
th {{ background: #380a15; color: #f8ecea; }}
.card {{ background: rgba(56,10,21,.5); border: 1px solid #561124; border-radius: 10px; padding: 16px; margin: 12px 0; }}
textarea {{ width: 100%; min-height: 320px; background: #1c040c; color: #f1e6e8; border: 1px solid #721a2b; border-radius: 6px; padding: 10px; font-family: ui-monospace, monospace; }}
textarea.small {{ min-height: 90px; }}
input[type=text], input[type=number], select {{ background: #1c040c; color: #f1e6e8; border: 1px solid #721a2b; border-radius: 6px; padding: 6px 10px; }}
button {{ background: #8f2535; color: #f8ecea; border: none; border-radius: 6px; padding: 8px 16px; cursor: pointer; }}
button:hover {{ background: #b5404a; }}
button.subtle {{ background: #380a15; border: 1px solid #561124; }}
.error {{ background: #721a2b; border-left: 4px solid #f8ecea; padding: 10px 14px; border-radius: 6px; }}
.ok {{ background: #561124; border-left: 4px solid #e0808c; padding: 10px 14px; border-radius: 6px; }}
.muted {{ color: #c9a3ab; }}
fieldset {{ border: 1px solid #561124; border-radius: 10px; margin: 16px 0; padding: 8px 16px 16px; background: rgba(34,6,15,.45); }}
legend {{ color: #f8ecea; font-weight: 600; padding: 0 8px; }}
.field {{ margin: 10px 0; display: flex; gap: 12px; align-items: center; flex-wrap: wrap; }}
.field label, .flabel {{ min-width: 280px; }}
.field input[type=text], .field input[type=number], .field select, .field textarea {{ flex: 1; min-width: 160px; width: auto; }}
.pair input {{ width: 90px; }}
label.check {{ display: block; margin: 10px 0; cursor: pointer; }}
input[type=checkbox] {{ accent-color: #b5404a; width: 16px; height: 16px; vertical-align: -3px; }}
</style>
</head>
<body>
<header>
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
</html>"#,
        title = esc(title),
        user = esc(user_name),
        body = body
    )
}

/// ログイン前の単独ページ。
pub fn plain_page(title: &str, body: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="ja">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} — ayanamist-bot Dashboard</title>
<style>
body {{ font-family: system-ui, sans-serif; background: radial-gradient(600px 300px at 15% -50px, rgba(181,64,74,.25), transparent 70%), linear-gradient(180deg, #380a15 0%, #22060f 45%, #12030a 100%); background-attachment: fixed; color: #f1e6e8; margin: 0; min-height: 100vh; }}
main {{ max-width: 640px; margin: 60px auto; padding: 20px; text-align: center; }}
a.button {{ display: inline-block; background: #8f2535; color: #f8ecea; padding: 12px 24px; border-radius: 8px; text-decoration: none; }}
a.button:hover {{ background: #b5404a; }}
.error {{ background: #721a2b; border-left: 4px solid #f8ecea; padding: 10px 14px; border-radius: 6px; }}
</style>
</head>
<body><main><h1>{title}</h1>{body}</main></body>
</html>"#,
        title = esc(title),
        body = body
    )
}

/// ルーターを構築する。
pub fn router(state: WebState) -> Router {
    Router::new()
        .route("/", get(pages::home))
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
