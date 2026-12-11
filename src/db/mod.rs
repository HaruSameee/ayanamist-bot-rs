//! SQLite へのアクセス。テーブルのまとまりごとにファイルを分け、
//! 呼び出し側は今までどおり `db::関数名` で使えるように再公開する。

use crate::Error;
use sqlx::SqlitePool;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_DATABASE_PATH: &str = "data/bot.db";

/// 書き込み競合時に即エラー（SQLITE_BUSY）を返さないための待機時間。
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// 現在時刻を unix epoch 秒で返す。
pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// migrations ディレクトリのマイグレーションを適用する。
async fn run_migrations(pool: &SqlitePool) -> Result<(), Error> {
    Migrator::new(std::path::Path::new("./migrations"))
        .await?
        .run(pool)
        .await?;
    Ok(())
}

/// SQLite に接続し、WAL・外部キーを有効化した上でマイグレーションを適用する。
pub async fn connect(path: &str) -> Result<SqlitePool, Error> {
    if let Some(parent) = std::path::Path::new(path).parent()
        && !parent.as_os_str().is_empty()
    {
        tokio::fs::create_dir_all(parent).await?;
    }

    let options = SqliteConnectOptions::from_str(path)?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true)
        .busy_timeout(BUSY_TIMEOUT);

    let pool = SqlitePoolOptions::new().connect_with(options).await?;
    run_migrations(&pool).await?;
    Ok(pool)
}

mod activity;
mod invites;
mod levels;
mod moderation;
mod security;
mod settings;

pub use activity::*;
pub use invites::*;
pub use levels::*;
pub use moderation::*;
pub use security::*;
pub use settings::*;

#[cfg(test)]
mod tests;
