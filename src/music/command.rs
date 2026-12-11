//! 音楽コマンド群。利用条件は「管理者（ADMINISTRATOR）または DJ ロール」。
//! 音源は YouTube の URL / 検索（yt-dlp）と、添付ファイル
//! （30MB 以内・5分以内、Discord CDN からのストリーミング）。

use crate::music::{self, MusicSettings, QueryKind, TrackInfo};
use crate::{Context, Error};
use poise::serenity_prelude as serenity;
use serenity::{ChannelId, GuildId};
use songbird::input::{HlsRequest, HttpRequest, Input};
use songbird::tracks::LoopState;
use std::sync::Arc;

/// 前提チェック（ギルド内・有効・利用権限）。失敗時は返信して None を返す。
async fn guard(ctx: Context<'_>) -> Result<Option<(GuildId, MusicSettings)>, Error> {
    let Some(guild_id) = ctx.guild_id() else {
        ctx.send(
            poise::CreateReply::default()
                .content("ギルド内でのみ使えます")
                .ephemeral(true),
        )
        .await?;
        return Ok(None);
    };
    let settings = music::settings(ctx.data());
    if !settings.enabled {
        ctx.send(
            poise::CreateReply::default()
                .content("音楽機能は無効化されています。")
                .ephemeral(true),
        )
        .await?;
        return Ok(None);
    }
    if !has_access(ctx, &settings).await {
        ctx.send(
            poise::CreateReply::default()
                .content("音楽機能を使う権限がありません（管理者または DJ ロールが必要です）。")
                .ephemeral(true),
        )
        .await?;
        return Ok(None);
    }
    // bot が接続中のときは、同じ VC にいる人だけが操作できる
    // （別の VC からの引き抜きや、無関係な人による停止を防ぐ）
    if let Some(bot_channel) = bot_voice_channel(ctx, guild_id)
        && author_voice_channel(ctx, guild_id) != Some(bot_channel)
    {
        ctx.send(
            poise::CreateReply::default()
                .content("bot と同じボイスチャンネルに参加してください。")
                .ephemeral(true),
        )
        .await?;
        return Ok(None);
    }
    Ok(Some((guild_id, settings)))
}

/// 管理者または DJ ロールを持つか。
async fn has_access(ctx: Context<'_>, settings: &MusicSettings) -> bool {
    let Some(member) = ctx.author_member().await else {
        return false;
    };
    if let Some(dj_role) = settings.dj_role_id
        && member.roles.iter().any(|role| role.get() == dj_role)
    {
        return true;
    }
    let Some(guild) = ctx.guild() else {
        return false;
    };
    if guild.owner_id == member.user.id {
        return true;
    }
    let mut permissions = guild
        .roles
        .get(&serenity::RoleId::new(guild.id.get()))
        .map(|role| role.permissions)
        .unwrap_or_default();
    for role_id in &member.roles {
        if let Some(role) = guild.roles.get(role_id) {
            permissions |= role.permissions;
        }
    }
    permissions.contains(serenity::Permissions::ADMINISTRATOR)
}

/// 実行者が接続している VC。
fn author_voice_channel(ctx: Context<'_>, _guild_id: GuildId) -> Option<ChannelId> {
    ctx.guild()?
        .voice_states
        .get(&ctx.author().id)
        .and_then(|state| state.channel_id)
}

/// bot が接続している VC（キャッシュのボイスステートから）。
fn bot_voice_channel(ctx: Context<'_>, _guild_id: GuildId) -> Option<ChannelId> {
    let bot_id = ctx.serenity_context().cache.current_user().id;
    ctx.guild()?
        .voice_states
        .get(&bot_id)
        .and_then(|state| state.channel_id)
}

/// 実際に接続している Call だけを返す。
///
/// songbird は join に失敗しても Call をマネージャーに残す（manager.rs の
/// join の説明に明記）。残った Call を「接続中」と見なすと、以後の /play が
/// 無音のまま成功扱いになり、/join も「既に接続しています」と言い続ける。
/// 接続していない Call は取り除いて None を返す。
async fn connected_call(
    manager: &songbird::Songbird,
    guild_id: GuildId,
) -> Option<Arc<tokio::sync::Mutex<songbird::Call>>> {
    let call = manager.get(guild_id)?;
    let connected = call.lock().await.current_channel().is_some();
    if connected {
        return Some(call);
    }
    if let Err(e) = manager.remove(guild_id).await {
        tracing::warn!("未接続の Call の削除に失敗: {e}");
    }
    None
}

