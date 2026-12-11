//! 隔離とチャンネルロックの状態。

use crate::Error;
use sqlx::{Row, SqlitePool};

/// 隔離レコードを保存する（既にあれば上書き）。
pub async fn insert_quarantine(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
    saved_roles: &[i64],
    reason: Option<&str>,
    author_id: i64,
    created_at: i64,
) -> Result<(), Error> {
    let roles_json = serde_json::to_string(saved_roles)?;
    sqlx::query(
        "INSERT INTO quarantine (guild_id, user_id, saved_roles, reason, author_id, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT (guild_id, user_id) DO UPDATE SET saved_roles = excluded.saved_roles, \
           reason = excluded.reason, author_id = excluded.author_id, created_at = excluded.created_at",
    )
    .bind(guild_id)
    .bind(user_id)
    .bind(roles_json)
    .bind(reason)
    .bind(author_id)
    .bind(created_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// 隔離レコード（保存ロール一覧）を返す。
pub async fn get_quarantine(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
) -> Result<Option<Vec<i64>>, Error> {
    let row =
        sqlx::query("SELECT saved_roles FROM quarantine WHERE guild_id = ?1 AND user_id = ?2")
            .bind(guild_id)
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    match row {
        Some(row) => {
            let json: String = row.try_get("saved_roles")?;
            Ok(Some(serde_json::from_str(&json)?))
        }
        None => Ok(None),
    }
}

/// 隔離レコード（保存ロール＋監査情報）。解除失敗時の復旧に使う。
#[derive(Debug, Clone)]
pub struct QuarantineRecord {
    pub saved_roles: Vec<i64>,
    pub reason: Option<String>,
    pub author_id: i64,
    pub created_at: i64,
}

pub async fn get_quarantine_record(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
) -> Result<Option<QuarantineRecord>, Error> {
    let row = sqlx::query(
        "SELECT saved_roles, reason, author_id, created_at FROM quarantine \
         WHERE guild_id = ?1 AND user_id = ?2",
    )
    .bind(guild_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => {
            use sqlx::Row;
            let json: String = row.try_get("saved_roles")?;
            Ok(Some(QuarantineRecord {
                saved_roles: serde_json::from_str(&json)?,
                reason: row.try_get("reason")?,
                author_id: row.try_get("author_id")?,
                created_at: row.try_get("created_at")?,
            }))
        }
        None => Ok(None),
    }
}

/// 隔離レコードを削除する。
pub async fn delete_quarantine(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
) -> Result<bool, Error> {
    let result = sqlx::query("DELETE FROM quarantine WHERE guild_id = ?1 AND user_id = ?2")
        .bind(guild_id)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// ロックダウン前の @everyone 上書き状態。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelLockState {
    pub had_overwrite: bool,
    pub prev_allow_bits: i64,
    pub prev_deny_bits: i64,
}

pub async fn get_channel_lock_state(
    pool: &SqlitePool,
    guild_id: i64,
    channel_id: i64,
) -> Result<Option<ChannelLockState>, Error> {
    let row = sqlx::query(
        "SELECT had_overwrite, prev_allow_bits, prev_deny_bits FROM channel_lock_state \
         WHERE guild_id = ?1 AND channel_id = ?2",
    )
    .bind(guild_id)
    .bind(channel_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => {
            use sqlx::Row;
            Ok(Some(ChannelLockState {
                had_overwrite: row.get::<i64, _>(0) != 0,
                prev_allow_bits: row.get::<i64, _>(1),
                prev_deny_bits: row.get::<i64, _>(2),
            }))
        }
        None => Ok(None),
    }
}

pub async fn upsert_channel_lock_state(
    pool: &SqlitePool,
    guild_id: i64,
    channel_id: i64,
    state: &ChannelLockState,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO channel_lock_state (guild_id, channel_id, had_overwrite, prev_allow_bits, prev_deny_bits) \
         VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(guild_id, channel_id) DO UPDATE SET \
         had_overwrite = excluded.had_overwrite, \
         prev_allow_bits = excluded.prev_allow_bits, \
         prev_deny_bits = excluded.prev_deny_bits",
    )
    .bind(guild_id)
    .bind(channel_id)
    .bind(state.had_overwrite as i64)
    .bind(state.prev_allow_bits)
    .bind(state.prev_deny_bits)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_channel_lock_state(
    pool: &SqlitePool,
    guild_id: i64,
    channel_id: i64,
) -> Result<bool, Error> {
    let result =
        sqlx::query("DELETE FROM channel_lock_state WHERE guild_id = ?1 AND channel_id = ?2")
            .bind(guild_id)
            .bind(channel_id)
            .execute(pool)
            .await?;
    Ok(result.rows_affected() > 0)
}

/// 隔離中メンバーの一覧を返す。
pub async fn list_quarantine(
    pool: &SqlitePool,
    guild_id: i64,
) -> Result<Vec<(i64, Option<String>, i64, i64)>, Error> {
    let rows = sqlx::query(
        "SELECT user_id, reason, author_id, created_at FROM quarantine WHERE guild_id = ?1 ORDER BY created_at ASC",
    )
    .bind(guild_id)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok((
                row.try_get("user_id")?,
                row.try_get("reason")?,
                row.try_get("author_id")?,
                row.try_get("created_at")?,
            ))
        })
        .collect()
}
