//! Discord REST API の読み取り専用クライアント（履歴の口で使う）。
//!
//! GET しか送らない。書き込み系のメソッドはこのモジュールに存在しない。

use reqwest::StatusCode;
use serde_json::Value;
use std::time::Duration;

pub const DEFAULT_API_BASE: &str = "https://discord.com/api/v10";

/// レート制限で待ってよい上限。これより長ければ呼び出し側に 429 を返す。
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(3);

/// 索引がまだできていないことを示す Discord のエラーコード。
pub const INDEX_NOT_READY_CODE: i64 = 110000;

#[derive(Debug)]
pub enum ApiError {
    /// Discord がエラーを返した（404・403 など）。
    Discord {
        status: StatusCode,
        code: Option<i64>,
        message: String,
    },
    /// レート制限。`retry_after` 秒後に再試行できる。
    RateLimited { retry_after: f64 },
    /// サーバーの検索索引がまだできていない（エラー 110000）。
    IndexNotReady {
        retry_after: f64,
        documents_indexed: Option<i64>,
    },
    /// 通信エラーや応答の解釈失敗。
    Transport(String),
}

pub struct DiscordApi {
    client: reqwest::Client,
    base: String,
    token: String,
}

impl DiscordApi {
    pub fn new(token: String, base: impl Into<String>) -> Self {
        Self {
            client: crate::http::build_client(crate::http::REQUEST_TIMEOUT)
                .unwrap_or_else(|_| reqwest::Client::new()),
            base: base.into().trim_end_matches('/').to_string(),
            token,
        }
    }

    /// `GET {base}{path}?{query}` を送り、JSON を返す。
    ///
    /// 短いレート制限なら1回だけ待って再試行する。
    pub async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value, ApiError> {
        let mut retried = false;
        loop {
            let response = self
                .client
                .get(format!("{}{path}", self.base))
                .header("Authorization", format!("Bot {}", self.token))
                .header(
                    "User-Agent",
                    "DiscordBot (https://github.com/HaruSameee/ayanamist-bot-rs, 0.1)",
                )
                .query(query)
                .send()
                .await
                .map_err(|e| ApiError::Transport(e.to_string()))?;
            let status = response.status();
            let body: Value = response
                .json()
                .await
                .map_err(|e| ApiError::Transport(format!("応答の JSON を解釈できません: {e}")))?;

            if body.get("code").and_then(Value::as_i64) == Some(INDEX_NOT_READY_CODE) {
                return Err(ApiError::IndexNotReady {
                    retry_after: body
                        .get("retry_after")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                    documents_indexed: body.get("documents_indexed").and_then(Value::as_i64),
                });
            }

            if status == StatusCode::TOO_MANY_REQUESTS {
                let retry_after = body
                    .get("retry_after")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0);
                let wait = Duration::from_secs_f64(retry_after.max(0.0));
                if !retried && wait <= MAX_RATE_LIMIT_WAIT {
                    retried = true;
                    tokio::time::sleep(wait).await;
                    continue;
                }
                return Err(ApiError::RateLimited { retry_after });
            }

            if !status.is_success() {
                return Err(ApiError::Discord {
                    status,
                    code: body.get("code").and_then(Value::as_i64),
                    message: body
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                });
            }
            return Ok(body);
        }
    }
}
