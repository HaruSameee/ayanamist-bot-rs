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

/// 招待コードのキャッシュ1件分。
#[derive(Debug, Clone, PartialEq)]
pub struct InviteCacheEntry {
    pub code: String,
    pub inviter_id: Option<i64>,
    pub uses: i64,
}

/// 招待キャッシュを保存する（既にあれば上書き）。
pub async fn upsert_invite_cache(
    pool: &SqlitePool,
    guild_id: i64,
    code: &str,
    inviter_id: Option<i64>,
    uses: i64,
    created_at: i64,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO invite_cache (code, guild_id, inviter_id, uses, created_at) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT (code) DO UPDATE SET inviter_id = excluded.inviter_id, uses = excluded.uses",
    )
    .bind(code)
    .bind(guild_id)
    .bind(inviter_id)
    .bind(uses)
    .bind(created_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// 招待キャッシュをすべて返す。
pub async fn load_invite_cache(
    pool: &SqlitePool,
    guild_id: i64,
) -> Result<Vec<InviteCacheEntry>, Error> {
    let rows = sqlx::query("SELECT code, inviter_id, uses FROM invite_cache WHERE guild_id = ?1")
        .bind(guild_id)
        .fetch_all(pool)
        .await?;
    rows.iter()
        .map(|row| {
            Ok(InviteCacheEntry {
                code: row.try_get("code")?,
                inviter_id: row.try_get("inviter_id")?,
                uses: row.try_get("uses")?,
            })
        })
        .collect()
}

/// 招待キャッシュから1件消す。
pub async fn delete_invite_cache(pool: &SqlitePool, code: &str) -> Result<(), Error> {
    sqlx::query("DELETE FROM invite_cache WHERE code = ?1")
        .bind(code)
        .execute(pool)
        .await?;
    Ok(())
}

/// 参加の招待帰属を記録する。再参加の場合は最新の帰属で上書きする。
#[allow(clippy::too_many_arguments)]
pub async fn record_member_invite(
    pool: &SqlitePool,
    guild_id: i64,
    member_id: i64,
    inviter_id: Option<i64>,
    code: Option<&str>,
    fake: bool,
    joined_at: i64,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO member_invite (member_id, guild_id, inviter_id, code, fake, joined_at, left_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL) \
         ON CONFLICT (member_id) DO UPDATE SET guild_id = excluded.guild_id, \
           inviter_id = excluded.inviter_id, code = excluded.code, fake = excluded.fake, \
           joined_at = excluded.joined_at, left_at = NULL",
    )
    .bind(member_id)
    .bind(guild_id)
    .bind(inviter_id)
    .bind(code)
    .bind(fake as i64)
    .bind(joined_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// 退出を記録し、退出前の帰属（inviter_id, code, fake）を返す。
pub async fn mark_member_left(
    pool: &SqlitePool,
    member_id: i64,
    left_at: i64,
) -> Result<Option<(Option<i64>, Option<String>, bool)>, Error> {
    // 読み取りと更新を1文で行う。2文に分けると、その間に同じ人の再参加が
    // 記録された場合に、再参加後の行へ退出時刻を書いてしまう。
    let row = sqlx::query(
        "UPDATE member_invite SET left_at = ?2 WHERE member_id = ?1 AND left_at IS NULL \
         RETURNING inviter_id, code, fake",
    )
    .bind(member_id)
    .bind(left_at)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some((
        row.try_get("inviter_id")?,
        row.try_get("code")?,
        row.try_get::<i64, _>("fake")? != 0,
    )))
}

/// 招待数の内訳。合計は valid + fake + bonus（InviteLogger の定義に合わせる）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct InviteCounts {
    pub valid: i64,
    pub fake: i64,
    pub bonus: i64,
    pub leaves: i64,
}

impl InviteCounts {
    pub fn total(&self) -> i64 {
        self.valid + self.fake + self.bonus
    }
}

