use crate::db;
use crate::invites::handler;
use crate::invites::{InviteSettings, MODULE};
use crate::{Context, Error};
use poise::serenity_prelude as serenity;

fn settings(ctx: Context<'_>) -> InviteSettings {
    ctx.data()
        .settings
        .get_or_default(ctx.data().config.guild.guild_id.get(), MODULE)
}

fn counts_embed(user_id: u64, counts: &db::InviteCounts) -> serenity::CreateEmbed {
    serenity::CreateEmbed::new()
        .title(format!("<@{user_id}> の招待"))
        .field("合計", counts.total().to_string(), true)
        .field("valid", counts.valid.to_string(), true)
        .field("fake", counts.fake.to_string(), true)
        .field("bonus", counts.bonus.to_string(), true)
        .field("退出", counts.leaves.to_string(), true)
}

/// 自分または指定ユーザーの招待数を表示する
#[poise::command(slash_command, guild_only)]
pub async fn invites(
    ctx: Context<'_>,
    #[description = "対象ユーザー（省略時は自分）"] user: Option<serenity::User>,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let target = user.as_ref().unwrap_or_else(|| ctx.author());
    let counts = db::invite_counts(
        &ctx.data().db,
        guild_id.get() as i64,
        target.id.get() as i64,
    )
    .await?;
    ctx.send(poise::CreateReply::default().embed(counts_embed(target.id.get(), &counts)))
        .await?;
    Ok(())
}

