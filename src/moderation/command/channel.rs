//! チャンネル操作のコマンド（メッセージ一括削除・低速モード）。

use super::*;

/// メッセージを一括削除する
#[poise::command(slash_command, guild_only)]
pub async fn purge(
    ctx: Context<'_>,
    #[description = "削除する件数（1〜1000）"] amount: u32,
    #[description = "このユーザーのメッセージだけを対象にする"] user: Option<serenity::User>,
) -> Result<(), Error> {
    let Some((_guild_id, _settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    ctx.defer_ephemeral().await?;
    let http = &ctx.serenity_context().http;
    let channel_id = ctx.channel_id();
    let amount = amount.clamp(1, 1000);
    let now = serenity::Timestamp::now().unix_timestamp();
    let mut scanned = 0u32;
    let mut deleted = 0usize;
    let mut skipped_old = 0usize;
    let mut before: Option<serenity::MessageId> = None;

    while scanned < amount {
        let limit = (amount - scanned).min(100) as u8;
        let mut builder = serenity::GetMessages::new().limit(limit);
        if let Some(b) = before {
            builder = builder.before(b);
        }
        let messages = channel_id.messages(http, builder).await?;
        if messages.is_empty() {
            break;
        }
        before = messages.last().map(|m| m.id);
        scanned += messages.len() as u32;

        let mut batch: Vec<serenity::MessageId> = Vec::new();
        for message in &messages {
            if let Some(target) = &user
                && message.author.id != target.id
            {
                continue;
            }
            // 一括削除できるのは14日以内のメッセージだけ
            if now - message.timestamp.unix_timestamp() > 14 * 24 * 60 * 60 {
                skipped_old += 1;
                continue;
            }
            batch.push(message.id);
        }
        if batch.len() == 1 {
            channel_id.delete_message(http, batch[0]).await?;
            deleted += 1;
        } else if !batch.is_empty() {
            channel_id.delete_messages(http, &batch).await?;
            deleted += batch.len();
        }
        if messages.len() < limit as usize {
            break;
        }
    }

    let mut reply = format!("{deleted} 件のメッセージを削除しました。");
    if skipped_old > 0 {
        reply.push_str(&format!(
            "（14日より古い {skipped_old} 件は一括削除できないためスキップ）"
        ));
    }
    ctx.send(crate::ephemeral_reply(reply)).await?;
    Ok(())
}

/// 現在のチャンネルにスローモードを設定する
#[poise::command(slash_command, guild_only)]
pub async fn slowmode(
    ctx: Context<'_>,
    #[description = "間隔（秒、0で解除、最大21600）"] seconds: u16,
) -> Result<(), Error> {
    let Some((_guild_id, _settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    let seconds = seconds.min(21_600);
    let http = &ctx.serenity_context().http;
    ctx.channel_id()
        .edit(
            http,
            serenity::EditChannel::new().rate_limit_per_user(seconds),
        )
        .await?;
    ctx.say(format!("スローモードを {seconds} 秒に設定しました"))
        .await?;
    Ok(())
}
