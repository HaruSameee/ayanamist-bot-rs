//! モデレーションのケースとメモ。

use crate::Error;
use sqlx::{Row, SqlitePool};

/// モデレーションケース（処分1件分）。
#[derive(Debug, Clone)]
pub struct ModCase {
    pub id: i64,
    pub guild_id: i64,
    pub user_id: i64,
    pub moderator_id: i64,
    pub action: String,
    pub reason: Option<String>,
    pub points: i64,
    pub active: bool,
    pub created_at: i64,
}

fn mod_case_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<ModCase, Error> {
    Ok(ModCase {
        id: row.try_get("id")?,
        guild_id: row.try_get("guild_id")?,
        user_id: row.try_get("user_id")?,
        moderator_id: row.try_get("moderator_id")?,
        action: row.try_get("action")?,
        reason: row.try_get("reason")?,
        points: row.try_get("points")?,
        active: row.try_get::<i64, _>("active")? != 0,
        created_at: row.try_get("created_at")?,
    })
}

/// ケースを記録し、発行されたケース番号を返す。
#[allow(clippy::too_many_arguments)]
pub async fn insert_mod_case(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
    moderator_id: i64,
    action: &str,
    reason: Option<&str>,
    points: i64,
    created_at: i64,
) -> Result<i64, Error> {
    let result = sqlx::query(
        "INSERT INTO mod_cases (guild_id, user_id, moderator_id, action, reason, points, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(guild_id)
    .bind(user_id)
    .bind(moderator_id)
    .bind(action)
    .bind(reason)
    .bind(points)
    .bind(created_at)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

/// ケースを1件取得する。
pub async fn get_mod_case(pool: &SqlitePool, id: i64) -> Result<Option<ModCase>, Error> {
    let row = sqlx::query(
        "SELECT id, guild_id, user_id, moderator_id, action, reason, points, active, created_at \
         FROM mod_cases WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(mod_case_from_row).transpose()
}

/// ケースを新しい順に取得する。user_id / action を指定すると絞り込む。
pub async fn list_mod_cases(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: Option<i64>,
    action: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ModCase>, Error> {
    let rows = sqlx::query(
        "SELECT id, guild_id, user_id, moderator_id, action, reason, points, active, created_at \
         FROM mod_cases \
         WHERE guild_id = ?1 AND (?2 IS NULL OR user_id = ?2) AND (?3 IS NULL OR action = ?3) \
         ORDER BY id DESC LIMIT ?4 OFFSET ?5",
    )
    .bind(guild_id)
    .bind(user_id)
    .bind(action)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    rows.iter().map(mod_case_from_row).collect()
}

/// ケースの理由を書き換える。
pub async fn update_mod_case_reason(
    pool: &SqlitePool,
    id: i64,
    reason: Option<&str>,
) -> Result<bool, Error> {
    let result = sqlx::query("UPDATE mod_cases SET reason = ?2 WHERE id = ?1")
        .bind(id)
        .bind(reason)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// ケースの有効/無効を切り替える。無効なケースは警告ポイントに数えない。
pub async fn set_mod_case_active(pool: &SqlitePool, id: i64, active: bool) -> Result<bool, Error> {
    let result = sqlx::query("UPDATE mod_cases SET active = ?2 WHERE id = ?1")
        .bind(id)
        .bind(active as i64)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// 有効な警告ケースのポイント合計。
pub async fn sum_warn_points(pool: &SqlitePool, guild_id: i64, user_id: i64) -> Result<i64, Error> {
    let row = sqlx::query(
        "SELECT COALESCE(SUM(points), 0) AS total FROM mod_cases \
         WHERE guild_id = ?1 AND user_id = ?2 AND action = 'warn' AND active = 1",
    )
    .bind(guild_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(row.try_get("total")?)
}

/// スタッフ用メモ。
#[derive(Debug, Clone)]
pub struct ModNote {
    pub id: i64,
    // 行マッピング用に保持している（表示側では使わない）
    #[allow(dead_code)]
    pub guild_id: i64,
    #[allow(dead_code)]
    pub user_id: i64,
    pub author_id: i64,
    pub body: String,
    pub created_at: i64,
}

/// メモを追加し、発行されたメモIDを返す。
pub async fn insert_mod_note(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
    author_id: i64,
    body: &str,
    created_at: i64,
) -> Result<i64, Error> {
    let result = sqlx::query(
        "INSERT INTO mod_notes (guild_id, user_id, author_id, body, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(guild_id)
    .bind(user_id)
    .bind(author_id)
    .bind(body)
    .bind(created_at)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

/// メンバーのメモを新しい順に返す。
pub async fn list_mod_notes(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
) -> Result<Vec<ModNote>, Error> {
    let rows = sqlx::query(
        "SELECT id, guild_id, user_id, author_id, body, created_at FROM mod_notes \
         WHERE guild_id = ?1 AND user_id = ?2 ORDER BY id DESC",
    )
    .bind(guild_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ModNote {
                id: row.try_get("id")?,
                guild_id: row.try_get("guild_id")?,
                user_id: row.try_get("user_id")?,
                author_id: row.try_get("author_id")?,
                body: row.try_get("body")?,
                created_at: row.try_get("created_at")?,
            })
        })
        .collect()
}

/// メモを削除する。削除できたら true。
pub async fn delete_mod_note(pool: &SqlitePool, id: i64) -> Result<bool, Error> {
    let result = sqlx::query("DELETE FROM mod_notes WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// モデレーションケースの総数（Dashboard の集計用）。
pub async fn count_mod_cases(pool: &SqlitePool, guild_id: i64) -> Result<i64, Error> {
    let row = sqlx::query("SELECT COUNT(*) AS total FROM mod_cases WHERE guild_id = ?1")
        .bind(guild_id)
        .fetch_one(pool)
        .await?;
    Ok(row.try_get("total")?)
}
