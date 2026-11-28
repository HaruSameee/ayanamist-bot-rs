use crate::db;
use crate::security::{self, SecuritySettings};
use crate::{Data, Error};
use poise::serenity_prelude as serenity;
use serenity::{EditMember, GuildId, Member, RoleId, UserId};

/// Discord が自動管理するロール（連携ロール・ブースター等）の ID 集合。
/// これらは手動で付け外しできないため、保存・復元・Hold 判定から除外する。
fn managed_role_ids(ctx: &serenity::Context, guild_id: GuildId) -> std::collections::HashSet<u64> {
    ctx.cache
        .guild(guild_id)
        .map(|guild| {
            guild
                .roles
                .values()
                .filter(|role| role.managed)
                .map(|role| role.id.get())
                .collect()
        })
        .unwrap_or_default()
}

/// メンバーを隔離する: 現在のロールを保存し、隔離ロールだけに付け替える。
pub async fn quarantine_member(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    member: &Member,
    author_id: u64,
    reason: &str,
) -> Result<(), Error> {
    let settings = security::settings(data);
    if !settings.quarantine.enabled {
        return Err("隔離機能が無効化されています".into());
    }
    let role_id = settings
        .quarantine
        .role_id
        .ok_or("隔離ロールが未設定です（Dashboard で quarantine.role_id を設定してください）")?;

    // 二重隔離では保存ロールを上書きしない（解除時の復元先を守る）
    if db::get_quarantine(&data.db, guild_id.get() as i64, member.user.id.get() as i64)
        .await?
        .is_none()
    {
        let managed = managed_role_ids(ctx, guild_id);
        let saved: Vec<i64> = member
            .roles
            .iter()
            .map(|role| role.get() as i64)
            .filter(|id| !managed.contains(&(*id as u64)))
            .collect();
        db::insert_quarantine(
            &data.db,
            guild_id.get() as i64,
            member.user.id.get() as i64,
            &saved,
            Some(reason),
            author_id as i64,
            db::now_unix(),
        )
        .await?;
    }

    let mut member = member.clone();
    member
        .edit(ctx, EditMember::new().roles(vec![RoleId::new(role_id)]))
        .await?;
    tracing::info!(
        "隔離: user {} を隔離しました（実行者 {}）",
        member.user.id.get(),
        author_id
    );
    Ok(())
}

/// 隔離を解除し、保存していたロールを復元する。隔離中でなければ false。
pub async fn release_member(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    user_id: UserId,
) -> Result<bool, Error> {
    let Some(saved) =
        db::get_quarantine(&data.db, guild_id.get() as i64, user_id.get() as i64).await?
    else {
        return Ok(false);
    };
    // 先に DB の記録を消す。ロール復元を先にすると、その間に Quarantine Hold が
    // 「まだ隔離中」と判断して付け直してしまう競合がある。Hold は DB 記録を
    // 正とするため、記録を消せば以降は付け直されない。
    db::delete_quarantine(&data.db, guild_id.get() as i64, user_id.get() as i64).await?;
    let managed = managed_role_ids(ctx, guild_id);
    let mut member = guild_id.member(ctx, user_id).await?;
    let roles: Vec<RoleId> = saved
        .iter()
        .map(|id| *id as u64)
        .filter(|id| !managed.contains(id))
        .map(RoleId::new)
        .collect();
    if let Err(e) = member.edit(ctx, EditMember::new().roles(roles)).await {
        // 記録は消えているので Hold との競合は起きない。復元失敗は手動対応のため残す。
        tracing::error!(
            "隔離解除: user {} のロール復元に失敗しました（保存ロール: {saved:?}）: {e}",
            user_id.get()
        );
        return Err(e.into());
    }
    tracing::info!("隔離解除: user {} のロールを復元しました", user_id.get());
    Ok(true)
}

/// 隔離中かどうか。
pub async fn is_quarantined(
    data: &Data,
    guild_id: GuildId,
    user_id: UserId,
) -> Result<bool, Error> {
    Ok(
        db::get_quarantine(&data.db, guild_id.get() as i64, user_id.get() as i64)
            .await?
            .is_some(),
    )
}

/// Quarantine Hold: 隔離中メンバーのロールが隔離ロール以外を含む/欠ける場合に付け直す。
/// メンバー更新イベントから呼ばれる。付け直したら true。
pub async fn enforce_hold(
    ctx: &serenity::Context,
    data: &Data,
    settings: &SecuritySettings,
    guild_id: GuildId,
    user_id: UserId,
    current_roles: &[RoleId],
) -> Result<bool, Error> {
    if !settings.quarantine.enabled || !settings.quarantine.hold {
        return Ok(false);
    }
    let Some(role_id) = settings.quarantine.role_id else {
        return Ok(false);
    };
    if !is_quarantined(data, guild_id, user_id).await? {
        return Ok(false);
    }
    let quarantine_role = RoleId::new(role_id);
    // 管理ロール（連携・ブースター等）は外せないので、判定から除外する。
    // 除外しないと clean にならず、Hold が付け直しを繰り返してしまう。
    let managed = managed_role_ids(ctx, guild_id);
    let effective: Vec<RoleId> = current_roles
        .iter()
        .copied()
        .filter(|role| !managed.contains(&role.get()))
        .collect();
    let clean = effective.len() == 1 && effective[0] == quarantine_role;
    if clean {
        return Ok(false);
    }
    // Bot 自身の変更（隔離適用そのもの）でも1回はここを通るが、付け替え後は clean になる
    let mut member = guild_id.member(ctx, user_id).await?;
    member
        .edit(ctx, EditMember::new().roles(vec![quarantine_role]))
        .await?;
    tracing::warn!(
        "Quarantine Hold: user {} のロール変更を巻き戻しました",
        user_id.get()
    );
    if let Some(channel_id) = security::log_channel_id(data) {
        serenity::ChannelId::new(channel_id)
            .say(
                ctx,
                format!(
                    "🛡 Quarantine Hold: <@{}> のロール変更を巻き戻しました（隔離中）",
                    user_id.get()
                ),
            )
            .await
            .map_err(|e| tracing::warn!("セキュリティログの投稿に失敗: {e}"))
            .ok();
    }
    Ok(true)
}
