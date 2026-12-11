use crate::db;
use crate::levels::card::{self, CardData};
use crate::levels::{self, LevelSettings, MODULE};
use crate::{Data, Error};
use image::RgbaImage;
use poise::serenity_prelude as serenity;
use rand::Rng;
use serenity::{ChannelId, GuildId, Message, RoleId, User, UserId};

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
        // 加算前の値は合計から引いて求める（別に読むと、その間の加算で食い違う）
        old_level: levels::level_from_xp(total - amount),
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
            // 1つ失敗しても残りのロールは付与する（以前は最初の失敗で止まっていた）
            if let Err(e) = member.add_role(ctx, role_id).await {
                tracing::warn!(
                    "レベルロール {} の付与に失敗 (user {}): {e}",
                    role_id.get(),
                    user_id.get()
                );
                continue;
            }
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
/// 設定でレベルカードが有効ならカード画像も付ける（作れなかったら文字だけで送る）。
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
    let Some(channel) = settings
        .announce_channel_id
        .map(ChannelId::new)
        .or(fallback_channel)
    else {
        return;
    };
    let mut message = serenity::CreateMessage::new()
        .content(format!(
            "🎉 <@{}> がレベル {} に上がりました！",
            user_id.get(),
            grant.new_level
        ))
        .allowed_mentions(serenity::CreateAllowedMentions::new());
    if settings.level_card {
        match card_png(
            ctx,
            data,
            data.config.guild.guild_id,
            user_id,
            grant.total_xp,
            Some(grant.old_level),
        )
        .await
        {
            Ok(png) => {
                message = message.add_file(serenity::CreateAttachment::bytes(png, "level-up.png"));
            }
            Err(e) => tracing::warn!("レベルカードの生成に失敗（文字だけで通知します）: {e}"),
        }
    }
    if let Err(e) = channel.send_message(ctx, message).await {
        tracing::warn!("レベルアップ通知の送信に失敗: {e}");
    }
}

/// アバター画像の上限（これより大きい応答は読まない）。
const MAX_AVATAR_BYTES: usize = 8 * 1024 * 1024;

/// アバターの URL。サーバー別アバター → 通常のアバター → デフォルトアバターの順。
/// いずれも Discord の CDN 上の PNG（アニメーションアバターも静止画で取る）。
pub fn avatar_url(guild_id: GuildId, member: Option<&serenity::Member>, user: &User) -> String {
    if let Some(hash) = member.and_then(|m| m.avatar.as_ref()) {
        return format!(
            "https://cdn.discordapp.com/guilds/{}/users/{}/avatars/{hash}.png?size=256",
            guild_id.get(),
            user.id.get()
        );
    }
    if let Some(hash) = &user.avatar {
        return format!(
            "https://cdn.discordapp.com/avatars/{}/{hash}.png?size=256",
            user.id.get()
        );
    }
    format!(
        "https://cdn.discordapp.com/embed/avatars/{}.png",
        default_avatar_index(user)
    )
}

/// デフォルトアバターの番号（旧タグのユーザーは discriminator % 5、新ユーザー名は (id >> 22) % 6）。
fn default_avatar_index(user: &User) -> u64 {
    match user.discriminator {
        Some(d) => u64::from(d.get()) % 5,
        None => (user.id.get() >> 22) % 6,
    }
}

async fn fetch_avatar(url: &str) -> Result<RgbaImage, Error> {
    let response = crate::http::CLIENT
        .get(url)
        .send()
        .await?
        .error_for_status()?;
    if response
        .content_length()
        .is_some_and(|len| len as usize > MAX_AVATAR_BYTES)
    {
        return Err("アバター画像が大きすぎます".into());
    }
    let bytes = response.bytes().await?;
    if bytes.len() > MAX_AVATAR_BYTES {
        return Err("アバター画像が大きすぎます".into());
    }
    Ok(image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?.to_rgba8())
}

/// メンバーのレベルカードを PNG で作る。`level_up_from` はレベルアップ通知のときだけ渡す。
pub async fn card_png(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    user_id: UserId,
    total_xp: i64,
    level_up_from: Option<i64>,
) -> Result<Vec<u8>, Error> {
    let member = guild_id.member(ctx, user_id).await.ok();
    let user = match &member {
        Some(m) => m.user.clone(),
        None => user_id.to_user(ctx).await?,
    };
    let display_name = match &member {
        Some(m) => m.display_name().to_string(),
        None => user.display_name().to_string(),
    };
    let avatar = match fetch_avatar(&avatar_url(guild_id, member.as_ref(), &user)).await {
        Ok(img) => Some(img),
        Err(e) => {
            tracing::warn!("アバターの取得に失敗（頭文字で代用）: {e}");
            None
        }
    };
    let rank = db::xp_rank_position(&data.db, guild_id.get() as i64, total_xp)
        .await
        .ok();
    let card = CardData {
        display_name,
        username: user.name.clone(),
        avatar,
        total_xp,
        rank,
        level_up_from,
    };
    // 描画は CPU を使うので async ランタイムのスレッドを塞がない
    tokio::task::spawn_blocking(move || card::render_png(&card)).await?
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
    let amount = {
        // min > max の設定が入っていても panic させない（Dashboard 側でも検証する）
        let lo = settings.message_xp_min.min(settings.message_xp_max);
        let hi = settings.message_xp_min.max(settings.message_xp_max);
        let mut rng = rand::thread_rng();
        rng.gen_range(lo..=hi)
    };
    let Some(total) = db::add_message_xp(
        &data.db,
        guild_id.get() as i64,
        msg.author.id.get() as i64,
        amount,
        now,
        settings.message_cooldown_secs,
    )
    .await?
    else {
        return Ok(()); // クールダウン中
    };
    let grant = XpGrant {
        total_xp: total,
        old_level: levels::level_from_xp(total - amount),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: u64, avatar: Option<&str>, discriminator: Option<u16>) -> User {
        let mut user = User::default();
        user.id = UserId::new(id);
        user.avatar = avatar.map(|h| h.parse().unwrap());
        user.discriminator = discriminator.and_then(std::num::NonZeroU16::new);
        user
    }

    #[test]
    fn avatar_url_uses_user_avatar_as_png() {
        let u = user(42, Some("a_0123456789abcdef0123456789abcdef"), None);
        assert_eq!(
            avatar_url(GuildId::new(1), None, &u),
            "https://cdn.discordapp.com/avatars/42/a_0123456789abcdef0123456789abcdef.png?size=256"
        );
    }

    #[test]
    fn avatar_url_falls_back_to_default() {
        let new_name = user(1 << 22, None, None);
        assert_eq!(
            avatar_url(GuildId::new(1), None, &new_name),
            "https://cdn.discordapp.com/embed/avatars/1.png"
        );
        let legacy = user(5, None, Some(1337));
        assert_eq!(
            avatar_url(GuildId::new(1), None, &legacy),
            "https://cdn.discordapp.com/embed/avatars/2.png"
        );
    }
}
