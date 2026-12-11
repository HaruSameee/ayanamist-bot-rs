//! ケース（処分記録）の閲覧と編集のコマンド。

use super::*;

fn case_line(case: &db::ModCase) -> String {
    let reason = case.reason.as_deref().unwrap_or("（理由なし）");
    let points = if case.points > 0 {
        format!(" (+{}pt)", case.points)
    } else {
        String::new()
    };
    let active = if case.active { "" } else { " [無効]" };
    format!(
        "**#{}** {} <@{}> by <@{}>{}{} — {} <t:{}:R>",
        case.id,
        case.action,
        case.user_id,
        case.moderator_id,
        points,
        active,
        reason,
        case.created_at
    )
}

/// ケース一覧を表示する
#[poise::command(slash_command, guild_only)]
pub async fn cases(
    ctx: Context<'_>,
    #[description = "対象ユーザーで絞り込む"] user: Option<serenity::User>,
    #[description = "アクションで絞り込む（warn/timeout/kick/ban等）"] action: Option<String>,
    #[description = "ページ（1始まり）"] page: Option<u32>,
) -> Result<(), Error> {
    let Some((guild_id, _settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    let page = page.unwrap_or(1).max(1);
    let limit = 10i64;
    let offset = (page as i64 - 1) * limit;
    let rows = db::list_mod_cases(
        &ctx.data().db,
        guild_id.get() as i64,
        user.map(|u| u.id.get() as i64),
        action.as_deref(),
        limit,
        offset,
    )
    .await?;
    if rows.is_empty() {
        ctx.send(crate::ephemeral_reply("該当するケースはありません。"))
            .await?;
        return Ok(());
    }
    let body = rows.iter().map(case_line).collect::<Vec<_>>().join("\n");
    let embed = serenity::CreateEmbed::new()
        .title(format!("モデレーションケース（ページ {page}）"))
        .description(crate::moderation::truncate_for_embed(&body));
    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

/// ケースの詳細を表示する
#[poise::command(slash_command, guild_only)]
pub async fn caseinfo(
    ctx: Context<'_>,
    #[description = "ケース番号"] id: i64,
) -> Result<(), Error> {
    let Some((_guild_id, _settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    let Some(case) = db::get_mod_case(&ctx.data().db, id).await? else {
        ctx.send(crate::ephemeral_reply("ケースが見つかりません。"))
            .await?;
        return Ok(());
    };
    let embed = serenity::CreateEmbed::new()
        .title(format!("Case #{}", case.id))
        .description(crate::moderation::truncate_for_embed(&case_line(&case)));
    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

/// ケースの理由を編集する
#[poise::command(slash_command, guild_only)]
pub async fn caseedit(
    ctx: Context<'_>,
    #[description = "ケース番号"] id: i64,
    #[description = "新しい理由"] reason: String,
) -> Result<(), Error> {
    let Some((_guild_id, _settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    if db::update_mod_case_reason(&ctx.data().db, id, Some(&reason)).await? {
        ctx.say(format!("ケース #{id} の理由を更新しました"))
            .await?;
    } else {
        ctx.send(crate::ephemeral_reply("ケースが見つかりません。"))
            .await?;
    }
    Ok(())
}

/// ケースの有効/無効を切り替える（無効な警告はポイントに数えない）
#[poise::command(slash_command, guild_only)]
pub async fn casetoggle(
    ctx: Context<'_>,
    #[description = "ケース番号"] id: i64,
) -> Result<(), Error> {
    let Some((_guild_id, _settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    let Some(case) = db::get_mod_case(&ctx.data().db, id).await? else {
        ctx.send(crate::ephemeral_reply("ケースが見つかりません。"))
            .await?;
        return Ok(());
    };
    db::set_mod_case_active(&ctx.data().db, id, !case.active).await?;
    ctx.say(format!(
        "ケース #{} を{}にしました",
        id,
        if case.active { "無効" } else { "有効" }
    ))
    .await?;
    Ok(())
}
