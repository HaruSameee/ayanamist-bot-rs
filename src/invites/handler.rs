use crate::db;
use crate::invites::{self, CachedInvite, InviteSettings, MODULE};
use crate::{Data, Error};
use poise::serenity_prelude as serenity;
use serenity::{ChannelId, GuildId, Member, RoleId, User, UserId};

fn settings(data: &Data) -> InviteSettings {
    data.settings
        .get_or_default(data.config.guild.guild_id.get(), MODULE)
}

/// API から最新の招待一覧を取得する（キャッシュは更新しない）。
async fn fetch_invites(
    ctx: &serenity::Context,
    guild_id: GuildId,
) -> Result<Vec<(String, CachedInvite)>, Error> {
    let rich = guild_id.invites(ctx).await?;
    Ok(rich
        .iter()
        .map(|inv| {
            (
                inv.code.clone(),
                CachedInvite {
                    inviter_id: inv.inviter.as_ref().map(|u| u.id.get()),
                    uses: inv.uses as i64,
                    max_uses: i64::from(inv.max_uses),
                },
            )
        })
        .collect())
}

/// 招待一覧をキャッシュ（メモリ＋DB）へ反映する。
async fn sync_cache(data: &Data, fresh: &[(String, CachedInvite)]) -> Result<(), Error> {
    let guild_id = data.config.guild.guild_id;
    for (code, invite) in fresh {
        data.invite_cache.insert(code.clone(), *invite);
        db::upsert_invite_cache(
            &data.db,
            guild_id.get() as i64,
            code,
            invite.inviter_id.map(|id| id as i64),
            invite.uses,
            db::now_unix(),
        )
        .await?;
    }
    // 一覧から消えた招待（使い切り・期限切れ・削除）をキャッシュから外す。
    // 外さないと、いつまでも「消えた招待」の候補に残り続ける。
    for code in data.invite_cache.retain_fresh(fresh, db::now_unix()) {
        db::delete_invite_cache(&data.db, &code).await?;
    }
    Ok(())
}

/// 起動時: DB のキャッシュをメモリへ読み、その後 API と同期する（失敗しても続行する）。
pub async fn init_cache(ctx: &serenity::Context, data: &Data) {
    let guild_id = data.config.guild.guild_id;
    match db::load_invite_cache(&data.db, guild_id.get() as i64).await {
        Ok(rows) => {
            data.invite_cache.replace_all(rows.into_iter().map(|row| {
                (
                    row.code,
                    CachedInvite {
                        inviter_id: row.inviter_id.map(|id| id as u64),
                        uses: row.uses,
                        // DB には上限を保存していない。直後の API 同期で埋まる。
                        max_uses: 0,
                    },
                )
            }));
        }
        Err(e) => tracing::warn!("招待キャッシュの読み込みに失敗: {e}"),
    }
    match fetch_invites(ctx, guild_id).await {
        Ok(fresh) => {
            if let Err(e) = sync_cache(data, &fresh).await {
                tracing::warn!("招待キャッシュの同期に失敗: {e}");
            }
        }
        Err(e) => tracing::warn!("招待一覧の取得に失敗（Manage Guild 権限が必要）: {e}"),
    }
}

/// 招待数に応じてランクロールを付与する。失敗しても呼び出し元は続行する。
pub async fn apply_ranks(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    user_id: u64,
) -> Result<(), Error> {
    let counts = db::invite_counts(&data.db, guild_id.get() as i64, user_id as i64).await?;
    let ranks = db::list_invite_ranks(&data.db, guild_id.get() as i64).await?;
    if ranks.is_empty() {
        return Ok(());
    }
    let member = guild_id.member(ctx, UserId::new(user_id)).await?;
    // 付与直前の再検証: 修正前に保存された行や権限変更後のロールを弾く
    let candidates: Vec<RoleId> = ranks
        .iter()
        .map(|(id, _)| RoleId::new(*id as u64))
        .collect();
    let grantable = crate::roles::filter_grantable_roles(ctx, guild_id, &candidates).await;
    for (role_id, threshold) in ranks {
        let role_id = RoleId::new(role_id as u64);
        if counts.valid >= threshold
            && grantable.contains(&role_id)
            && !member.roles.contains(&role_id)
        {
            member.add_role(ctx, role_id).await?;
            tracing::info!(
                "招待ランク: user {user_id} にロール {role_id} を付与（valid {}）",
                counts.valid
            );
        }
    }
    Ok(())
}

