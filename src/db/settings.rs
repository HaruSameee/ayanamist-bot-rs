//! 機能ごとの設定（guild_settings）。

use crate::Error;
use sqlx::{Row, SqlitePool};

/// 保存済みの全設定を (guild_id, module, settings_json) で返す。
pub async fn load_all_settings(pool: &SqlitePool) -> Result<Vec<(i64, String, String)>, Error> {
    let rows = sqlx::query("SELECT guild_id, module, settings FROM guild_settings")
        .fetch_all(pool)
        .await?;
    rows.iter()
        .map(|row| {
            Ok((
                row.try_get("guild_id")?,
                row.try_get("module")?,
                row.try_get("settings")?,
            ))
        })
        .collect()
}

/// 設定を保存する（既にあれば上書き）。
pub async fn upsert_setting(
    pool: &SqlitePool,
    guild_id: i64,
    module: &str,
    settings_json: &str,
    updated_at: i64,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO guild_settings (guild_id, module, settings, updated_at) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (guild_id, module) DO UPDATE SET settings = excluded.settings, updated_at = excluded.updated_at",
    )
    .bind(guild_id)
    .bind(module)
    .bind(settings_json)
    .bind(updated_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// 設定が無い場合だけ保存する。保存した場合は true。
pub async fn insert_setting_if_absent(
    pool: &SqlitePool,
    guild_id: i64,
    module: &str,
    settings_json: &str,
    updated_at: i64,
) -> Result<bool, Error> {
    let result = sqlx::query(
        "INSERT OR IGNORE INTO guild_settings (guild_id, module, settings, updated_at) VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(guild_id)
    .bind(module)
    .bind(settings_json)
    .bind(updated_at)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}
