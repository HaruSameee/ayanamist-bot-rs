use crate::Error;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};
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
pub async fn set_mod_case_active(
    pool: &SqlitePool,
    id: i64,
    active: bool,
) -> Result<bool, Error> {
    let result = sqlx::query("UPDATE mod_cases SET active = ?2 WHERE id = ?1")
        .bind(id)
        .bind(active as i64)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// 有効な警告ケースのポイント合計。
pub async fn sum_warn_points(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
) -> Result<i64, Error> {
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
    pub guild_id: i64,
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

#[cfg(test)]
mod tests {
    use super::*;

    async fn test_pool() -> SqlitePool {
        // インメモリ DB は接続ごとに別データベースになるため、プールは1接続に固定する
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        run_migrations(&pool).await.unwrap();
        pool
    }

    async fn add_result(
        pool: &SqlitePool,
        user_id: u64,
        pokemon_id: i16,
        is_correct: bool,
        attempts: u32,
        answered_at: i64,
    ) {
        insert_dareda_result(pool, user_id, pokemon_id, is_correct, attempts, answered_at)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn migrations_create_tables() {
        let pool = test_pool().await;
        insert_verify_log(&pool, 1, "success", 100).await.unwrap();
        insert_member_join(&pool, 1, 100, 50).await.unwrap();
        add_result(&pool, 1, 25, true, 1, 100).await;
    }

    #[tokio::test]
    async fn verify_log_rejects_invalid_result() {
        let pool = test_pool().await;
        let result = insert_verify_log(&pool, 1, "unknown", 100).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn ranking_orders_by_correct_count() {
        let pool = test_pool().await;
        for i in 0..3 {
            add_result(&pool, 1, 1, true, 1, 100 + i).await;
        }
        add_result(&pool, 2, 1, true, 1, 100).await;

        let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].user_id, 1);
        assert_eq!(rows[0].correct_count, 3);
        assert_eq!(rows[1].user_id, 2);
    }

    #[tokio::test]
    async fn ranking_tiebreaks_by_avg_attempts() {
        let pool = test_pool().await;
        // 正解数同数（1）。平均試行回数が少ない user 2 が上位
        add_result(&pool, 1, 1, true, 3, 100).await;
        add_result(&pool, 2, 1, true, 1, 200).await;

        let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
        assert_eq!(rows[0].user_id, 2);
        assert_eq!(rows[1].user_id, 1);
    }

    #[tokio::test]
    async fn ranking_tiebreaks_by_first_reached() {
        let pool = test_pool().await;
        // 正解数同数（1）・平均試行回数同数（1.0）の3人。先に到達した順に user 2, 1, 3
        add_result(&pool, 1, 1, true, 1, 200).await;
        add_result(&pool, 2, 1, true, 1, 100).await;
        add_result(&pool, 3, 1, true, 1, 300).await;

        let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].user_id, 2);
        assert_eq!(rows[1].user_id, 1);
        assert_eq!(rows[2].user_id, 3);
    }

    #[tokio::test]
    async fn ranking_week_boundary() {
        let pool = test_pool().await;
        let now = 1_000_000;
        let cutoff = now - 7 * 24 * 60 * 60;
        add_result(&pool, 1, 1, true, 1, cutoff - 1).await; // 範囲外
        add_result(&pool, 2, 1, true, 1, cutoff).await; // 境界（含む）
        add_result(&pool, 3, 1, true, 1, cutoff + 1).await; // 範囲内

        let rows = dareda_ranking(&pool, Period::Week, now, 10).await.unwrap();
        let ids: Vec<i64> = rows.iter().map(|r| r.user_id).collect();
        assert_eq!(ids, vec![2, 3]);
    }

    #[tokio::test]
    async fn ranking_month_boundary() {
        let pool = test_pool().await;
        let now = 10_000_000;
        let cutoff = now - 30 * 24 * 60 * 60;
        add_result(&pool, 1, 1, true, 1, cutoff - 1).await;
        add_result(&pool, 2, 1, true, 1, cutoff).await;

        let rows = dareda_ranking(&pool, Period::Month, now, 10).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].user_id, 2);
    }

    #[tokio::test]
    async fn ranking_all_includes_old_entries() {
        let pool = test_pool().await;
        add_result(&pool, 1, 1, true, 1, 1).await;

        let rows = dareda_ranking(&pool, Period::All, 10_000_000, 10)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
    }

    #[tokio::test]
    async fn ranking_empty_when_no_correct_answers() {
        let pool = test_pool().await;
        add_result(&pool, 1, 1, false, 3, 100).await;

        let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
        assert!(rows.is_empty());
    }

    #[tokio::test]
    async fn ranking_limits_to_top_10() {
        let pool = test_pool().await;
        for user in 1..=12 {
            add_result(&pool, user, 1, true, 1, 100 + user as i64).await;
        }

        let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
        assert_eq!(rows.len(), 10);
    }

    #[tokio::test]
    async fn stats_computes_aggregate_fields() {
        let pool = test_pool().await;
        add_result(&pool, 1, 25, true, 2, 100).await;
        add_result(&pool, 1, 26, true, 4, 200).await;
        add_result(&pool, 1, 27, false, 3, 300).await;

        let stats = dareda_stats(&pool, 1).await.unwrap();
        assert_eq!(stats.correct_count, 2);
        assert_eq!(stats.total_count, 3);
        assert_eq!(stats.avg_attempts, Some(3.0));
    }

    #[tokio::test]
    async fn stats_returns_zero_for_unknown_user() {
        let pool = test_pool().await;
        let stats = dareda_stats(&pool, 999).await.unwrap();
        assert_eq!(stats.correct_count, 0);
        assert_eq!(stats.total_count, 0);
        assert_eq!(stats.avg_attempts, None);
        assert!(stats.recent.is_empty());
    }

    #[tokio::test]
    async fn stats_recent_returns_10_newest_first() {
        let pool = test_pool().await;
        for i in 0..12 {
            add_result(&pool, 1, i as i16, true, 1, 100 + i as i64).await;
        }

        let stats = dareda_stats(&pool, 1).await.unwrap();
        assert_eq!(stats.recent.len(), 10);
        assert_eq!(stats.recent[0].pokemon_id, 11);
        assert_eq!(stats.recent[9].pokemon_id, 2);
    }

    #[tokio::test]
    async fn ranking_avg_attempts_uses_correct_answers_only() {
        let pool = test_pool().await;
        // 正解数は2人とも1。user 1 は正解1回（1回で正解）＋別ゲームの不正解（5回）、
        // user 2 は正解1回（2回で正解）のみ。
        // 正解のみの平均: user 1 = 1.0 < user 2 = 2.0 なので user 1 が上位。
        // 全レコードの平均だと user 1 = 3.0 > user 2 = 2.0 となり順位が逆転する。
        add_result(&pool, 1, 1, true, 1, 100).await;
        add_result(&pool, 1, 2, false, 5, 200).await;
        add_result(&pool, 2, 1, true, 2, 300).await;

        let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].user_id, 1);
        assert_eq!(rows[0].avg_attempts, 1.0);
        assert_eq!(rows[1].user_id, 2);
    }

    #[tokio::test]
    async fn concurrent_writes_do_not_fail() {
        // busy_timeout 設定込みの connect() を使い、複数接続からの同時書き込みが
        // SQLITE_BUSY で失敗しないことを確認する
        let path = std::env::temp_dir().join(format!(
            "ayanamist-test-{}-{}.db",
            std::process::id(),
            now_unix()
        ));
        let path_str = path.to_string_lossy().into_owned();

        let pool = connect(&path_str).await.unwrap();
        let mut handles = Vec::new();
        for i in 0..20u64 {
            let pool = pool.clone();
            handles.push(tokio::spawn(async move {
                insert_dareda_result(&pool, i, 1, true, 1, 100).await
            }));
        }
        for handle in handles {
            handle.await.unwrap().unwrap();
        }

        let stats = dareda_stats(&pool, 7).await.unwrap();
        assert_eq!(stats.total_count, 1);

        pool.close().await;
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{path_str}{suffix}"));
        }
    }

    #[tokio::test]
    async fn mod_case_roundtrip_and_filters() {
        let pool = test_pool().await;
        let id1 = insert_mod_case(&pool, 1, 10, 99, "warn", Some("spam"), 2, 100)
            .await
            .unwrap();
        let id2 = insert_mod_case(&pool, 1, 10, 99, "timeout", None, 0, 200)
            .await
            .unwrap();
        insert_mod_case(&pool, 1, 20, 99, "warn", None, 1, 300)
            .await
            .unwrap();

        let case = get_mod_case(&pool, id1).await.unwrap().unwrap();
        assert_eq!(case.action, "warn");
        assert_eq!(case.reason.as_deref(), Some("spam"));
        assert_eq!(case.points, 2);
        assert!(case.active);

        // 新しい順・ユーザー絞り込み
        let cases = list_mod_cases(&pool, 1, Some(10), None, 10, 0)
            .await
            .unwrap();
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].id, id2);

        // アクション絞り込み
        let warns = list_mod_cases(&pool, 1, None, Some("warn"), 10, 0)
            .await
            .unwrap();
        assert_eq!(warns.len(), 2);

        // 理由の書き換えと有効/無効
        assert!(update_mod_case_reason(&pool, id1, Some("edited"))
            .await
            .unwrap());
        assert_eq!(
            get_mod_case(&pool, id1).await.unwrap().unwrap().reason.as_deref(),
            Some("edited")
        );
        assert!(set_mod_case_active(&pool, id1, false).await.unwrap());
        assert!(!get_mod_case(&pool, id1).await.unwrap().unwrap().active);
    }

    #[tokio::test]
    async fn warn_points_sum_ignores_inactive_and_other_actions() {
        let pool = test_pool().await;
        insert_mod_case(&pool, 1, 10, 99, "warn", None, 2, 100)
            .await
            .unwrap();
        let second = insert_mod_case(&pool, 1, 10, 99, "warn", None, 3, 200)
            .await
            .unwrap();
        insert_mod_case(&pool, 1, 10, 99, "timeout", None, 50, 300)
            .await
            .unwrap();
        insert_mod_case(&pool, 2, 10, 99, "warn", None, 7, 400)
            .await
            .unwrap();

        assert_eq!(sum_warn_points(&pool, 1, 10).await.unwrap(), 5);
        set_mod_case_active(&pool, second, false).await.unwrap();
        assert_eq!(sum_warn_points(&pool, 1, 10).await.unwrap(), 2);
    }

    #[tokio::test]
    async fn mod_notes_crud() {
        let pool = test_pool().await;
        let id = insert_mod_note(&pool, 1, 10, 99, "様子見", 100)
            .await
            .unwrap();
        insert_mod_note(&pool, 1, 10, 98, "二件目", 200).await.unwrap();
        insert_mod_note(&pool, 1, 20, 99, "別人", 300).await.unwrap();

        let notes = list_mod_notes(&pool, 1, 10).await.unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].body, "二件目");

        assert!(delete_mod_note(&pool, id).await.unwrap());
        assert!(!delete_mod_note(&pool, id).await.unwrap());
        assert_eq!(list_mod_notes(&pool, 1, 10).await.unwrap().len(), 1);
    }
}
