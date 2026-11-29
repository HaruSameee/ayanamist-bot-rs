//! ボイスステートの監視。bot が接続している VC から人がいなくなったら
//! 自動で退出する（設定 `auto_leave_when_empty`）。

use crate::{Data, Error};
use poise::serenity_prelude as serenity;

pub async fn handle_voice_state_update(
    ctx: &serenity::Context,
    data: &Data,
    new: &serenity::VoiceState,
) -> Result<(), Error> {
    let Some(guild_id) = new.guild_id else {
        return Ok(());
    };
    if guild_id != data.config.guild.guild_id {
        return Ok(());
    }
    let Some(manager) = songbird::get(ctx).await else {
        return Ok(());
    };
    // bot 自身が VC から切断された（蹴られた等）ら、残っている Call と
    // キュー情報を掃除する。残すと「接続中」のまま操作を受け付けてしまう。
    if new.user_id == ctx.cache.current_user().id && new.channel_id.is_none() {
        if manager.get(guild_id).is_some() {
            let _ = manager.remove(guild_id).await;
            data.music_state.clear_guild(guild_id.get());
        }
        return Ok(());
    }
    let settings = crate::music::settings(data);
    if !settings.enabled || !settings.auto_leave_when_empty {
        return Ok(());
    }
    if manager.get(guild_id).is_none() {
        return Ok(());
    }
    let bot_id = ctx.cache.current_user().id;
    // キャッシュの参照（CacheRef）は Send ではないため、await を跨がない
    // ブロックの中で人数だけを数えて参照を落とす。
    let humans = {
        let Some(guild) = ctx.cache.guild(guild_id) else {
            return Ok(());
        };
        let Some(bot_channel) = guild
            .voice_states
            .get(&bot_id)
            .and_then(|state| state.channel_id)
        else {
            return Ok(());
        };
        // bot のチャンネルに残っている「人間」の人数。
        // キャッシュへの反映がイベント発火前か後かに依存しないよう、
        // イベント対象のユーザーはキャッシュから外し、イベント内容で数え直す。
        let is_bot = |user_id: serenity::UserId| {
            user_id == bot_id
                || guild
                    .members
                    .get(&user_id)
                    .map(|member| member.user.bot)
                    .unwrap_or(false)
        };
        let mut count = guild
            .voice_states
            .values()
            .filter(|state| state.channel_id == Some(bot_channel))
            .filter(|state| state.user_id != new.user_id && !is_bot(state.user_id))
            .count();
        if new.channel_id == Some(bot_channel) && !is_bot(new.user_id) {
            count += 1;
        }
        count
    };
    if humans > 0 {
        return Ok(());
    }
    tracing::info!("VC が空になったため自動退出します (guild {guild_id})");
    let _ = manager.remove(guild_id).await;
    data.music_state.clear_guild(guild_id.get());
    Ok(())
}