/// メンバー参加時: 招待者を推定して記録し、参加ログとランク付与を行う。
pub async fn handle_member_add(
    ctx: &serenity::Context,
    data: &Data,
    member: &Member,
) -> Result<(), Error> {
    if member.guild_id != data.config.guild.guild_id {
        return Ok(());
    }
    let settings = settings(data);
    if !settings.enabled {
        return Ok(());
    }
    let guild_id = member.guild_id;
    let joined_at = member
        .joined_at
        .map_or_else(db::now_unix, |t| t.timestamp());

    // 帰属処理を直列化する。同時参加があると招待一覧の差分（uses の増分）を
    // 取り違えて別人の招待に付け替えてしまうため。
    let join_guard = data.invite_cache.join_lock.lock().await;

    // 使われた招待の推定（取得に失敗したら「不明」として続行）
    let mut used: Option<(String, CachedInvite)> = None;
    match fetch_invites(ctx, guild_id).await {
        Ok(fresh) => {
            used = data.invite_cache.detect_used(&fresh, db::now_unix());
            if let Some((code, _)) = &used {
                data.invite_cache.forget_deleted(code);
            }
            if let Err(e) = sync_cache(data, &fresh).await {
                tracing::warn!("招待キャッシュの同期に失敗: {e}");
            }
        }
        Err(e) => tracing::warn!("参加時の招待一覧取得に失敗: {e}"),
    }
    let (code, inviter_id) = match &used {
        Some((code, invite)) => (Some(code.clone()), invite.inviter_id),
        None => (None, None),
    };

    let created_at = member.user.created_at().timestamp();
    let fake = invites::is_fake(
        &settings,
        created_at,
        joined_at,
        member.user.avatar.is_some(),
        inviter_id,
        member.user.id.get(),
    );

    // 初参加かどうか（招待 XP は初参加のときだけ付与する）。以前は退出と
    // 再参加を繰り返すたびに招待者へ XP が入り、XP を稼げてしまっていた。
    let first_join = db::member_invited_by(&data.db, member.user.id.get() as i64)
        .await?
        .is_none();

    db::record_member_invite(
        &data.db,
        guild_id.get() as i64,
        member.user.id.get() as i64,
        inviter_id.map(|id| id as i64),
        code.as_deref(),
        fake,
        joined_at,
    )
    .await?;
    // 帰属の記録が済んだらロックを外す。以降のロール付与・XP・ログ投稿は
    // 遅い API 呼び出しを含むため、持ったままだと参加が集中したときに
    // 後続の参加処理がすべて待たされる（レイド時に詰まる）。
    drop(join_guard);

    if let Some(inviter_id) = inviter_id
        && settings.ranks_enabled
        && !fake
        && let Err(e) = apply_ranks(ctx, data, guild_id, inviter_id).await
    {
        tracing::warn!("招待ランクの付与に失敗: {e}");
    }

    // レベル: 有効な招待なら招待者へXPを付与する
    if !fake
        && first_join
        && let Some(inviter_id) = inviter_id
    {
        let amount = crate::levels::handler::settings(data).invite_xp;
        match crate::levels::handler::grant_xp(ctx, data, guild_id, UserId::new(inviter_id), amount)
            .await
        {
            Ok(Some(grant)) => {
                crate::levels::handler::announce_level_up(
                    ctx,
                    data,
                    None,
                    UserId::new(inviter_id),
                    &grant,
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("招待XPの付与に失敗: {e}"),
        }
    }

    if let Some(channel_id) = settings.join_log_channel_id {
        let counts = match inviter_id {
            Some(id) => db::invite_counts(&data.db, guild_id.get() as i64, id as i64)
                .await
                .unwrap_or_default(),
            None => Default::default(),
        };
        let inviter_name = match inviter_id {
            Some(id) => UserId::new(id)
                .to_user(ctx)
                .await
                .ok()
                .map(|user| user.name),
            None => None,
        };
        let member_count = ctx
            .cache
            .guild(guild_id)
            .map(|guild| guild.member_count)
            .unwrap_or(0);
        let vars = invites::log_vars(
            &member.user.name,
            member.user.id.get(),
            inviter_name.as_deref(),
            inviter_id,
            code.as_deref(),
            &counts,
            member_count,
            created_at,
        );
        let text = invites::render_template(&settings.join_message, &vars);
        ChannelId::new(channel_id)
            .send_message(
                ctx,
                serenity::CreateMessage::new()
                    .content(text)
                    .allowed_mentions(serenity::CreateAllowedMentions::new()),
            )
            .await
            .map_err(|e| tracing::warn!("参加ログの投稿に失敗: {e}"))
            .ok();
    }
    Ok(())
}

/// メンバー退出時: 帰属に退出を記録し、退出ログを投稿する。
pub async fn handle_member_remove(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    user: &User,
) -> Result<(), Error> {
    if guild_id != data.config.guild.guild_id {
        return Ok(());
    }
    let settings = settings(data);
    if !settings.enabled {
        return Ok(());
    }
    let left = db::mark_member_left(&data.db, user.id.get() as i64, db::now_unix()).await?;

    if let Some(channel_id) = settings.leave_log_channel_id {
        let (inviter_id, code, _fake) = left.unwrap_or((None, None, false));
        let inviter_id = inviter_id.map(|id| id as u64);
        let counts = match inviter_id {
            Some(id) => db::invite_counts(&data.db, guild_id.get() as i64, id as i64)
                .await
                .unwrap_or_default(),
            None => Default::default(),
        };
        let inviter_name = match inviter_id {
            Some(id) => UserId::new(id)
                .to_user(ctx)
                .await
                .ok()
                .map(|user| user.name),
            None => None,
        };
        let member_count = ctx
            .cache
            .guild(guild_id)
            .map(|guild| guild.member_count)
            .unwrap_or(0);
        let vars = invites::log_vars(
            &user.name,
            user.id.get(),
            inviter_name.as_deref(),
            inviter_id,
            code.as_deref(),
            &counts,
            member_count,
            user.created_at().timestamp(),
        );
        let text = invites::render_template(&settings.leave_message, &vars);
        ChannelId::new(channel_id)
            .send_message(
                ctx,
                serenity::CreateMessage::new()
                    .content(text)
                    .allowed_mentions(serenity::CreateAllowedMentions::new()),
            )
            .await
            .map_err(|e| tracing::warn!("退出ログの投稿に失敗: {e}"))
            .ok();
    }
    Ok(())
}

/// 招待が作成されたらキャッシュへ足す。
pub async fn handle_invite_create(
    data: &Data,
    guild_id: Option<GuildId>,
    code: &str,
    inviter_id: Option<u64>,
    uses: i64,
    max_uses: i64,
) -> Result<(), Error> {
    if guild_id != Some(data.config.guild.guild_id) {
        return Ok(());
    }
    data.invite_cache.insert(
        code.to_string(),
        CachedInvite {
            inviter_id,
            uses,
            max_uses,
        },
    );
    db::upsert_invite_cache(
        &data.db,
        data.config.guild.guild_id.get() as i64,
        code,
        inviter_id.map(|id| id as i64),
        uses,
        db::now_unix(),
    )
    .await?;
    Ok(())
}

/// 招待が削除されたらキャッシュから外す。上限まで使われた招待は、
/// 参加イベントより先に削除イベントが届くことがあるので、しばらく
/// 「削除済み」として残して参加の判定に使えるようにする。
pub async fn handle_invite_delete(
    data: &Data,
    guild_id: Option<GuildId>,
    code: &str,
) -> Result<(), Error> {
    if guild_id != Some(data.config.guild.guild_id) {
        return Ok(());
    }
    data.invite_cache.mark_deleted(code, db::now_unix());
    db::delete_invite_cache(&data.db, code).await?;
    Ok(())
}
