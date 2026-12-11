use crate::db;
use crate::levels::{self, handler};
use crate::{Context, Error};
use poise::serenity_prelude as serenity;

/// 自分または指定ユーザーのレベルカードを表示する
#[poise::command(slash_command, guild_only)]
pub async fn rank(
    ctx: Context<'_>,
    #[description = "対象ユーザー（省略時は自分）"] user: Option<serenity::User>,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    // アバターの取得と描画に数秒かかることがあるので先に応答を保留する
    ctx.defer().await?;
    let target = user.as_ref().unwrap_or_else(|| ctx.author());
    let data = ctx.data();
    let state = db::get_user_xp(&data.db, guild_id.get() as i64, target.id.get() as i64).await?;
    match handler::card_png(
        ctx.serenity_context(),
        data,
        guild_id,
        target.id,
        state.xp,
        None,
    )
    .await
    {
        Ok(png) => {
            ctx.send(
                poise::CreateReply::default()
                    .attachment(serenity::CreateAttachment::bytes(png, "rank.png")),
            )
            .await?;
        }
        Err(e) => {
            tracing::warn!("レベルカードの生成に失敗（埋め込みで表示します）: {e}");
            let (level, into, needed) = levels::level_progress(state.xp);
            let position = db::xp_rank_position(&data.db, guild_id.get() as i64, state.xp).await?;
            let embed = serenity::CreateEmbed::new()
                .title(format!("{} のレベル", target.name))
                .field("レベル", level.to_string(), true)
                .field("総XP", state.xp.to_string(), true)
                .field("順位", format!("#{position}"), true)
                .field(
                    "次のレベルまで",
                    format!(
                        "あと {} XP（現在レベル内 {into} / {needed}）",
                        needed - into
                    ),
                    false,
                );
            ctx.send(poise::CreateReply::default().embed(embed)).await?;
        }
    }
    Ok(())
}

