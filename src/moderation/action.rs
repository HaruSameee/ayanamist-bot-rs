use crate::db::{self, ModCase};
use crate::moderation::ModerationSettings;
use crate::{Data, Error};
use poise::serenity_prelude as serenity;
use serenity::{ChannelId, GuildId, Timestamp, UserId};
use std::time::Duration;

/// 自動処分（警告ポイント到達など）の実行者として記録する ID。
pub const BOT_MODERATOR_ID: u64 = 0;

/// ケースを記録し、記録したケースを返す。
#[allow(clippy::too_many_arguments)]
pub async fn record_case(
    data: &Data,
    guild_id: GuildId,
    user_id: UserId,
    moderator_id: u64,
    action: &str,
    reason: Option<&str>,
    points: i64,
) -> Result<ModCase, Error> {
    let id = db::insert_mod_case(
        &data.db,
        guild_id.get() as i64,
        user_id.get() as i64,
        moderator_id as i64,
        action,
        reason,
        points,
        db::now_unix(),
    )
    .await?;
    db::get_mod_case(&data.db, id)
        .await?
        .ok_or_else(|| "ケースの記録に失敗しました".into())
}

/// 対象者へ DM で通知する。失敗しても処分自体は続行するため、エラーは握りつぶす。
pub async fn dm_notify(
    http: &serenity::Http,
    settings: &ModerationSettings,
    user_id: UserId,
    text: &str,
) {
    if !settings.dm_notify {
        return;
    }
    let user = match user_id.to_user(http).await {
        Ok(user) => user,
        Err(e) => {
            tracing::debug!("DM通知のユーザー取得に失敗: {e}");
            return;
        }
    };
    let channel = match user.create_dm_channel(http).await {
        Ok(channel) => channel,
        Err(e) => {
            tracing::debug!("DMチャンネルの作成に失敗: {e}");
            return;
        }
    };
    if let Err(e) = channel.id.say(http, text).await {
        tracing::debug!("DM通知の送信に失敗: {e}");
    }
}

/// ケースをモドログチャンネルへ投稿する。未設定なら何もしない。
pub async fn post_case_log(http: &serenity::Http, settings: &ModerationSettings, case: &ModCase) {
    let Some(channel_id) = settings.log_channel_id else {
        return;
    };
    let moderator = if case.moderator_id == BOT_MODERATOR_ID as i64 {
        "自動処分".to_string()
    } else {
        format!("<@{}>", case.moderator_id)
    };
    let mut embed = serenity::CreateEmbed::new()
        .title(format!("Case #{} — {}", case.id, case.action))
        .field("対象", format!("<@{}>", case.user_id), true)
        .field("実行者", moderator, true)
        .field(
            "理由",
            // フィールド値の上限は1024字。長い理由で送信が失敗しないよう切り詰める
            case.reason
                .as_deref()
                .map(|reason| {
                    if reason.chars().count() > 1000 {
                        let mut out: String = reason.chars().take(1000).collect();
                        out.push('…');
                        out
                    } else {
                        reason.to_string()
                    }
                })
                .unwrap_or_else(|| "（理由なし）".to_string()),
            false,
        )
        .timestamp(
            Timestamp::from_unix_timestamp(case.created_at).unwrap_or_else(|_| Timestamp::now()),
        );
    if case.points > 0 {
        embed = embed.field("ポイント", case.points.to_string(), true);
    }
    if !case.active {
        embed = embed.field("状態", "無効", true);
    }
    if let Err(e) = ChannelId::new(channel_id)
        .send_message(http, serenity::CreateMessage::new().embed(embed))
        .await
    {
        tracing::warn!("モドログの投稿に失敗: {e}");
    }
}

/// メンバーをタイムアウトする。
pub async fn timeout_member(
    http: &serenity::Http,
    guild_id: GuildId,
    user_id: UserId,
    duration: Duration,
) -> Result<(), Error> {
    let until = Timestamp::from_unix_timestamp(timeout_until(db::now_unix(), duration))?;
    let mut member = guild_id.member(http, user_id).await?;
    member
        .edit(
            http,
            serenity::EditMember::new().disable_communication_until_datetime(until),
        )
        .await?;
    Ok(())
}

/// Discord のタイムアウトの上限（28日）。これを超えると API がエラーを返す。
pub const MAX_TIMEOUT_SECS: u64 = 28 * 24 * 60 * 60;

/// タイムアウトの期限（UNIX 秒）。長さは 1 秒〜28 日に収める。
/// 設定値（ヒートの倍加・警告の自動処分など）が上限を超えていても
/// 処分自体が失敗しないようにする。
pub fn timeout_until(now: i64, duration: Duration) -> i64 {
    let secs = duration.as_secs().clamp(1, MAX_TIMEOUT_SECS);
    now.saturating_add(secs as i64)
}

/// タイムアウトを解除する（期限を現在時刻にして即時失効させる）。
pub async fn untimeout_member(
    http: &serenity::Http,
    guild_id: GuildId,
    user_id: UserId,
) -> Result<(), Error> {
    let mut member = guild_id.member(http, user_id).await?;
    member
        .edit(
            http,
            serenity::EditMember::new().disable_communication_until_datetime(Timestamp::now()),
        )
        .await?;
    Ok(())
}

/// メンバーをキックする。
pub async fn kick_member(
    http: &serenity::Http,
    guild_id: GuildId,
    user_id: UserId,
    reason: Option<&str>,
) -> Result<(), Error> {
    match reason {
        Some(reason) => guild_id.kick_with_reason(http, user_id, reason).await?,
        None => guild_id.kick(http, user_id).await?,
    }
    Ok(())
}

/// ユーザーを BAN する。delete_days は削除するメッセージの日数（0〜7）。
pub async fn ban_user(
    http: &serenity::Http,
    guild_id: GuildId,
    user_id: UserId,
    delete_days: u8,
    reason: Option<&str>,
) -> Result<(), Error> {
    match reason {
        Some(reason) => {
            guild_id
                .ban_with_reason(http, user_id, delete_days, reason)
                .await?
        }
        None => guild_id.ban(http, user_id, delete_days).await?,
    }
    Ok(())
}

/// BAN を解除する。
pub async fn unban_user(
    http: &serenity::Http,
    guild_id: GuildId,
    user_id: UserId,
) -> Result<(), Error> {
    guild_id.unban(http, user_id).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_is_capped_at_28_days() {
        assert_eq!(timeout_until(1000, Duration::from_secs(60)), 1060);
        assert_eq!(
            timeout_until(0, Duration::from_secs(90 * 24 * 60 * 60)),
            MAX_TIMEOUT_SECS as i64
        );
        assert_eq!(timeout_until(0, Duration::ZERO), 1);
    }
}
