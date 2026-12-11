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

/// 付け替え後のロール配列を作る。管理ロールは「外せない」ものとして、
/// 現在持っている分を配列に含めて送る。Discord が管理ロールを黙って残す
/// 挙動でも、弾く挙動でも、これなら安全に付け替えられる。
fn with_current_managed(
    current_roles: &[RoleId],
    managed: &std::collections::HashSet<u64>,
    desired: Vec<RoleId>,
) -> Vec<RoleId> {
    let mut out = desired;
    for role in current_roles {
        if managed.contains(&role.get()) && !out.contains(role) {
            out.push(*role);
        }
    }
    out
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
        .filter(|id| *id != 0)
        .ok_or("隔離ロールが未設定です（Dashboard で quarantine.role_id を設定してください）")?;

    // 二重隔離では保存ロールを上書きしない（解除時の復元先を守る）
    let created = db::get_quarantine(&data.db, guild_id.get() as i64, member.user.id.get() as i64)
        .await?
        .is_none();
    if created {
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

    let managed = managed_role_ids(ctx, guild_id);
    let roles = with_current_managed(&member.roles, &managed, vec![RoleId::new(role_id)]);
    let mut member = member.clone();
    if let Err(e) = member.edit(ctx, EditMember::new().roles(roles)).await {
        // ロールを付け替えられなかったのに記録だけ残ると、本人は普通に参加できる
        // まま「隔離中」扱いになる（/quarantined に載り、Hold も誤作動する）。
        // この呼び出しで作った記録なら消して元に戻す。
        if created
            && let Err(del_err) =
                db::delete_quarantine(&data.db, guild_id.get() as i64, member.user.id.get() as i64)
                    .await
        {
            tracing::error!("隔離失敗後の記録削除にも失敗しました: {del_err}");
        }
        return Err(e.into());
    }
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
    let Some(record) =
        db::get_quarantine_record(&data.db, guild_id.get() as i64, user_id.get() as i64).await?
    else {
        return Ok(false);
    };
    let saved = &record.saved_roles;
    // メンバー取得は記録を消す前に行う。取得に失敗したまま記録を消すと、
    // 保存していたロールが失われ、再試行もできなくなる。
    let mut member = match guild_id.member(ctx, user_id).await {
        Ok(member) => member,
        Err(e) if crate::roles::is_not_found(&e) => {
            // サーバーにいない相手の解除は、記録を消すだけで完了とする。
            db::delete_quarantine(&data.db, guild_id.get() as i64, user_id.get() as i64).await?;
            tracing::info!(
                "隔離解除: user {} はサーバーにいないため記録のみ削除しました",
                user_id.get()
            );
            return Ok(true);
        }
        Err(e) => return Err(e.into()),
    };
    // 先に DB の記録を消す。ロール復元を先にすると、その間に Quarantine Hold が
    // 「まだ隔離中」と判断して付け直してしまう競合がある。Hold は DB 記録を
    // 正とするため、記録を消せば以降は付け直されない。
    db::delete_quarantine(&data.db, guild_id.get() as i64, user_id.get() as i64).await?;
    let managed = managed_role_ids(ctx, guild_id);
    let desired: Vec<RoleId> = saved
        .iter()
        .map(|id| *id as u64)
        .filter(|id| *id != 0 && !managed.contains(id))
        .map(RoleId::new)
        .collect();
    // 管理ロールは現在持っている分を含めて送る（Discord の挙動差に備える）
    let roles = with_current_managed(&member.roles, &managed, desired);
    if let Err(e) = member.edit(ctx, EditMember::new().roles(roles)).await {
        // 復元に失敗したら DB の行を元に戻し、再試行できる状態にする。
        // 行を消したままにすると保存ロールがログにしか残らなくなる。
        tracing::error!(
            "隔離解除: user {} のロール復元に失敗。隔離レコードを復旧します: {e}",
            user_id.get()
        );
        if let Err(restore_err) = db::insert_quarantine(
            &data.db,
            guild_id.get() as i64,
            user_id.get() as i64,
            saved,
            record.reason.as_deref(),
            record.author_id,
            record.created_at,
        )
        .await
        {
            tracing::error!(
                "隔離レコードの復旧にも失敗しました（保存ロール: {saved:?}）: {restore_err}"
            );
        }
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
    let Some(role_id) = settings.quarantine.role_id.filter(|id| *id != 0) else {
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
    let roles = with_current_managed(&member.roles, &managed, vec![quarantine_role]);
    member.edit(ctx, EditMember::new().roles(roles)).await?;
    tracing::warn!(
        "Quarantine Hold: user {} のロール変更を巻き戻しました",
        user_id.get()
    );
    if let Some(channel_id) = security::log_channel_id(data) {
        serenity::ChannelId::new(channel_id)
            .send_message(
                ctx,
                serenity::CreateMessage::new()
                    .content(format!(
                        "🛡 Quarantine Hold: <@{}> のロール変更を巻き戻しました（隔離中）",
                        user_id.get()
                    ))
                    .allowed_mentions(serenity::CreateAllowedMentions::new()),
            )
            .await
            .map_err(|e| tracing::warn!("セキュリティログの投稿に失敗: {e}"))
            .ok();
    }
    Ok(true)
}
