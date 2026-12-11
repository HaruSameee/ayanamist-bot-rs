//! だれだ（ポケモン当て）の結果・ランキング、認証ログ、参加記録。

use crate::Error;
use sqlx::{Row, SqlitePool};

pub async fn insert_dareda_result(
    pool: &SqlitePool,
    user_id: u64,
    pokemon_id: i16,
    is_correct: bool,
    attempts: u32,
    answered_at: i64,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO dareda_result (user_id, pokemon_id, is_correct, attempts, answered_at) VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(user_id as i64)
    .bind(pokemon_id as i64)
    .bind(is_correct)
    .bind(attempts as i64)
    .bind(answered_at)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn insert_verify_log(
    pool: &SqlitePool,
    user_id: u64,
    result: &str,
    at: i64,
) -> Result<(), Error> {
    sqlx::query("INSERT INTO verify_log (user_id, result, at) VALUES (?1, ?2, ?3)")
        .bind(user_id as i64)
        .bind(result)
        .bind(at)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn insert_member_join(
    pool: &SqlitePool,
    user_id: u64,
    joined_at: i64,
    account_created_at: i64,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO member_join (user_id, joined_at, account_created_at) VALUES (?1, ?2, ?3)",
    )
    .bind(user_id as i64)
    .bind(joined_at)
    .bind(account_created_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// ランキングの集計期間。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    All,
    Month,
    Week,
}

impl Period {
    pub(crate) fn cutoff(self, now: i64) -> Option<i64> {
        match self {
            Period::All => None,
            Period::Month => Some(now - 30 * 24 * 60 * 60),
            Period::Week => Some(now - 7 * 24 * 60 * 60),
        }
    }
}

#[derive(Debug)]
pub struct RankingRow {
    pub user_id: i64,
    pub correct_count: i64,
    pub avg_attempts: f64,
}

/// 正解数の多い順のランキングを返す。
/// 同数の場合は正解時の平均試行回数の少ない方、さらに同値なら先に到達した方が上位。
pub async fn dareda_ranking(
    pool: &SqlitePool,
    period: Period,
    now: i64,
    limit: i64,
) -> Result<Vec<RankingRow>, Error> {
    let cutoff = period.cutoff(now);
    let rows = sqlx::query(
        "SELECT user_id, \
                SUM(is_correct) AS correct_count, \
                AVG(CASE WHEN is_correct = 1 THEN CAST(attempts AS REAL) END) AS avg_attempts, \
                MAX(CASE WHEN is_correct = 1 THEN answered_at END) AS reached_at \
         FROM dareda_result \
         WHERE (?1 IS NULL OR answered_at >= ?1) \
         GROUP BY user_id \
         HAVING SUM(is_correct) > 0 \
         ORDER BY correct_count DESC, avg_attempts ASC, reached_at ASC \
         LIMIT ?2",
    )
    .bind(cutoff)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    rows.iter()
        .map(|row| {
            Ok(RankingRow {
                user_id: row.try_get("user_id")?,
                correct_count: row.try_get("correct_count")?,
                avg_attempts: row.try_get("avg_attempts")?,
            })
        })
        .collect()
}

#[derive(Debug)]
pub struct DaredaHistoryEntry {
    pub pokemon_id: i64,
    pub is_correct: bool,
    pub attempts: i64,
    pub answered_at: i64,
}

#[derive(Debug)]
pub struct DaredaStats {
    pub correct_count: i64,
    pub total_count: i64,
    pub avg_attempts: Option<f64>,
    pub recent: Vec<DaredaHistoryEntry>,
}

pub async fn dareda_stats(pool: &SqlitePool, user_id: u64) -> Result<DaredaStats, Error> {
    let row = sqlx::query(
        "SELECT COALESCE(SUM(is_correct), 0) AS correct_count, \
                COUNT(*) AS total_count, \
                AVG(CAST(attempts AS REAL)) AS avg_attempts \
         FROM dareda_result WHERE user_id = ?1",
    )
    .bind(user_id as i64)
    .fetch_one(pool)
    .await?;

    let recent_rows = sqlx::query(
        "SELECT pokemon_id, is_correct, attempts, answered_at \
         FROM dareda_result WHERE user_id = ?1 \
         ORDER BY answered_at DESC, id DESC LIMIT 10",
    )
    .bind(user_id as i64)
    .fetch_all(pool)
    .await?;

    let recent = recent_rows
        .iter()
        .map(|row| {
            Ok(DaredaHistoryEntry {
                pokemon_id: row.try_get("pokemon_id")?,
                is_correct: row.try_get("is_correct")?,
                attempts: row.try_get("attempts")?,
                answered_at: row.try_get("answered_at")?,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;

    Ok(DaredaStats {
        correct_count: row.try_get("correct_count")?,
        total_count: row.try_get("total_count")?,
        avg_attempts: row.try_get("avg_attempts")?,
        recent,
    })
}