/// XPランキングを表示する
#[poise::command(slash_command, guild_only)]
pub async fn levels(
    ctx: Context<'_>,
    #[description = "ページ（1始まり）"] page: Option<u32>,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let page = page.unwrap_or(1).max(1);
    let rows = db::xp_leaderboard(
        &ctx.data().db,
        guild_id.get() as i64,
        10,
        (page as i64 - 1) * 10,
    )
    .await?;
    if rows.is_empty() {
        ctx.send(
            poise::CreateReply::default()
                .content("まだXPの記録がありません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    let body = rows
        .iter()
        .enumerate()
        .map(|(i, (user_id, xp))| {
            format!(
                "{}. <@{}> — レベル {}（{} XP）",
                (page as usize - 1) * 10 + i + 1,
                user_id,
                levels::level_from_xp(*xp),
                xp
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let embed = serenity::CreateEmbed::new()
        .title(format!("レベルランキング（ページ {page}）"))
        .description(body);
    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

/// XPを加減算する
#[poise::command(slash_command, guild_only)]
pub async fn addxp(
    ctx: Context<'_>,
    #[description = "対象ユーザー"] user: serenity::User,
    #[description = "加減算するXP（マイナス可）"] amount: i64,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    // 自分自身や自分以上の役職のメンバーの値は変えられない
    // （自分に XP や招待数を足して報酬ロールを得る、を防ぐ）
    if !crate::roles::guard_target(ctx, guild_id, user.id).await? {
        return Ok(());
    }
    let data = ctx.data();
    // レベルアップ判定のため、加算前のXPを控える
    let before = db::get_user_xp(&data.db, guild_id.get() as i64, user.id.get() as i64).await?;
    let total = db::add_user_xp(
        &data.db,
        guild_id.get() as i64,
        user.id.get() as i64,
        amount,
        None,
    )
    .await?;
    let total = if total < 0 {
        db::set_user_xp(&data.db, guild_id.get() as i64, user.id.get() as i64, 0).await?;
        0
    } else {
        total
    };
    handler::apply_level_roles(
        ctx.serenity_context(),
        data,
        guild_id,
        user.id,
        levels::level_from_xp(total),
    )
    .await
    .map_err(|e| tracing::warn!("レベルロールの付与に失敗: {e}"))
    .ok();
    // 結果の返信ではメンションを飛ばさない（名前として表示だけする）
    ctx.send(
        poise::CreateReply::default()
            .content(format!(
                "<@{}> のXPを {:+} しました（総XP {}、レベル {}）",
                user.id.get(),
                amount,
                total,
                levels::level_from_xp(total)
            ))
            .allowed_mentions(serenity::CreateAllowedMentions::new()),
    )
    .await?;
    // レベルが上がっていたら、通常のレベルアップ通知（カード付き）も出す
    let grant = handler::XpGrant {
        total_xp: total,
        old_level: levels::level_from_xp(before.xp),
        new_level: levels::level_from_xp(total),
    };
    handler::announce_level_up(
        ctx.serenity_context(),
        data,
        Some(ctx.channel_id()),
        user.id,
        &grant,
    )
    .await;
    Ok(())
}

/// XPを絶対値で設定する
#[poise::command(slash_command, guild_only)]
pub async fn setxp(
    ctx: Context<'_>,
    #[description = "対象ユーザー"] user: serenity::User,
    #[description = "設定する総XP"] xp: i64,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    // 自分自身や自分以上の役職のメンバーの値は変えられない
    // （自分に XP や招待数を足して報酬ロールを得る、を防ぐ）
    if !crate::roles::guard_target(ctx, guild_id, user.id).await? {
        return Ok(());
    }
    let data = ctx.data();
    db::set_user_xp(&data.db, guild_id.get() as i64, user.id.get() as i64, xp).await?;
    handler::apply_level_roles(
        ctx.serenity_context(),
        data,
        guild_id,
        user.id,
        levels::level_from_xp(xp.max(0)),
    )
    .await
    .map_err(|e| tracing::warn!("レベルロールの付与に失敗: {e}"))
    .ok();
    ctx.send(crate::no_ping_reply(format!(
        "<@{}> のXPを {} に設定しました（レベル {}）",
        user.id.get(),
        xp.max(0),
        levels::level_from_xp(xp.max(0))
    )))
    .await?;
    Ok(())
}

/// レベルロールの一覧を表示する
#[poise::command(slash_command, guild_only)]
pub async fn levelroles(ctx: Context<'_>) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let rows = db::list_level_roles(&ctx.data().db, guild_id.get() as i64).await?;
    if rows.is_empty() {
        ctx.send(
            poise::CreateReply::default()
                .content("レベルロールは設定されていません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    let body = rows
        .iter()
        .map(|(role_id, level)| format!("レベル {level} → <@&{role_id}>"))
        .collect::<Vec<_>>()
        .join("\n");
    let embed = serenity::CreateEmbed::new()
        .title("レベルロール")
        .description(body);
    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

/// レベルロールを追加・更新する
#[poise::command(slash_command, guild_only)]
pub async fn levelroleadd(
    ctx: Context<'_>,
    #[description = "付与するロール"] role: serenity::Role,
    #[description = "必要なレベル"] level: i64,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    if let Err(message) = crate::roles::check_reward_role(ctx, guild_id, &role).await {
        ctx.send(
            poise::CreateReply::default()
                .content(message)
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    db::upsert_level_role(
        &ctx.data().db,
        guild_id.get() as i64,
        role.id.get() as i64,
        level.max(1),
    )
    .await?;
    ctx.send(crate::no_ping_reply(format!(
        "レベルロールを設定しました: レベル {} → <@&{}>",
        level.max(1),
        role.id.get()
    )))
    .await?;
    Ok(())
}

/// レベルロールを削除する
#[poise::command(slash_command, guild_only)]
pub async fn levelroleremove(
    ctx: Context<'_>,
    #[description = "対象ロール"] role: serenity::Role,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    if db::delete_level_role(&ctx.data().db, guild_id.get() as i64, role.id.get() as i64).await? {
        ctx.send(crate::no_ping_reply(format!(
            "レベルロールを削除しました: <@&{}>",
            role.id.get()
        )))
        .await?;
    } else {
        ctx.send(
            poise::CreateReply::default()
                .content("そのロールのレベルロールは設定されていません。")
                .ephemeral(true),
        )
        .await?;
    }
    Ok(())
}

/// 指定メンバーのレベルロールを再評価する
#[poise::command(slash_command, guild_only)]
pub async fn levelrefresh(
    ctx: Context<'_>,
    #[description = "対象メンバー"] user: serenity::Member,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let data = ctx.data();
    let state = db::get_user_xp(&data.db, guild_id.get() as i64, user.user.id.get() as i64).await?;
    handler::apply_level_roles(
        ctx.serenity_context(),
        data,
        guild_id,
        user.user.id,
        levels::level_from_xp(state.xp),
    )
    .await?;
    ctx.send(crate::no_ping_reply(format!(
        "<@{}> のレベルロールを再評価しました",
        user.user.id.get()
    )))
    .await?;
    Ok(())
}
