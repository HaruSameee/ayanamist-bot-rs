use crate::db;
use crate::levels::{self, LevelSettings, MODULE};
use crate::{Data, Error};
use poise::serenity_prelude as serenity;
use rand::Rng;
use serenity::{ChannelId, GuildId, Message, RoleId, UserId};

pub fn settings(data: &Data) -> LevelSettings {
    data.settings
        .get_or_default(data.config.guild.guild_id.get(), MODULE)
}

/// XP付与の結果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct XpGrant {
    pub total_xp: i64,
    pub old_level: i64,
    pub new_level: i64,
}

impl XpGrant {
    pub fn leveled_up(&self) -> bool {
        self.new_level > self.old_level
    }
}

/// XPを付与する。レベルが上がったらレベルロールも付与する。
/// レベル機能が無効、または付与量が0以下なら None。
pub async fn grant_xp(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    user_id: UserId,
    amount: i64,
) -> Result<Option<XpGrant>, Error> {
    let settings = settings(data);
    if !settings.enabled || amount <= 0 {
        return Ok(None);
    }
    let before = db::get_user_xp(&data.db, guild_id.get() as i64, user_id.get() as i64).await?;
    let total = db::add_user_xp(
        &data.db,
        guild_id.get() as i64,
        user_id.get() as i64,
        amount,
        None,
    )
    .await?;
    let grant = XpGrant {
        total_xp: total,
        old_level: levels::level_from_xp(before.xp),
        new_level: levels::level_from_xp(total),
    };
    if grant.leveled_up()
        && let Err(e) = apply_level_roles(ctx, data, guild_id, user_id, grant.new_level).await
    {
        tracing::warn!("レベルロールの付与に失敗: {e}");
    }
    Ok(Some(grant))
}

/// 現在のレベルで到達しているレベルロールをすべて付与する。
pub async fn apply_level_roles(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    user_id: UserId,
    level: i64,
) -> Result<(), Error> {
    let roles = db::list_level_roles(&data.db, guild_id.get() as i64).await?;
    if roles.is_empty() {
        return Ok(());
    }
    let member = guild_id.member(ctx, user_id).await?;
    // 付与直前の再検証: 修正前に保存された行や権限変更後のロールを弾く
    let candidates: Vec<RoleId> = roles
        .iter()
        .map(|(id, _)| RoleId::new(*id as u64))
        .collect();
    let grantable = crate::roles::filter_grantable_roles(ctx, guild_id, &candidates).await;
    for (role_id, required) in roles {
        let role_id = RoleId::new(role_id as u64);
        if level >= required && grantable.contains(&role_id) && !member.roles.contains(&role_id) {
            member.add_role(ctx, role_id).await?;
            tracing::info!(
                "レベルロール: user {} にロール {} を付与（レベル {}）",
                user_id.get(),
                role_id.get(),
                level
            );
        }
    }
    Ok(())
}

/// レベルアップ通知を送る。通知先が決まらない経路では何もしない。
pub async fn announce_level_up(
    ctx: &serenity::Context,
    data: &Data,
    fallback_channel: Option<ChannelId>,
    user_id: UserId,
    grant: &XpGrant,
) {
    let settings = settings(data);
    if !settings.announce || !grant.leveled_up() {
        return;
    }
    let channel = settings
        .announce_channel_id
        .map(ChannelId::new)
        .or(fallback_channel);
    if let Some(channel) = channel
        && let Err(e) = channel
            .say(
                ctx,
                format!(
                    "🎉 <@{}> がレベル {} に上がりました！",
                    user_id.get(),
                    grant.new_level
                ),
            )
            .await
    {
        tracing::warn!("レベルアップ通知の送信に失敗: {e}");
    }
}

/// 発言XP: クールダウンを満たした発言にランダムXPを付与する。
pub async fn handle_message(
    ctx: &serenity::Context,
    data: &Data,
    msg: &Message,
) -> Result<(), Error> {
    if msg.author.bot {
        return Ok(());
    }
    let Some(guild_id) = msg.guild_id else {
        return Ok(());
    };
    if guild_id != data.config.guild.guild_id {
        return Ok(());
    }
    let settings = settings(data);
    if !settings.enabled {
        return Ok(());
    }
    if settings
        .excluded_channel_ids
        .contains(&msg.channel_id.get())
    {
        return Ok(());
    }
    if let Some(member) = &msg.member
        && member
            .roles
            .iter()
            .any(|role| settings.excluded_role_ids.contains(&role.get()))
    {
        return Ok(());
    }

    let now = db::now_unix();
    let state =
        db::get_user_xp(&data.db, guild_id.get() as i64, msg.author.id.get() as i64).await?;
    if now - state.last_message_at < settings.message_cooldown_secs {
        return Ok(());
    }
    let amount = {
        // min > max の設定が入っていても panic させない（Dashboard 側でも検証する）
        let lo = settings.message_xp_min.min(settings.message_xp_max);
        let hi = settings.message_xp_min.max(settings.message_xp_max);
        let mut rng = rand::thread_rng();
        rng.gen_range(lo..=hi)
    };
    let total = db::add_user_xp(
        &data.db,
        guild_id.get() as i64,
        msg.author.id.get() as i64,
        amount,
        Some(now),
    )
    .await?;
    let grant = XpGrant {
        total_xp: total,
        old_level: levels::level_from_xp(state.xp),
        new_level: levels::level_from_xp(total),
    };
    if grant.leveled_up() {
        if let Err(e) = apply_level_roles(ctx, data, guild_id, msg.author.id, grant.new_level).await
        {
            tracing::warn!("レベルロールの付与に失敗: {e}");
        }
        announce_level_up(ctx, data, Some(msg.channel_id), msg.author.id, &grant).await;
    }
    Ok(())
}
