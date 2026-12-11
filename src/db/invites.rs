//! 招待のキャッシュ・帰属・ボーナス・ランク。

use crate::Error;
use sqlx::{Row, SqlitePool};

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