/// join に失敗したときの後始末。songbird が残した Call を取り除く。
async fn cleanup_failed_join(manager: &songbird::Songbird, guild_id: GuildId) {
    if let Err(e) = manager.remove(guild_id).await {
        tracing::warn!("接続失敗後の Call の削除に失敗: {e}");
    }
}

/// bot がギルドの VC に接続していなければ、実行者の VC へ接続する。
async fn ensure_joined(
    ctx: Context<'_>,
    guild_id: GuildId,
) -> Result<Option<Arc<tokio::sync::Mutex<songbird::Call>>>, Error> {
    let Some(manager) = songbird::get(ctx.serenity_context()).await else {
        return Ok(None);
    };
    if let Some(call) = connected_call(&manager, guild_id).await {
        return Ok(Some(call));
    }
    let Some(channel_id) = author_voice_channel(ctx, guild_id) else {
        ctx.send(
            poise::CreateReply::default()
                .content("先にボイスチャンネルへ接続してください。")
                .ephemeral(true),
        )
        .await?;
        return Ok(None);
    };
    match manager.join(guild_id, channel_id).await {
        Ok(call) => {
            // 新規に接続したときは、実行したテキストチャンネルへ知らせる
            let message = serenity::CreateMessage::new()
                .content(format!("🔊 <#{channel_id}> に接続しました"))
                .allowed_mentions(serenity::CreateAllowedMentions::new());
            if let Err(e) = ctx
                .channel_id()
                .send_message(ctx.serenity_context().http.clone(), message)
                .await
            {
                tracing::warn!("参加メッセージの送信に失敗: {e}");
            }
            Ok(Some(call))
        }
        Err(e) => {
            tracing::error!("VC への接続に失敗: {e}");
            cleanup_failed_join(&manager, guild_id).await;
            ctx.send(
                poise::CreateReply::default()
                    .content("ボイスチャンネルへの接続に失敗しました。")
                    .ephemeral(true),
            )
            .await?;
            Ok(None)
        }
    }
}

/// 接続中の Call を返す（未接続なら案内して None）。
async fn current_call(
    ctx: Context<'_>,
    guild_id: GuildId,
) -> Result<Option<Arc<tokio::sync::Mutex<songbird::Call>>>, Error> {
    let manager = songbird::get(ctx.serenity_context()).await;
    match manager.and_then(|m| m.get(guild_id)) {
        Some(call) => Ok(Some(call)),
        None => {
            ctx.send(
                poise::CreateReply::default()
                    .content("bot はボイスチャンネルに接続していません。")
                    .ephemeral(true),
            )
            .await?;
            Ok(None)
        }
    }
}