/// 招待数ランキングを表示する
#[poise::command(slash_command, guild_only)]
pub async fn leaderboard(
    ctx: Context<'_>,
    #[description = "ページ（1始まり）"] page: Option<u32>,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let page = page.unwrap_or(1).max(1);
    let rows = db::invite_leaderboard(
        &ctx.data().db,
        guild_id.get() as i64,
        10,
        (page as i64 - 1) * 10,
    )
    .await?;
    if rows.is_empty() {
        ctx.send(
            poise::CreateReply::default()
                .content("まだ招待の記録がありません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    let body = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            format!(
                "{}. <@{}> — 合計 {}（valid {} / fake {} / bonus {} / 退出 {}）",
                (page as usize - 1) * 10 + i + 1,
                row.user_id,
                row.counts.total(),
                row.counts.valid,
                row.counts.fake,
                row.counts.bonus,
                row.counts.leaves
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let embed = serenity::CreateEmbed::new()
        .title(format!("招待リーダーボード（ページ {page}）"))
        .description(body);
    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

/// ユーザーの招待の詳細を表示する
#[poise::command(slash_command, guild_only)]
pub async fn info(
    ctx: Context<'_>,
    #[description = "対象ユーザー（省略時は自分）"] user: Option<serenity::User>,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let target = user.as_ref().unwrap_or_else(|| ctx.author());
    let data = ctx.data();
    let counts = db::invite_counts(&data.db, guild_id.get() as i64, target.id.get() as i64).await?;

    let mut embed = counts_embed(target.id.get(), &counts);

    if let Some((inviter_id, code, fake, joined_at, _)) =
        db::member_invited_by(&data.db, target.id.get() as i64).await?
    {
        let inviter = inviter_id.map_or_else(|| "不明".to_string(), |id| format!("<@{id}>"));
        embed = embed.field(
            "招待された情報",
            format!(
                "招待者: {} / コード: {} / {} / <t:{}:F>",
                inviter,
                code.as_deref().unwrap_or("不明"),
                if fake { "fake" } else { "valid" },
                joined_at
            ),
            false,
        );
    }

    let members =
        db::list_invited_members(&data.db, guild_id.get() as i64, target.id.get() as i64, 10)
            .await?;
    if !members.is_empty() {
        let body = members
            .iter()
            .map(|(member_id, fake, joined_at, left_at)| {
                let state = if left_at.is_some() {
                    "退出済み"
                } else if *fake {
                    "fake"
                } else {
                    "valid"
                };
                format!("<@{member_id}>（{state}）<t:{joined_at}:R>")
            })
            .collect::<Vec<_>>()
            .join("\n");
        embed = embed.field("招待したメンバー（直近10件）", body, false);
    }

    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

/// ボーナス招待を付与する
#[poise::command(slash_command, guild_only)]
pub async fn addinvites(
    ctx: Context<'_>,
    #[description = "対象ユーザー"] user: serenity::User,
    #[description = "付与する件数"] amount: i64,
    #[description = "理由"] reason: Option<String>,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    // 自分自身や自分以上の役職のメンバーの値は変えられない
    // （自分に XP や招待数を足して報酬ロールを得る、を防ぐ）
    if !crate::roles::guard_target(ctx, guild_id, user.id).await? {
        return Ok(());
    }
    db::add_invite_bonus(
        &ctx.data().db,
        guild_id.get() as i64,
        user.id.get() as i64,
        amount,
        reason.as_deref(),
        ctx.author().id.get() as i64,
        db::now_unix(),
    )
    .await?;
    let counts =
        db::invite_counts(&ctx.data().db, guild_id.get() as i64, user.id.get() as i64).await?;
    ctx.send(crate::no_ping_reply(format!(
        "<@{}> にボーナス招待 {:+} 件（合計 {} 件）",
        user.id.get(),
        amount,
        counts.total()
    )))
    .await?;
    Ok(())
}

/// ボーナス招待を剥奪する
#[poise::command(slash_command, guild_only)]
pub async fn removeinvites(
    ctx: Context<'_>,
    #[description = "対象ユーザー"] user: serenity::User,
    #[description = "剥奪する件数"] amount: i64,
    #[description = "理由"] reason: Option<String>,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    // 自分自身や自分以上の役職のメンバーの値は変えられない
    // （自分に XP や招待数を足して報酬ロールを得る、を防ぐ）
    if !crate::roles::guard_target(ctx, guild_id, user.id).await? {
        return Ok(());
    }
    db::add_invite_bonus(
        &ctx.data().db,
        guild_id.get() as i64,
        user.id.get() as i64,
        -amount.abs(),
        reason.as_deref(),
        ctx.author().id.get() as i64,
        db::now_unix(),
    )
    .await?;
    let counts =
        db::invite_counts(&ctx.data().db, guild_id.get() as i64, user.id.get() as i64).await?;
    ctx.send(crate::no_ping_reply(format!(
        "<@{}> からボーナス招待 {} 件を剥奪（合計 {} 件）",
        user.id.get(),
        amount.abs(),
        counts.total()
    )))
    .await?;
    Ok(())
}

/// 招待カウントをリセットする（対象省略時は全員）
#[poise::command(slash_command, guild_only)]
pub async fn resetinvites(
    ctx: Context<'_>,
    #[description = "対象ユーザー（省略時は全員）"] user: Option<serenity::User>,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    if let Some(user) = &user
        && !crate::roles::guard_target(ctx, guild_id, user.id).await?
    {
        return Ok(());
    }
    let deleted = db::reset_invites(
        &ctx.data().db,
        guild_id.get() as i64,
        user.as_ref().map(|u| u.id.get() as i64),
    )
    .await?;
    ctx.say(format!(
        "招待カウントをリセットしました（{deleted} 件の記録を削除）"
    ))
    .await?;
    Ok(())
}

/// 招待ランクの一覧を表示する
#[poise::command(slash_command, guild_only)]
pub async fn ranks(ctx: Context<'_>) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let rows = db::list_invite_ranks(&ctx.data().db, guild_id.get() as i64).await?;
    if rows.is_empty() {
        ctx.send(
            poise::CreateReply::default()
                .content("招待ランクは設定されていません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    let body = rows
        .iter()
        .map(|(role_id, threshold)| format!("valid {threshold} 件 → <@&{role_id}>"))
        .collect::<Vec<_>>()
        .join("\n");
    let embed = serenity::CreateEmbed::new()
        .title("招待ランク")
        .description(body);
    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

/// 招待ランクを追加・更新する
#[poise::command(slash_command, guild_only)]
pub async fn rankadd(
    ctx: Context<'_>,
    #[description = "付与するロール"] role: serenity::Role,
    #[description = "必要な valid 招待数"] threshold: i64,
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
    db::upsert_invite_rank(
        &ctx.data().db,
        guild_id.get() as i64,
        role.id.get() as i64,
        threshold.max(1),
    )
    .await?;
    ctx.send(crate::no_ping_reply(format!(
        "招待ランクを設定しました: valid {} 件 → <@&{}>",
        threshold.max(1),
        role.id.get()
    )))
    .await?;
    Ok(())
}

/// 招待ランクを削除する
#[poise::command(slash_command, guild_only)]
pub async fn rankremove(
    ctx: Context<'_>,
    #[description = "対象ロール"] role: serenity::Role,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    if db::delete_invite_rank(&ctx.data().db, guild_id.get() as i64, role.id.get() as i64).await? {
        ctx.send(crate::no_ping_reply(format!(
            "招待ランクを削除しました: <@&{}>",
            role.id.get()
        )))
        .await?;
    } else {
        ctx.send(
            poise::CreateReply::default()
                .content("そのロールのランクは設定されていません。")
                .ephemeral(true),
        )
        .await?;
    }
    Ok(())
}

/// 指定メンバーの招待ランクを再評価する
#[poise::command(slash_command, guild_only)]
pub async fn rankrefresh(
    ctx: Context<'_>,
    #[description = "対象メンバー"] user: serenity::Member,
) -> Result<(), Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let settings = settings(ctx);
    if !settings.ranks_enabled {
        ctx.send(
            poise::CreateReply::default()
                .content("招待ランクは無効化されています。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    handler::apply_ranks(
        ctx.serenity_context(),
        ctx.data(),
        guild_id,
        user.user.id.get(),
    )
    .await?;
    ctx.send(crate::no_ping_reply(format!(
        "<@{}> の招待ランクを再評価しました",
        user.user.id.get()
    )))
    .await?;
    Ok(())
}
