pub mod command;
pub mod heat;
pub mod join;
pub mod nuke;
pub mod quarantine;

use crate::moderation;
use crate::{Data, Error};
use dashmap::DashMap;
use poise::serenity_prelude as serenity;
use serenity::{GuildId, Member, UserId};
use std::collections::VecDeque;
use std::sync::Arc;

mod config;

pub use config::*;

pub fn settings(data: &Data) -> SecuritySettings {
    data.module_settings()
}

/// セキュリティログの送信先（未設定ならモデレーションのログ先）。
pub fn log_channel_id(data: &Data) -> Option<u64> {
    let security = settings(data);
    if security.log_channel_id.is_some() {
        return security.log_channel_id;
    }
    let moderation: moderation::ModerationSettings = data.module_settings();
    moderation.log_channel_id
}

/// メンバーが AutoMod 等の対象外か（スタッフロール・免除ロールを持つか）。
/// ギルドオーナーの判定は is_owner で別に行う。
/// 注意: Anti-Nuke では使わない（そちらは is_nuke_trusted の信頼リストのみ）。
pub fn is_exempt(data: &Data, settings: &SecuritySettings, roles: &[serenity::RoleId]) -> bool {
    let staff_role = data.config.guild.staff_role_id.get();
    roles
        .iter()
        .any(|role| role.get() == staff_role || settings.exempt_role_ids.contains(&role.get()))
}

/// Anti-Nuke の信頼リストに入っているか。
/// オーナーが Dashboard で明示的に指定したユーザー・ロールだけが対象で、
/// スタッフロールはここに含めない（is_exempt とは別扱い）。
pub fn is_nuke_trusted(settings: &SecuritySettings, member: &Member) -> bool {
    settings
        .anti_nuke
        .trusted_user_ids
        .contains(&member.user.id.get())
        || member
            .roles
            .iter()
            .any(|role| settings.anti_nuke.trusted_role_ids.contains(&role.get()))
}

/// ユーザーがギルドオーナーかどうか。
pub fn is_owner(ctx: &serenity::Context, guild_id: GuildId, user_id: UserId) -> bool {
    ctx.cache
        .guild(guild_id)
        .is_some_and(|guild| guild.owner_id == user_id)
}

/// 自動処分を実際に適用し、ケース記録とセキュリティログまで行う。
/// 戻り値は記録したケースID。
#[allow(clippy::too_many_arguments)]
pub async fn apply_action(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    member: &Member,
    action: ModAction,
    case_action: &str,
    reason: &str,
    timeout_secs: u64,
) -> Result<Option<i64>, Error> {
    if action == ModAction::None {
        return Ok(None);
    }
    let user_id = member.user.id;
    match action {
        ModAction::Timeout => {
            moderation::action::timeout_member(
                &ctx.http,
                guild_id,
                user_id,
                std::time::Duration::from_secs(timeout_secs.max(10)),
            )
            .await?;
        }
        ModAction::Kick => {
            moderation::action::kick_member(&ctx.http, guild_id, user_id, Some(reason)).await?;
        }
        ModAction::Ban => {
            moderation::action::ban_user(&ctx.http, guild_id, user_id, 0, Some(reason)).await?;
        }
        ModAction::Quarantine => {
            quarantine::quarantine_member(
                ctx,
                data,
                guild_id,
                member,
                moderation::action::BOT_MODERATOR_ID,
                reason,
            )
            .await?;
        }
        ModAction::None => unreachable!(),
    }
    let case = moderation::action::record_case(
        data,
        guild_id,
        user_id,
        moderation::action::BOT_MODERATOR_ID,
        case_action,
        Some(reason),
        0,
    )
    .await?;
    let case_id = case.id;
    if let Some(channel_id) = log_channel_id(data) {
        let embed = serenity::CreateEmbed::new()
            .title(format!("🛡 自動処分 Case #{case_id} — {case_action}"))
            .field("対象", format!("<@{}>", user_id.get()), true)
            .field("処分", action.label(), true)
            .field("理由", reason, false);
        if let Err(e) = serenity::ChannelId::new(channel_id)
            .send_message(ctx, serenity::CreateMessage::new().embed(embed))
            .await
        {
            tracing::warn!("セキュリティログの投稿に失敗: {e}");
        }
    }
    Ok(Some(case_id))
}

/// ヒート状態（メモリ上のみ）。
#[derive(Debug, Clone, Default)]
pub struct HeatState {
    pub heat: f64,
    pub last_at: i64,
    pub strikes: i64,
    pub last_contents: VecDeque<String>,
}

/// セキュリティ機能の実行時状態（メモリ上のみ）。
#[derive(Clone, Default)]
pub struct SecurityState {
    /// (guild_id, user_id) -> ヒート。
    pub heat: Arc<DashMap<(u64, u64), HeatState>>,
    /// guild_id -> 直近の参加時刻列。
    pub joins: Arc<DashMap<u64, VecDeque<i64>>>,
    /// guild_id -> レイドモード終了時刻。
    pub raid_until: Arc<DashMap<u64, i64>>,
    /// (guild_id, executor_id, kind) -> 実行時刻列。
    pub nuke_windows: Arc<DashMap<(u64, u64, String), VecDeque<i64>>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_security_settings_are_valid() {
        assert_eq!(SecuritySettings::default().validate(), Ok(()));
    }

    #[test]
    fn security_validation_rejects_broken_values() {
        let mut s = SecuritySettings::default();
        s.quarantine.role_id = Some(0);
        assert!(s.validate().is_err());

        let mut s = SecuritySettings::default();
        s.heat.timeout_threshold = 0.0;
        assert!(s.validate().is_err());

        let mut s = SecuritySettings::default();
        s.heat.timeout_max_secs = 30 * 24 * 60 * 60;
        assert!(s.validate().is_err());

        let mut s = SecuritySettings::default();
        s.heat.decay_per_sec = f64::NAN;
        assert!(s.validate().is_err());

        let mut s = SecuritySettings::default();
        s.anti_nuke.trusted_role_ids = vec![0];
        assert!(s.validate().is_err());

        let mut s = SecuritySettings::default();
        s.join_raid.join_threshold = 0;
        assert!(s.validate().is_err());
    }
}