/// あるユーザーが招待者として持つ招待数の内訳を返す。
/// valid / fake は現在も在籍している被招待者のみ数える。
pub async fn invite_counts(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
) -> Result<InviteCounts, Error> {
    let row = sqlx::query(
        "SELECT \
           COALESCE(SUM(CASE WHEN fake = 0 AND left_at IS NULL THEN 1 ELSE 0 END), 0) AS valid_count, \
           COALESCE(SUM(CASE WHEN fake = 1 AND left_at IS NULL THEN 1 ELSE 0 END), 0) AS fake_count, \
           COALESCE(SUM(CASE WHEN left_at IS NOT NULL THEN 1 ELSE 0 END), 0) AS leave_count \
         FROM member_invite WHERE guild_id = ?1 AND inviter_id = ?2",
    )
    .bind(guild_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    let bonus_row = sqlx::query(
        "SELECT COALESCE(SUM(amount), 0) AS bonus FROM invite_bonus WHERE guild_id = ?1 AND user_id = ?2",
    )
    .bind(guild_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(InviteCounts {
        valid: row.try_get("valid_count")?,
        fake: row.try_get("fake_count")?,
        bonus: bonus_row.try_get("bonus")?,
        leaves: row.try_get("leave_count")?,
    })
}

/// 招待リーダーボードの1行分。
#[derive(Debug, Clone, PartialEq)]
pub struct InviteLeaderboardRow {
    pub user_id: i64,
    pub counts: InviteCounts,
}

/// 招待数ランキングを合計の降順で返す。
pub async fn invite_leaderboard(
    pool: &SqlitePool,
    guild_id: i64,
    limit: i64,
    offset: i64,
) -> Result<Vec<InviteLeaderboardRow>, Error> {
    let inviter_rows = sqlx::query(
        "SELECT DISTINCT inviter_id FROM member_invite WHERE guild_id = ?1 AND inviter_id IS NOT NULL",
    )
    .bind(guild_id)
    .fetch_all(pool)
    .await?;
    let bonus_rows = sqlx::query("SELECT DISTINCT user_id FROM invite_bonus WHERE guild_id = ?1")
        .bind(guild_id)
        .fetch_all(pool)
        .await?;

    let mut user_ids: Vec<i64> = Vec::new();
    for row in &inviter_rows {
        user_ids.push(row.try_get("inviter_id")?);
    }
    for row in &bonus_rows {
        let id: i64 = row.try_get("user_id")?;
        if !user_ids.contains(&id) {
            user_ids.push(id);
        }
    }

    let mut result = Vec::new();
    for user_id in user_ids {
        let counts = invite_counts(pool, guild_id, user_id).await?;
        if counts.total() != 0 || counts.leaves != 0 {
            result.push(InviteLeaderboardRow { user_id, counts });
        }
    }
    result.sort_by(|a, b| {
        b.counts
            .total()
            .cmp(&a.counts.total())
            .then(b.counts.valid.cmp(&a.counts.valid))
            .then(a.user_id.cmp(&b.user_id))
    });
    Ok(result
        .into_iter()
        .skip(offset.max(0) as usize)
        .take(limit.max(0) as usize)
        .collect())
}

/// ボーナス招待を加減算し、台帳のIDを返す。
pub async fn add_invite_bonus(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: i64,
    amount: i64,
    reason: Option<&str>,
    author_id: i64,
    created_at: i64,
) -> Result<i64, Error> {
    let result = sqlx::query(
        "INSERT INTO invite_bonus (guild_id, user_id, amount, reason, author_id, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(guild_id)
    .bind(user_id)
    .bind(amount)
    .bind(reason)
    .bind(author_id)
    .bind(created_at)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

/// 招待カウントをリセットする。user_id を指定するとその招待者の分だけ、
/// None ならギルド全員分。消した帰属の件数を返す。
pub async fn reset_invites(
    pool: &SqlitePool,
    guild_id: i64,
    user_id: Option<i64>,
) -> Result<u64, Error> {
    let mut total = 0u64;
    let result = match user_id {
        Some(user_id) => {
            sqlx::query("DELETE FROM member_invite WHERE guild_id = ?1 AND inviter_id = ?2")
                .bind(guild_id)
                .bind(user_id)
                .execute(pool)
                .await?
        }
        None => {
            sqlx::query("DELETE FROM member_invite WHERE guild_id = ?1")
                .bind(guild_id)
                .execute(pool)
                .await?
        }
    };
    total += result.rows_affected();
    let result = match user_id {
        Some(user_id) => {
            sqlx::query("DELETE FROM invite_bonus WHERE guild_id = ?1 AND user_id = ?2")
                .bind(guild_id)
                .bind(user_id)
                .execute(pool)
                .await?
        }
        None => {
            sqlx::query("DELETE FROM invite_bonus WHERE guild_id = ?1")
                .bind(guild_id)
                .execute(pool)
                .await?
        }
    };
    total += result.rows_affected();
    Ok(total)
}

/// あるメンバーが誰に招待されたかを返す（未記録なら None）。
pub async fn member_invited_by(
    pool: &SqlitePool,
    member_id: i64,
) -> Result<Option<(Option<i64>, Option<String>, bool, i64, Option<i64>)>, Error> {
    let row = sqlx::query(
        "SELECT inviter_id, code, fake, joined_at, left_at FROM member_invite WHERE member_id = ?1",
    )
    .bind(member_id)
    .fetch_optional(pool)
    .await?;
    row.map(|row| {
        Ok((
            row.try_get("inviter_id")?,
            row.try_get("code")?,
            row.try_get::<i64, _>("fake")? != 0,
            row.try_get("joined_at")?,
            row.try_get("left_at")?,
        ))
    })
    .transpose()
}

/// ある招待者が招待したメンバーの一覧（新しい順）。
pub async fn list_invited_members(
    pool: &SqlitePool,
    guild_id: i64,
    inviter_id: i64,
    limit: i64,
) -> Result<Vec<(i64, bool, i64, Option<i64>)>, Error> {
    let rows = sqlx::query(
        "SELECT member_id, fake, joined_at, left_at FROM member_invite \
         WHERE guild_id = ?1 AND inviter_id = ?2 ORDER BY joined_at DESC LIMIT ?3",
    )
    .bind(guild_id)
    .bind(inviter_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok((
                row.try_get("member_id")?,
                row.try_get::<i64, _>("fake")? != 0,
                row.try_get("joined_at")?,
                row.try_get("left_at")?,
            ))
        })
        .collect()
}

/// 招待ランクを (threshold 昇順) で返す。
pub async fn list_invite_ranks(pool: &SqlitePool, guild_id: i64) -> Result<Vec<(i64, i64)>, Error> {
    let rows = sqlx::query(
        "SELECT role_id, threshold FROM invite_ranks WHERE guild_id = ?1 ORDER BY threshold ASC",
    )
    .bind(guild_id)
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| Ok((row.try_get("role_id")?, row.try_get("threshold")?)))
        .collect()
}

/// 招待ランクを追加・更新する。
pub async fn upsert_invite_rank(
    pool: &SqlitePool,
    guild_id: i64,
    role_id: i64,
    threshold: i64,
) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO invite_ranks (guild_id, role_id, threshold) VALUES (?1, ?2, ?3) \
         ON CONFLICT (guild_id, role_id) DO UPDATE SET threshold = excluded.threshold",
    )
    .bind(guild_id)
    .bind(role_id)
    .bind(threshold)
    .execute(pool)
    .await?;
    Ok(())
}

