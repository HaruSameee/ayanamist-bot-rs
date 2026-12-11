//! モデレーター用メモのコマンド。

use super::*;

/// メンバーにスタッフ用メモを追加する
#[poise::command(slash_command, guild_only)]
pub async fn noteadd(
    ctx: Context<'_>,
    #[description = "対象ユーザー"] user: serenity::User,
    #[description = "メモ内容"] body: String,
) -> Result<(), Error> {
    let Some((guild_id, _settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    let id = db::insert_mod_note(
        &ctx.data().db,
        guild_id.get() as i64,
        user.id.get() as i64,
        ctx.author().id.get() as i64,
        &body,
        db::now_unix(),
    )
    .await?;
    ctx.send(crate::ephemeral_reply(format!("メモ #{id} を追加しました")))
        .await?;
    Ok(())
}

/// メンバーのメモ一覧を表示する
#[poise::command(slash_command, guild_only)]
pub async fn notes(
    ctx: Context<'_>,
    #[description = "対象ユーザー"] user: serenity::User,
) -> Result<(), Error> {
    let Some((guild_id, _settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    let rows =
        db::list_mod_notes(&ctx.data().db, guild_id.get() as i64, user.id.get() as i64).await?;
    if rows.is_empty() {
        ctx.send(crate::ephemeral_reply("メモはありません。"))
            .await?;
        return Ok(());
    }
    let body = rows
        .iter()
        .map(|n| {
            format!(
                "**#{}** {} — by <@{}> <t:{}:R>",
                n.id, n.body, n.author_id, n.created_at
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let embed = serenity::CreateEmbed::new()
        .title(format!("<@{}> のメモ", user.id.get()))
        .description(crate::moderation::truncate_for_embed(&body));
    ctx.send(poise::CreateReply::default().embed(embed).ephemeral(true))
        .await?;
    Ok(())
}

/// メモを削除する
#[poise::command(slash_command, guild_only)]
pub async fn notedel(ctx: Context<'_>, #[description = "メモID"] id: i64) -> Result<(), Error> {
    let Some((_guild_id, _settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    if db::delete_mod_note(&ctx.data().db, id).await? {
        ctx.send(crate::ephemeral_reply(format!("メモ #{id} を削除しました")))
            .await?;
    } else {
        ctx.send(crate::ephemeral_reply("メモが見つかりません。"))
            .await?;
    }
    Ok(())
}
