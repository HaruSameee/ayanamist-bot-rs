use crate::db;
use crate::moderation::{self, ModerationSettings};
use crate::security::{self, MODULE, ModAction};
use crate::{Context, Error};
use poise::serenity_prelude as serenity;
use serenity::{
    ChannelType, EditChannel, GuildChannel, PermissionOverwrite, PermissionOverwriteType,
    Permissions, RoleId,
};

fn moderation_settings(ctx: Context<'_>) -> ModerationSettings {
    ctx.data()
        .settings
        .get_or_default(ctx.data().config.guild.guild_id.get(), moderation::MODULE)
}

/// メンバーを隔離する（ロールを保存して隔離ロールだけに付け替える）
#[poise::command(slash_command, guild_only)]
pub async fn quarantine(
    ctx: Context<'_>,
    #[description = "対象メンバー"] user: serenity::Member,
    #[description = "理由"] reason: Option<String>,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    if let Err(message) = crate::roles::check_target_hierarchy(ctx, guild_id, user.user.id).await {
        ctx.send(
            poise::CreateReply::default()
                .content(message)
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    let data = ctx.data();
    let reason_ref = reason.as_deref().unwrap_or("手動隔離");
    security::quarantine::quarantine_member(
        ctx.serenity_context(),
        data,
        guild_id,
        &user,
        ctx.author().id.get(),
        reason_ref,
    )
    .await?;
    let case = moderation::action::record_case(
        data,
        guild_id,
        user.user.id,
        ctx.author().id.get(),
        "quarantine",
        Some(reason_ref),
        0,
    )
    .await?;
    moderation::action::post_case_log(
        &ctx.serenity_context().http,
        &moderation_settings(ctx),
        &case,
    )
    .await;
    ctx.send(crate::no_ping_reply(format!(
        "<@{}> を隔離しました（ケース #{}）",
        user.user.id.get(),
        case.id
    )))
    .await?;
    Ok(())
}

/// 隔離を解除してロールを復元する
#[poise::command(slash_command, guild_only)]
pub async fn unquarantine(
    ctx: Context<'_>,
    // Member ではなく User で受ける。サーバーを抜けた相手の隔離記録も解除できるように。
    #[description = "対象ユーザー"] user: serenity::User,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    if let Err(message) = crate::roles::check_target_hierarchy(ctx, guild_id, user.id).await {
        ctx.send(
            poise::CreateReply::default()
                .content(message)
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    let data = ctx.data();
    let Some(record) =
        db::get_quarantine_record(&data.db, guild_id.get() as i64, user.id.get() as i64).await?
    else {
        ctx.send(
            poise::CreateReply::default()
                .content("そのメンバーは隔離されていません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    };
    // 隔離中の相手は隔離ロールしか持たないため、上の階層チェックは素通りする。
    // 復元されるロールが実行者より上でないことを別に確認する。
    let saved: Vec<RoleId> = record
        .saved_roles
        .iter()
        .filter(|id| **id > 0)
        .map(|id| RoleId::new(*id as u64))
        .collect();
    if let Err(message) = crate::roles::check_restorable_roles(ctx, guild_id, &saved).await {
        ctx.send(
            poise::CreateReply::default()
                .content(message)
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    if !security::quarantine::release_member(ctx.serenity_context(), data, guild_id, user.id)
        .await?
    {
        ctx.send(
            poise::CreateReply::default()
                .content("そのメンバーは隔離されていません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    let case = moderation::action::record_case(
        data,
        guild_id,
        user.id,
        ctx.author().id.get(),
        "unquarantine",
        None,
        0,
    )
    .await?;
    moderation::action::post_case_log(
        &ctx.serenity_context().http,
        &moderation_settings(ctx),
        &case,
    )
    .await;
    ctx.send(crate::no_ping_reply(format!(
        "<@{}> の隔離を解除しました（ケース #{}）",
        user.id.get(),
        case.id
    )))
    .await?;
    Ok(())
}

/// 隔離中メンバーの一覧を表示する
#[poise::command(slash_command, guild_only)]
pub async fn quarantined(ctx: Context<'_>) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let rows = db::list_quarantine(&ctx.data().db, guild_id.get() as i64).await?;
    if rows.is_empty() {
        ctx.send(
            poise::CreateReply::default()
                .content("隔離中のメンバーはいません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    let body = rows
        .iter()
        .map(|(user_id, reason, author_id, created_at)| {
            format!(
                "<@{user_id}> — {}（実行者 <@{author_id}>、<t:{created_at}:R>）",
                reason.as_deref().unwrap_or("理由なし")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    // 件数が多いと説明文の上限（4096字）を超えて送信自体が失敗するため切り詰める
    let body = moderation::truncate_for_embed(&body);
    let embed = serenity::CreateEmbed::new()
        .title("隔離中メンバー")
        .description(body);
    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

/// ユーザーの現在のヒートを表示する
#[poise::command(slash_command, guild_only)]
pub async fn heat(
    ctx: Context<'_>,
    #[description = "対象ユーザー（省略時は自分）"] user: Option<serenity::User>,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let target = user.as_ref().unwrap_or_else(|| ctx.author());
    let settings = security::settings(ctx.data());
    let state = ctx
        .data()
        .security_state
        .heat
        .get(&(guild_id.get(), target.id.get()));
    let (heat, strikes) = state
        .map(|entry| (entry.heat, entry.strikes))
        .unwrap_or((0.0, 0));
    ctx.send(
        poise::CreateReply::default()
            .content(format!(
                "<@{}> のヒート: {:.0} / {:.0}（ストライク {}）",
                target.id.get(),
                heat,
                settings.heat.timeout_threshold,
                strikes
            ))
            .ephemeral(true),
    )
    .await?;
    Ok(())
}

/// チャンネルのロック状態を切り替える。切り替えたら true。
///
/// ロック時は @everyone 上書きの元の状態を DB に保存し、解除時はそれを
/// 正確に復元する。元から発言禁止だったチャンネル（お知らせ等）を
/// 解除で解放してしまう事故を防ぐため、保存が無いチャンネルの解除は
/// 何もしない。
async fn set_lock(ctx: Context<'_>, channel: &GuildChannel, locked: bool) -> Result<bool, Error> {
    let data = ctx.data();
    let guild_id = channel.guild_id.get() as i64;
    let channel_id = channel.id.get() as i64;
    let everyone = RoleId::new(channel.guild_id.get());
    let mut overwrites = channel.permission_overwrites.clone();
    let existing = overwrites
        .iter()
        .find(|o| o.kind == PermissionOverwriteType::Role(everyone));

    // 編集が成功するまで DB の記録を確定させないための後始末フラグ
    let mut saved_new_state = false;
    if locked {
        // 既にロック中なら元の保存を上書きしない（二重ロックで復元先を失わない）
        if db::get_channel_lock_state(&data.db, guild_id, channel_id)
            .await?
            .is_none()
        {
            saved_new_state = true;
            let state = db::ChannelLockState {
                had_overwrite: existing.is_some(),
                prev_allow_bits: existing.map(|o| o.allow.bits() as i64).unwrap_or(0),
                prev_deny_bits: existing.map(|o| o.deny.bits() as i64).unwrap_or(0),
            };
            db::upsert_channel_lock_state(&data.db, guild_id, channel_id, &state).await?;
        }
        match overwrites
            .iter_mut()
            .find(|o| o.kind == PermissionOverwriteType::Role(everyone))
        {
            Some(overwrite) => {
                overwrite.deny |= Permissions::SEND_MESSAGES;
                overwrite.allow &= !Permissions::SEND_MESSAGES;
            }
            None => overwrites.push(PermissionOverwrite {
                allow: Permissions::empty(),
                deny: Permissions::SEND_MESSAGES,
                kind: PermissionOverwriteType::Role(everyone),
            }),
        }
    } else {
        let Some(state) = db::get_channel_lock_state(&data.db, guild_id, channel_id).await? else {
            return Ok(false); // bot がロックした記録が無いチャンネルは触らない
        };
        // 復元するのは SEND_MESSAGES のビットだけにする。ロック中に管理者が
        // 変えた他の権限ビットまで保存時点の値へ戻すと、その変更が消えてしまう。
        let send = Permissions::SEND_MESSAGES;
        let current = existing.cloned();
        overwrites.retain(|o| o.kind != PermissionOverwriteType::Role(everyone));
        let (mut allow, mut deny) = match &current {
            Some(o) => (o.allow, o.deny),
            None => (Permissions::empty(), Permissions::empty()),
        };
        if state.had_overwrite {
            let prev_allow = Permissions::from_bits_truncate(state.prev_allow_bits as u64);
            let prev_deny = Permissions::from_bits_truncate(state.prev_deny_bits as u64);
            allow = (allow & !send) | (prev_allow & send);
            deny = (deny & !send) | (prev_deny & send);
            overwrites.push(PermissionOverwrite {
                allow,
                deny,
                kind: PermissionOverwriteType::Role(everyone),
            });
        } else {
            // 元々上書きが無かったチャンネル: ロックで付けた SEND の deny を外す。
            // 他のビットが残っていれば上書き自体は残し、空なら付けない（= 削除）。
            allow &= !send;
            deny &= !send;
            if !allow.is_empty() || !deny.is_empty() {
                overwrites.push(PermissionOverwrite {
                    allow,
                    deny,
                    kind: PermissionOverwriteType::Role(everyone),
                });
            }
        }
    }
    let mut channel = channel.clone();
    if let Err(e) = channel
        .edit(
            ctx.serenity_context(),
            EditChannel::new().permissions(overwrites),
        )
        .await
    {
        // ロックに失敗したのに記録だけ残ると、次の解除で「元の状態」として
        // 古い値を復元してしまう。この呼び出しで作った記録なら消しておく。
        if saved_new_state
            && let Err(del_err) =
                db::delete_channel_lock_state(&data.db, guild_id, channel_id).await
        {
            tracing::error!("ロック失敗後の記録削除にも失敗しました: {del_err}");
        }
        return Err(e.into());
    }
    if !locked {
        // 解除の記録は、権限を実際に戻せてから消す。先に消すと、編集に失敗した
        // ときに復元先が失われ、再実行しても「bot がロックしていない」扱いになる。
        db::delete_channel_lock_state(&data.db, guild_id, channel_id).await?;
    }
    Ok(true)
}

/// チャンネルをロックダウンする（@everyone の発言を禁止）
#[poise::command(slash_command, guild_only)]
pub async fn lockdown(
    ctx: Context<'_>,
    #[description = "対象チャンネル（省略時は現在のチャンネル）"] channel: Option<GuildChannel>,
) -> Result<(), Error> {
    let target = match channel {
        Some(channel) => channel,
        None => ctx
            .guild()
            .ok_or("ギルド内でのみ使えます")?
            .channels
            .get(&ctx.channel_id())
            .cloned()
            .ok_or("チャンネルが見つかりません")?,
    };
    set_lock(ctx, &target, true).await?;
    ctx.say(format!("🔒 <#{}> をロックダウンしました", target.id.get()))
        .await?;
    Ok(())
}

/// チャンネルのロックダウンを解除する
#[poise::command(slash_command, guild_only)]
pub async fn unlock(
    ctx: Context<'_>,
    #[description = "対象チャンネル（省略時は現在のチャンネル）"] channel: Option<GuildChannel>,
) -> Result<(), Error> {
    let target = match channel {
        Some(channel) => channel,
        None => ctx
            .guild()
            .ok_or("ギルド内でのみ使えます")?
            .channels
            .get(&ctx.channel_id())
            .cloned()
            .ok_or("チャンネルが見つかりません")?,
    };
    if set_lock(ctx, &target, false).await? {
        ctx.say(format!(
            "🔓 <#{}> のロックダウンを解除しました",
            target.id.get()
        ))
        .await?;
    } else {
        ctx.send(
            poise::CreateReply::default()
                .content("このチャンネルは bot によってロックダウンされていません。")
                .ephemeral(true),
        )
        .await?;
    }
    Ok(())
}

/// 全テキストチャンネルをロックダウンする
#[poise::command(slash_command, guild_only)]
pub async fn lockdownall(ctx: Context<'_>) -> Result<(), Error> {
    ctx.defer().await?;
    let guild = ctx.guild().ok_or("ギルド内でのみ使えます")?.clone();
    let mut count = 0;
    for channel in guild.channels.values() {
        if matches!(channel.kind, ChannelType::Text | ChannelType::News)
            && matches!(set_lock(ctx, channel, true).await, Ok(true))
        {
            count += 1;
        }
    }
    ctx.say(format!("🔒 {count} 件のチャンネルをロックダウンしました"))
        .await?;
    Ok(())
}

/// 全テキストチャンネルのロックダウンを解除する
#[poise::command(slash_command, guild_only)]
pub async fn unlockall(ctx: Context<'_>) -> Result<(), Error> {
    ctx.defer().await?;
    let guild = ctx.guild().ok_or("ギルド内でのみ使えます")?.clone();
    let mut count = 0;
    for channel in guild.channels.values() {
        if matches!(channel.kind, ChannelType::Text | ChannelType::News)
            && matches!(set_lock(ctx, channel, false).await, Ok(true))
        {
            count += 1;
        }
    }
    ctx.say(format!(
        "🔓 {count} 件のチャンネルのロックダウンを解除しました"
    ))
    .await?;
    Ok(())
}

/// 参加ロックダウンのモードを設定する（off/timeout/kick/ban/quarantine）
#[poise::command(slash_command, guild_only)]
pub async fn lockdownjoin(
    ctx: Context<'_>,
    #[description = "モード: off / timeout / kick / ban / quarantine"] mode: String,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    // セキュリティ設定の変更なので、オーナーかオーナーが指定した信頼リストに限る。
    // 以前はモデレーター権限だけで変更でき、他の設定（Dashboard）と扱いが違った。
    let data = ctx.data();
    let mut settings = security::settings(data);
    let allowed = security::is_owner(ctx.serenity_context(), guild_id, ctx.author().id)
        || ctx
            .author_member()
            .await
            .is_some_and(|member| security::is_nuke_trusted(&settings, &member));
    if !allowed {
        ctx.send(
            poise::CreateReply::default()
                .content(
                    "参加ロックダウンの設定はオーナーと信頼リストのメンバーだけが変更できます。",
                )
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    let Some(action) = ModAction::parse(&mode) else {
        ctx.send(
            poise::CreateReply::default()
                .content("モードは off / timeout / kick / ban / quarantine のいずれかです。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    };
    settings.join_lockdown = action;
    data.settings.set(guild_id.get(), MODULE, &settings).await?;
    ctx.say(format!(
        "参加ロックダウンを「{}」に設定しました",
        action.label()
    ))
    .await?;
    Ok(())
}

/// レイドモードの状態を表示する
#[poise::command(slash_command, guild_only)]
pub async fn raidstatus(ctx: Context<'_>) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let data = ctx.data();
    let settings = security::settings(data);
    let now = db::now_unix();
    let raid_until = data
        .security_state
        .raid_until
        .get(&guild_id.get())
        .map(|until| *until);
    let recent = data
        .security_state
        .joins
        .get(&guild_id.get())
        .map(|joins| {
            joins
                .iter()
                .filter(|t| **t > now - settings.join_raid.window_secs)
                .count()
        })
        .unwrap_or(0);
    let status = match raid_until {
        Some(until) if until > now => format!("レイドモード中（<t:{until}:R> まで）"),
        _ => "通常".to_string(),
    };
    ctx.send(
        poise::CreateReply::default()
            .content(format!(
                "状態: {status}\n直近 {} 分の参加: {} 件（しきい値 {} 件で発動、処分: {}）",
                settings.join_raid.window_secs / 60,
                recent,
                settings.join_raid.join_threshold,
                settings.join_raid.action.label()
            ))
            .ephemeral(true),
    )
    .await?;
    Ok(())
}