/// 招待ランクを削除する。
pub async fn delete_invite_rank(
    pool: &SqlitePool,
    guild_id: i64,
    role_id: i64,
) -> Result<bool, Error> {
    let result = sqlx::query("DELETE FROM invite_ranks WHERE guild_id = ?1 AND role_id = ?2")
        .bind(guild_id)
        .bind(role_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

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

/// モデレーションケースの総数（Dashboard の集計用）。
pub async fn count_mod_cases(pool: &SqlitePool, guild_id: i64) -> Result<i64, Error> {
    let row = sqlx::query("SELECT COUNT(*) AS total FROM mod_cases WHERE guild_id = ?1")
        .bind(guild_id)
        .fetch_one(pool)
        .await?;
    Ok(row.try_get("total")?)
}

/// XPを持つユーザー数（Dashboard の集計用）。
pub async fn count_xp_users(pool: &SqlitePool, guild_id: i64) -> Result<i64, Error> {
    let row = sqlx::query("SELECT COUNT(*) AS total FROM user_xp WHERE guild_id = ?1")
        .bind(guild_id)
        .fetch_one(pool)
        .await?;
    Ok(row.try_get("total")?)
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
        assert!(
            update_mod_case_reason(&pool, id1, Some("edited"))
                .await
                .unwrap()
        );
        assert_eq!(
            get_mod_case(&pool, id1)
                .await
                .unwrap()
                .unwrap()
                .reason
                .as_deref(),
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
        insert_mod_note(&pool, 1, 10, 98, "二件目", 200)
            .await
            .unwrap();
        insert_mod_note(&pool, 1, 20, 99, "別人", 300)
            .await
            .unwrap();

        let notes = list_mod_notes(&pool, 1, 10).await.unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].body, "二件目");

        assert!(delete_mod_note(&pool, id).await.unwrap());
        assert!(!delete_mod_note(&pool, id).await.unwrap());
        assert_eq!(list_mod_notes(&pool, 1, 10).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn invite_cache_roundtrip() {
        let pool = test_pool().await;
        upsert_invite_cache(&pool, 1, "abc", Some(10), 3, 100)
            .await
            .unwrap();
        upsert_invite_cache(&pool, 1, "abc", Some(10), 4, 100)
            .await
            .unwrap();
        upsert_invite_cache(&pool, 1, "xyz", None, 0, 100)
            .await
            .unwrap();

        let mut entries = load_invite_cache(&pool, 1).await.unwrap();
        entries.sort_by(|a, b| a.code.cmp(&b.code));
        assert_eq!(
            entries,
            vec![
                InviteCacheEntry {
                    code: "abc".to_string(),
                    inviter_id: Some(10),
                    uses: 4,
                },
                InviteCacheEntry {
                    code: "xyz".to_string(),
                    inviter_id: None,
                    uses: 0,
                },
            ]
        );

        delete_invite_cache(&pool, "abc").await.unwrap();
        assert_eq!(load_invite_cache(&pool, 1).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn invite_counts_track_valid_fake_bonus_and_leaves() {
        let pool = test_pool().await;
        // 招待者 10: valid 2件（うち1件は後で退出）、fake 1件
        record_member_invite(&pool, 1, 100, Some(10), Some("a"), false, 100)
            .await
            .unwrap();
        record_member_invite(&pool, 1, 101, Some(10), Some("a"), false, 110)
            .await
            .unwrap();
        record_member_invite(&pool, 1, 102, Some(10), Some("a"), true, 120)
            .await
            .unwrap();
        // 招待者 20 の分は混ざらない
        record_member_invite(&pool, 1, 103, Some(20), Some("b"), false, 130)
            .await
            .unwrap();
        add_invite_bonus(&pool, 1, 10, 5, None, 99, 140)
            .await
            .unwrap();
        add_invite_bonus(&pool, 1, 10, -2, None, 99, 150)
            .await
            .unwrap();

        let counts = invite_counts(&pool, 1, 10).await.unwrap();
        assert_eq!(
            counts,
            InviteCounts {
                valid: 2,
                fake: 1,
                bonus: 3,
                leaves: 0,
            }
        );
        assert_eq!(counts.total(), 6);

        // 退出すると valid が減って leaves が増える
        let left = mark_member_left(&pool, 100, 200).await.unwrap();
        assert_eq!(left, Some((Some(10), Some("a".to_string()), false)));
        let counts = invite_counts(&pool, 1, 10).await.unwrap();
        assert_eq!(counts.valid, 1);
        assert_eq!(counts.leaves, 1);
        // 二重の退出記録は None
        assert_eq!(mark_member_left(&pool, 100, 300).await.unwrap(), None);
    }

    #[tokio::test]
    async fn invite_leaderboard_orders_by_total() {
        let pool = test_pool().await;
        record_member_invite(&pool, 1, 100, Some(10), None, false, 100)
            .await
            .unwrap();
        record_member_invite(&pool, 1, 101, Some(10), None, false, 100)
            .await
            .unwrap();
        record_member_invite(&pool, 1, 102, Some(20), None, false, 100)
            .await
            .unwrap();
        add_invite_bonus(&pool, 1, 20, 3, None, 99, 100)
            .await
            .unwrap();

        let board = invite_leaderboard(&pool, 1, 10, 0).await.unwrap();
        assert_eq!(board.len(), 2);
        assert_eq!(board[0].user_id, 20); // 1 + 3 bonus = 4
        assert_eq!(board[0].counts.total(), 4);
        assert_eq!(board[1].user_id, 10);
        assert_eq!(board[1].counts.total(), 2);
    }

    #[tokio::test]
    async fn invite_reset_scopes_to_user() {
        let pool = test_pool().await;
        record_member_invite(&pool, 1, 100, Some(10), None, false, 100)
            .await
            .unwrap();
        record_member_invite(&pool, 1, 101, Some(20), None, false, 100)
            .await
            .unwrap();
        add_invite_bonus(&pool, 1, 10, 5, None, 99, 100)
            .await
            .unwrap();

        reset_invites(&pool, 1, Some(10)).await.unwrap();
        assert_eq!(invite_counts(&pool, 1, 10).await.unwrap().total(), 0);
        assert_eq!(invite_counts(&pool, 1, 20).await.unwrap().total(), 1);

        reset_invites(&pool, 1, None).await.unwrap();
        assert_eq!(invite_counts(&pool, 1, 20).await.unwrap().total(), 0);
    }

    #[tokio::test]
    async fn invite_ranks_crud() {
        let pool = test_pool().await;
        upsert_invite_rank(&pool, 1, 500, 10).await.unwrap();
        upsert_invite_rank(&pool, 1, 501, 5).await.unwrap();
        upsert_invite_rank(&pool, 1, 500, 12).await.unwrap();
        assert_eq!(
            list_invite_ranks(&pool, 1).await.unwrap(),
            vec![(501, 5), (500, 12)]
        );
        assert!(delete_invite_rank(&pool, 1, 500).await.unwrap());
        assert!(!delete_invite_rank(&pool, 1, 500).await.unwrap());
    }

    #[tokio::test]
    async fn user_xp_accumulates_and_tracks_cooldown() {
        let pool = test_pool().await;
        assert_eq!(get_user_xp(&pool, 1, 10).await.unwrap(), UserXp::default());

        let total = add_user_xp(&pool, 1, 10, 20, Some(1000)).await.unwrap();
        assert_eq!(total, 20);
        // クールダウン時刻を渡さない加算では last_message_at は変わらない
        let total = add_user_xp(&pool, 1, 10, 50, None).await.unwrap();
        assert_eq!(total, 70);
        assert_eq!(
            get_user_xp(&pool, 1, 10).await.unwrap(),
            UserXp {
                xp: 70,
                last_message_at: 1000,
            }
        );

        set_user_xp(&pool, 1, 10, 5).await.unwrap();
        assert_eq!(get_user_xp(&pool, 1, 10).await.unwrap().xp, 5);

        // 発言 XP: クールダウン中は加算されない
        assert_eq!(
            add_message_xp(&pool, 1, 10, 10, 1030, 60).await.unwrap(),
            None
        );
        assert_eq!(get_user_xp(&pool, 1, 10).await.unwrap().xp, 5);
        assert_eq!(
            add_message_xp(&pool, 1, 10, 10, 1060, 60).await.unwrap(),
            Some(15)
        );
        // 同じ時刻の2通目は弾かれる（同時に届いた連投の重複加算を防ぐ）
        assert_eq!(
            add_message_xp(&pool, 1, 10, 10, 1060, 60).await.unwrap(),
            None
        );
        // 初めての発言は行が無くても加算される
        assert_eq!(
            add_message_xp(&pool, 1, 99, 7, 2000, 60).await.unwrap(),
            Some(7)
        );
        // 他ギルドには影響しない
        assert_eq!(get_user_xp(&pool, 2, 10).await.unwrap().xp, 0);
    }

    #[tokio::test]
    async fn xp_leaderboard_and_position() {
        let pool = test_pool().await;
        add_user_xp(&pool, 1, 10, 300, None).await.unwrap();
        add_user_xp(&pool, 1, 20, 900, None).await.unwrap();
        add_user_xp(&pool, 1, 30, 100, None).await.unwrap();

        let board = xp_leaderboard(&pool, 1, 2, 0).await.unwrap();
        assert_eq!(board, vec![(20, 900), (10, 300)]);
        assert_eq!(xp_rank_position(&pool, 1, 900).await.unwrap(), 1);
        assert_eq!(xp_rank_position(&pool, 1, 300).await.unwrap(), 2);
        assert_eq!(xp_rank_position(&pool, 1, 50).await.unwrap(), 4);
    }

    #[tokio::test]
    async fn level_roles_crud() {
        let pool = test_pool().await;
        upsert_level_role(&pool, 1, 500, 10).await.unwrap();
        upsert_level_role(&pool, 1, 501, 5).await.unwrap();
        upsert_level_role(&pool, 1, 500, 12).await.unwrap();
        assert_eq!(
            list_level_roles(&pool, 1).await.unwrap(),
            vec![(501, 5), (500, 12)]
        );
        assert!(delete_level_role(&pool, 1, 500).await.unwrap());
        assert!(!delete_level_role(&pool, 1, 500).await.unwrap());
    }

    #[tokio::test]
    async fn quarantine_roundtrip() {
        let pool = test_pool().await;
        assert_eq!(get_quarantine(&pool, 1, 10).await.unwrap(), None);

        insert_quarantine(&pool, 1, 10, &[111, 222], Some("nuke"), 99, 1000)
            .await
            .unwrap();
        assert_eq!(
            get_quarantine(&pool, 1, 10).await.unwrap(),
            Some(vec![111, 222])
        );
        let list = list_quarantine(&pool, 1).await.unwrap();
        assert_eq!(list, vec![(10, Some("nuke".to_string()), 99, 1000)]);

        assert!(delete_quarantine(&pool, 1, 10).await.unwrap());
        assert!(!delete_quarantine(&pool, 1, 10).await.unwrap());
        assert_eq!(get_quarantine(&pool, 1, 10).await.unwrap(), None);
    }
}