/// VC に接続する
#[poise::command(slash_command, guild_only)]
pub async fn join(ctx: Context<'_>) -> Result<(), Error> {
    let Some((guild_id, _settings)) = guard(ctx).await? else {
        return Ok(());
    };
    let Some(manager) = songbird::get(ctx.serenity_context()).await else {
        return Ok(());
    };
    let Some(channel_id) = author_voice_channel(ctx, guild_id) else {
        ctx.send(
            poise::CreateReply::default()
                .content("先にボイスチャンネルへ接続してください。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    };
    if connected_call(&manager, guild_id).await.is_some() {
        let current = bot_voice_channel(ctx, guild_id).unwrap_or(channel_id);
        ctx.send(crate::no_ping_reply(format!(
            "🔊 既に <#{current}> に接続しています"
        )))
        .await?;
        return Ok(());
    }
    match manager.join(guild_id, channel_id).await {
        Ok(_) => {
            ctx.send(crate::no_ping_reply(format!(
                "🔊 <#{channel_id}> に接続しました"
            )))
            .await?;
        }
        Err(e) => {
            tracing::error!("VC への接続に失敗: {e}");
            cleanup_failed_join(&manager, guild_id).await;
            ctx.send(
                poise::CreateReply::default()
                    .content("ボイスチャンネルへの接続に失敗しました。")
                    .ephemeral(true),
            )
            .await?;
        }
    }
    Ok(())
}

/// 曲を再生する（YouTube の URL / 検索ワード / 添付ファイル）
#[poise::command(slash_command, guild_only)]
pub async fn play(
    ctx: Context<'_>,
    #[description = "YouTube の URL または検索ワード"] query: Option<String>,
    #[description = "音声ファイルの添付（30MB以内・5分以内）"] file: Option<serenity::Attachment>,
) -> Result<(), Error> {
    let Some((guild_id, settings)) = guard(ctx).await? else {
        return Ok(());
    };
    if query.is_none() && file.is_none() {
        ctx.send(
            poise::CreateReply::default()
                .content("URL / 検索ワード / 添付ファイルのいずれかを指定してください。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    if let Some(attachment) = &file
        && attachment.size as u64 > music::MAX_ATTACHMENT_BYTES
    {
        ctx.send(
            poise::CreateReply::default()
                .content("添付ファイルが大きすぎます（上限 30MB）。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    // URL は YouTube のドメインだけを許可する（yt-dlp の汎用抽出器で
    // 内部ネットワーク等を叩けないようにする SSRF 対策）
    if let Some(query) = &query
        && file.is_none()
        && music::classify_query(query) == QueryKind::Url
        && !music::is_youtube_url(query.trim())
    {
        ctx.send(
            poise::CreateReply::default()
                .content("対応しているのは YouTube の URL だけです。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    // 接続や yt-dlp の解決に時間がかかるため、早めに defer する
    ctx.defer().await?;
    // 上限チェックからキュー投入までを直列化する。同時に /play を押されても
    // チェックと投入の間に割り込めないようにし、上限のすり抜けを防ぐ
    let play_lock = ctx.data().music_state.play_lock(guild_id.get());
    let _play_guard = play_lock.lock().await;
    let Some(call) = ensure_joined(ctx, guild_id).await? else {
        return Ok(());
    };

    // キューの上限（全体・1人あたり）。古いトラック情報はここで掃除する
    {
        let call = call.lock().await;
        let live = call.queue().current_queue();
        ctx.data().music_state.track_info.retain(|(gid, uuid), _| {
            *gid != guild_id.get() || live.iter().any(|h| h.uuid() == *uuid)
        });
        if live.len() >= music::MAX_QUEUE_LEN {
            ctx.send(crate::no_ping_reply(format!(
                "キューが上限（{} 件）に達しています。",
                music::MAX_QUEUE_LEN
            )))
            .await?;
            return Ok(());
        }
        let mine = live
            .iter()
            .filter(|handle| {
                ctx.data()
                    .music_state
                    .track_info
                    .get(&(guild_id.get(), handle.uuid()))
                    .map(|info| info.requester_id)
                    == Some(ctx.author().id.get())
            })
            .count();
        if mine >= music::MAX_PER_USER {
            ctx.send(crate::no_ping_reply(format!(
                "1人あたりのキュー上限（{} 件）に達しています。",
                music::MAX_PER_USER
            )))
            .await?;
            return Ok(());
        }
    }

    let http = ctx.data().http_client.clone();
    let mut fallback_title = "不明なタイトル".to_string();
    let mut probed_duration: Option<std::time::Duration> = None;
    let mut resolved_duration: Option<std::time::Duration> = None;
    let mut resolved_title: Option<String> = None;
    let input: Input = match (&query, &file) {
        (_, Some(attachment)) => {
            fallback_title = attachment.filename.clone();
            // HttpRequest はメタデータを返さないため、長さ制限は
            // バイト列を symphonia で probe して判定する
            let bytes = match http.get(&attachment.url).send().await {
                Ok(resp) => resp.bytes().await.ok(),
                Err(_) => None,
            };
            let Some(bytes) = bytes.filter(|b| b.len() as u64 <= music::MAX_ATTACHMENT_BYTES)
            else {
                ctx.send(crate::no_ping_reply(
                    "添付ファイルを読み込めませんでした。".to_string(),
                ))
                .await?;
                return Ok(());
            };
            probed_duration =
                tokio::task::spawn_blocking(move || music::probe_duration(bytes.to_vec()))
                    .await
                    .ok()
                    .flatten();
            match probed_duration {
                Some(duration) if duration > music::MAX_ATTACHMENT_DURATION => {
                    ctx.send(crate::no_ping_reply(
                        "添付ファイルが長すぎます（上限 5分）。".to_string(),
                    ))
                    .await?;
                    return Ok(());
                }
                Some(_) => {}
                None => {
                    ctx.send(crate::no_ping_reply(
                        "対応していない形式か、長さを確認できないファイルです。".to_string(),
                    ))
                    .await?;
                    return Ok(());
                }
            }
            HttpRequest::new(http, attachment.url.clone()).into()
        }
        (Some(query), None) => {
            // yt-dlp は自前で起動して1回だけ解決する（タイムアウト時は
            // プロセスごと止まる。再生開始時に2回目の解決は走らない）
            let query_arg = match music::classify_query(query) {
                QueryKind::Url => query.trim().to_string(),
                QueryKind::Search => {
                    fallback_title = query.clone();
                    format!("ytsearch1:{}", query.trim())
                }
            };
            let Some(resolved) = music::resolve_youtube(&query_arg).await else {
                ctx.send(crate::no_ping_reply(
                    "音源を解決できませんでした。URL を確認するか、別の検索ワードで試してください。"
                        .to_string(),
                ))
                .await?;
                return Ok(());
            };
            resolved_duration = resolved.duration;
            resolved_title = resolved.title;
            let mut headers = reqwest::header::HeaderMap::new();
            for (name, value) in &resolved.http_headers {
                if let (Ok(name), Ok(value)) = (
                    reqwest::header::HeaderName::from_bytes(name.as_bytes()),
                    reqwest::header::HeaderValue::from_str(value),
                ) {
                    headers.insert(name, value);
                }
            }
            if resolved.is_hls {
                HlsRequest::new_with_headers(http, resolved.stream_url, headers).into()
            } else {
                HttpRequest::new_with_headers(http, resolved.stream_url, headers).into()
            }
        }
        (None, None) => unreachable!(),
    };

    let duration = probed_duration.or(resolved_duration);
    if file.is_none() {
        // 長さが取れない YouTube 動画はライブ配信とみなして弾く
        match duration {
            None => {
                ctx.send(crate::no_ping_reply(
                    "ライブ配信、または長さの分からない動画は再生できません。".to_string(),
                ))
                .await?;
                return Ok(());
            }
            Some(duration) if duration > music::MAX_YOUTUBE_DURATION => {
                ctx.send(crate::no_ping_reply(
                    "長すぎる動画は再生できません（上限 2時間）。".to_string(),
                ))
                .await?;
                return Ok(());
            }
            _ => {}
        }
    }
    let title = resolved_title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or(fallback_title);

    let volume = ctx.data().music_state.volume(guild_id.get(), &settings);
    let handle = {
        let mut call = call.lock().await;
        call.enqueue_input(input).await
    };
    let _ = handle.set_volume(volume);
    // 再生に失敗したら、受け付けたチャンネルへ通知する
    let _ = handle.add_event(
        songbird::Event::Track(songbird::events::TrackEvent::Error),
        music::TrackErrorNotifier {
            http: ctx.serenity_context().http.clone(),
            channel_id: ctx.channel_id(),
            title: title.clone(),
        },
    );
    ctx.data().music_state.track_info.insert(
        (guild_id.get(), handle.uuid()),
        TrackInfo {
            title: title.clone(),
            duration,
            requester_id: ctx.author().id.get(),
        },
    );
    let position = {
        let call = call.lock().await;
        call.queue().len()
    };
    ctx.send(crate::no_ping_reply(format!(
        "🎵 キューに追加しました（{position} 番目）: **{title}**（{}）",
        music::format_duration(duration)
    )))
    .await?;
    Ok(())
}

/// 再生中の曲をスキップする
#[poise::command(slash_command, guild_only)]
pub async fn skip(ctx: Context<'_>) -> Result<(), Error> {
    let Some((guild_id, _settings)) = guard(ctx).await? else {
        return Ok(());
    };
    let Some(call) = current_call(ctx, guild_id).await? else {
        return Ok(());
    };
    let call = call.lock().await;
    match call.queue().current() {
        Some(_) => {
            let _ = call.queue().skip();
            ctx.send(crate::no_ping_reply("⏭ スキップしました")).await?;
        }
        None => {
            ctx.send(
                poise::CreateReply::default()
                    .content("再生中の曲がありません。")
                    .ephemeral(true),
            )
            .await?;
        }
    }
    Ok(())
}

/// 再生を止めてキューを空にする
#[poise::command(slash_command, guild_only)]
pub async fn stop(ctx: Context<'_>) -> Result<(), Error> {
    let Some((guild_id, _settings)) = guard(ctx).await? else {
        return Ok(());
    };
    let Some(call) = current_call(ctx, guild_id).await? else {
        return Ok(());
    };
    {
        let call = call.lock().await;
        call.queue().stop();
    }
    ctx.data().music_state.clear_guild(guild_id.get());
    ctx.send(crate::no_ping_reply("⏹ 停止してキューを空にしました"))
        .await?;
    Ok(())
}

/// VC から退出する
#[poise::command(slash_command, guild_only)]
pub async fn leave(ctx: Context<'_>) -> Result<(), Error> {
    let Some((guild_id, _settings)) = guard(ctx).await? else {
        return Ok(());
    };
    let Some(manager) = songbird::get(ctx.serenity_context()).await else {
        return Ok(());
    };
    if manager.get(guild_id).is_none() {
        ctx.send(
            poise::CreateReply::default()
                .content("bot はボイスチャンネルに接続していません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    let _ = manager.remove(guild_id).await;
    ctx.data().music_state.clear_guild(guild_id.get());
    ctx.send(crate::no_ping_reply("👋 退出しました")).await?;
    Ok(())
}

/// 一時停止する
#[poise::command(slash_command, guild_only)]
pub async fn pause(ctx: Context<'_>) -> Result<(), Error> {
    let Some((guild_id, _settings)) = guard(ctx).await? else {
        return Ok(());
    };
    let Some(call) = current_call(ctx, guild_id).await? else {
        return Ok(());
    };
    let call = call.lock().await;
    let _ = call.queue().pause();
    ctx.send(crate::no_ping_reply("⏸ 一時停止しました")).await?;
    Ok(())
}

/// 再生を再開する
#[poise::command(slash_command, guild_only)]
pub async fn resume(ctx: Context<'_>) -> Result<(), Error> {
    let Some((guild_id, _settings)) = guard(ctx).await? else {
        return Ok(());
    };
    let Some(call) = current_call(ctx, guild_id).await? else {
        return Ok(());
    };
    let call = call.lock().await;
    let _ = call.queue().resume();
    ctx.send(crate::no_ping_reply("▶ 再開しました")).await?;
    Ok(())
}

/// 再生キューを表示する
#[poise::command(slash_command, guild_only)]
pub async fn queue(ctx: Context<'_>) -> Result<(), Error> {
    let Some((guild_id, _settings)) = guard(ctx).await? else {
        return Ok(());
    };
    let Some(call) = current_call(ctx, guild_id).await? else {
        return Ok(());
    };
    let handles = {
        let call = call.lock().await;
        call.queue().current_queue()
    };
    if handles.is_empty() {
        ctx.send(
            poise::CreateReply::default()
                .content("キューは空です。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    let state = &ctx.data().music_state;
    let mut lines = Vec::new();
    for (index, handle) in handles.iter().enumerate().take(11) {
        // DashMap の参照は await を跨いで持たない（シャードのロックを握ったまま
        // 待つことになり、同じシャードへの書き込みがスレッドごと止まる）
        let (title, duration, requester) = state
            .track_info
            .get(&(guild_id.get(), handle.uuid()))
            .map(|info| {
                (
                    info.title.clone(),
                    music::format_duration(info.duration),
                    info.requester_id,
                )
            })
            .unwrap_or_else(|| ("不明なタイトル".to_string(), "--:--".to_string(), 0));
        if index == 0 {
            let position = handle
                .get_info()
                .await
                .map(|state| music::format_duration(Some(state.position)))
                .unwrap_or_else(|_| "0:00".to_string());
            lines.push(format!(
                "▶ **{title}**（{position} / {duration}）— <@{requester}>"
            ));
        } else {
            lines.push(format!(
                "{index}. **{title}**（{duration}）— <@{requester}>"
            ));
        }
    }
    if handles.len() > 11 {
        lines.push(format!("…ほか {} 件", handles.len() - 11));
    }
    let embed = serenity::CreateEmbed::new()
        .title("🎶 再生キュー")
        .description(lines.join("\n"));
    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

/// 再生中の曲を表示する
#[poise::command(slash_command, guild_only)]
pub async fn nowplaying(ctx: Context<'_>) -> Result<(), Error> {
    let Some((guild_id, _settings)) = guard(ctx).await? else {
        return Ok(());
    };
    let Some(call) = current_call(ctx, guild_id).await? else {
        return Ok(());
    };
    let current = {
        let call = call.lock().await;
        call.queue().current()
    };
    let Some(handle) = current else {
        ctx.send(
            poise::CreateReply::default()
                .content("再生中の曲がありません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    };
    // 参照は値を取り出したらすぐ手放す（この後 await するため）
    let (title, duration, requester) = ctx
        .data()
        .music_state
        .track_info
        .get(&(guild_id.get(), handle.uuid()))
        .map(|info| (info.title.clone(), info.duration, info.requester_id))
        .unwrap_or_else(|| ("不明なタイトル".to_string(), None, 0));
    let position = handle
        .get_info()
        .await
        .map(|state| state.position)
        .unwrap_or_default();
    ctx.send(crate::no_ping_reply(format!(
        "🎵 再生中: **{title}**（{} / {}）— <@{requester}>",
        music::format_duration(Some(position)),
        music::format_duration(duration)
    )))
    .await?;
    Ok(())
}

/// 音量を表示・変更する（0〜200%）
#[poise::command(slash_command, guild_only)]
pub async fn volume(
    ctx: Context<'_>,
    #[description = "音量（0〜200、省略時は現在値を表示）"] percent: Option<u32>,
) -> Result<(), Error> {
    let Some((guild_id, settings)) = guard(ctx).await? else {
        return Ok(());
    };
    let state = &ctx.data().music_state;
    let Some(percent) = percent else {
        let current = (state.volume(guild_id.get(), &settings) * 100.0).round() as u32;
        ctx.send(crate::no_ping_reply(format!(
            "🔊 現在の音量は {current}% です"
        )))
        .await?;
        return Ok(());
    };
    let value = music::clamp_volume_percent(percent);
    state.volumes.insert(guild_id.get(), value);
    if let Some(call) = songbird::get(ctx.serenity_context())
        .await
        .and_then(|manager| manager.get(guild_id))
    {
        let call = call.lock().await;
        // 再生中だけでなく、キューに入っている曲すべてへ反映する
        for handle in call.queue().current_queue() {
            let _ = handle.set_volume(value);
        }
    }
    ctx.send(crate::no_ping_reply(format!(
        "🔊 音量を {}% にしました",
        percent.min(200)
    )))
    .await?;
    Ok(())
}

/// 再生中の曲のループを切り替える
#[poise::command(slash_command, guild_only, rename = "loop")]
pub async fn loop_cmd(ctx: Context<'_>) -> Result<(), Error> {
    let Some((guild_id, _settings)) = guard(ctx).await? else {
        return Ok(());
    };
    let Some(call) = current_call(ctx, guild_id).await? else {
        return Ok(());
    };
    let current = {
        let call = call.lock().await;
        call.queue().current()
    };
    let Some(handle) = current else {
        ctx.send(
            poise::CreateReply::default()
                .content("再生中の曲がありません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    };
    let looping = handle
        .get_info()
        .await
        .map(|state| state.loops != LoopState::default())
        .unwrap_or(false);
    if looping {
        let _ = handle.disable_loop();
        ctx.send(crate::no_ping_reply("🔂 ループを無効にしました"))
            .await?;
    } else {
        let _ = handle.enable_loop();
        ctx.send(crate::no_ping_reply("🔂 ループを有効にしました"))
            .await?;
    }
    Ok(())
}

/// キューをシャッフルする（再生中の曲はそのまま）
#[poise::command(slash_command, guild_only)]
pub async fn shuffle(ctx: Context<'_>) -> Result<(), Error> {
    let Some((guild_id, _settings)) = guard(ctx).await? else {
        return Ok(());
    };
    let Some(call) = current_call(ctx, guild_id).await? else {
        return Ok(());
    };
    {
        let call = call.lock().await;
        call.queue().modify_queue(|deque| {
            use rand::seq::SliceRandom;
            let items = deque.make_contiguous();
            if items.len() > 2 {
                items[1..].shuffle(&mut rand::thread_rng());
            }
        });
    }
    ctx.send(crate::no_ping_reply("🔀 キューをシャッフルしました"))
        .await?;
    Ok(())
}
