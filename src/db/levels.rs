//! XP とレベルロール。

use crate::Error;
use sqlx::{Row, SqlitePool};

/// ユーザーのXP状態。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct UserXp {
    pub xp: i64,
    pub last_message_at: i64,
}

/// ユーザーのXP状態を返す（未記録なら 0）。
pub async fn get_user_xp(pool: &SqlitePool, guild_id: i64, user_id: i64) -> Result<UserXp, Error> {
    let row =
        sqlx::query("SELECT xp, last_message_at FROM user_xp WHERE guild_id = ?1 AND user_id = ?2")
            .bind(guild_id)
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    match row {
        Some(row) => Ok(UserXp {
            xp: row.try_get("xp")?,
            last_message_at: row.try_get("last_message_at")?,
        }),
        None => Ok(UserXp::default()),
    }
}

/// XP を加算し、新しい合計を返す。last_message_at を渡すとクールダウン時刻も更新する。
pub async fn add_user_xp(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
    amount: i64,
    last_message_at: Option<i64>,
) -> Result<i64, Error> {
    let row = sqlx::query(
        "INSERT INTO user_xp (guild_id, user_id, xp, last_message_at) VALUES (?1, ?2, ?3, COALESCE(?4, 0)) \
         ON CONFLICT (guild_id, user_id) DO UPDATE SET xp = xp + excluded.xp, \
           last_message_at = COALESCE(?4, last_message_at) \
         RETURNING xp",
    )
    .bind(guild_id)
    .bind(user_id)
    .bind(amount)
    .bind(last_message_at)
    .fetch_one(pool)
    .await?;
    Ok(row.try_get("xp")?)
}

/// 発言 XP を加算する。前回の加算からクールダウンが過ぎているときだけ加算し、
/// 新しい合計を返す。クールダウン中なら None。
///
/// 判定と加算を1つの文で行う。以前は読み取り→判定→加算が別々だったため、
/// 連投した複数のメッセージが同時に判定を通り、クールダウンを無視して
/// XP が重複加算されていた。
pub async fn add_message_xp(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
    amount: i64,
    now: i64,
    cooldown_secs: i64,
) -> Result<Option<i64>, Error> {
    let row = sqlx::query(
        "INSERT INTO user_xp (guild_id, user_id, xp, last_message_at) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (guild_id, user_id) DO UPDATE SET xp = xp + excluded.xp, \
           last_message_at = excluded.last_message_at \
         WHERE user_xp.last_message_at <= ?4 - ?5 \
         RETURNING xp",
    )
    .bind(guild_id)
    .bind(user_id)
    .bind(amount)
    .bind(now)
    .bind(cooldown_secs.max(0))
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        Some(row) => Some(row.try_get("xp")?),
        None => None,
    })
}

/// XP を絶対値で設定する。
pub async fn set_user_xp(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
    xp: i64,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO user_xp (guild_id, user_id, xp, last_message_at) VALUES (?1, ?2, ?3, 0) \
         ON CONFLICT (guild_id, user_id) DO UPDATE SET xp = excluded.xp",
    )
    .bind(guild_id)
    .bind(user_id)
    .bind(xp.max(0))
    .execute(pool)
    .await?;
    Ok(())
}

/// XPランキングを降順で返す。
pub async fn xp_leaderboard(
    pool: &SqlitePool,
    guild_id: i64,
    limit: i64,
    offset: i64,
) -> Result<Vec<(i64, i64)>, Error> {
    let rows = sqlx::query(
        "SELECT user_id, xp FROM user_xp WHERE guild_id = ?1 ORDER BY xp DESC, user_id ASC LIMIT ?2 OFFSET ?3",
    )
    .bind(guild_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| Ok((row.try_get("user_id")?, row.try_get("xp")?)))
        .collect()
}

/// 自分よりXPが多い人数 + 1（= 順位）を返す。
pub async fn xp_rank_position(pool: &SqlitePool, guild_id: i64, xp: i64) -> Result<i64, Error> {
    let row = sqlx::query("SELECT COUNT(*) AS ahead FROM user_xp WHERE guild_id = ?1 AND xp > ?2")
        .bind(guild_id)
        .bind(xp)
        .fetch_one(pool)
        .await?;
    Ok(row.try_get::<i64, _>("ahead")? + 1)
}

/// レベルロールを (level 昇順) で返す。
pub async fn list_level_roles(pool: &SqlitePool, guild_id: i64) -> Result<Vec<(i64, i64)>, Error> {
    let rows = sqlx::query(
        "SELECT role_id, level FROM level_roles WHERE guild_id = ?1 ORDER BY level ASC",
    )
    .bind(guild_id)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| Ok((row.try_get("role_id")?, row.try_get("level")?)))
        .collect()
}

/// レベルロールを追加・更新する。
pub async fn upsert_level_role(
    pool: &SqlitePool,
    guild_id: i64,
    role_id: i64,
    level: i64,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO level_roles (guild_id, role_id, level) VALUES (?1, ?2, ?3) \
         ON CONFLICT (guild_id, role_id) DO UPDATE SET level = excluded.level",
    )
    .bind(guild_id)
    .bind(role_id)
    .bind(level)
    .execute(pool)
    .await?;
    Ok(())
}

/// レベルロールを削除する。
pub async fn delete_level_role(
    pool: &SqlitePool,
    guild_id: i64,
    role_id: i64,
) -> Result<bool, Error> {
    let result = sqlx::query("DELETE FROM level_roles WHERE guild_id = ?1 AND role_id = ?2")
        .bind(guild_id)
        .bind(role_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// XPを持つユーザー数（Dashboard の集計用）。
pub async fn count_xp_users(pool: &SqlitePool, guild_id: i64) -> Result<i64, Error> {
    let row = sqlx::query("SELECT COUNT(*) AS total FROM user_xp WHERE guild_id = ?1")
        .bind(guild_id)
        .fetch_one(pool)
        .await?;
    Ok(row.try_get("total")?)
}
