use crate::db;
use crate::moderation::action;
use crate::moderation::{MODULE, ModerationSettings};
use crate::{Context, Error};
use poise::serenity_prelude as serenity;
use serenity::{GuildId, UserId};
use std::time::Duration;

/// 設定を読み、機能が無効ならその旨を伝えて None を返す。
async fn enabled_settings(
    ctx: Context<'_>,
) -> Result<Option<(GuildId, ModerationSettings)>, Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let settings: ModerationSettings = ctx.data().settings.get_or_default(guild_id.get(), MODULE);
    if !settings.enabled {
        ctx.send(
            poise::CreateReply::default()
                .content("モデレーション機能は無効化されています。")
                .ephemeral(true),
        )
        .await?;
        return Ok(None);
    }
    Ok(Some((guild_id, settings)))
}

/// 実行者が指定の権限を持つか（インタラクションに含まれる実効権限で判定）。
/// コマンド自体は MODERATE_MEMBERS で使えるため、キック・BAN を伴う処理では
/// 別途これで確認する。
async fn invoker_has(ctx: Context<'_>, permission: serenity::Permissions) -> bool {
    ctx.author_member()
        .await
        .and_then(|member| member.permissions)
        .is_some_and(|perms| perms.administrator() || perms.contains(permission))
}

/// bot のコマンドで行った BAN・キックを Anti-Nuke に数える。
/// 監査ログ上の実行者は bot になるため、ここで実行者の名前で記録する。
async fn record_for_anti_nuke(ctx: Context<'_>, guild_id: GuildId, kind: &'static str) {
    if let Err(e) = crate::security::nuke::record_action(
        ctx.serenity_context(),
        ctx.data(),
        guild_id,
        ctx.author().id,
        kind,
    )
    .await
    {
        tracing::error!("Anti-Nuke の記録に失敗: {e}");
    }
}

/// ID 文字列を Discord の ID として読む。0 は不正（serenity の ID 型がパニックする）。
fn parse_snowflake(text: &str) -> Option<u64> {
    text.trim().parse::<u64>().ok().filter(|id| *id != 0)
}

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

/// 階層チェック。違反なら理由を返信して false を返す。
async fn check_hierarchy(
    ctx: Context<'_>,
    guild_id: GuildId,
    target_id: serenity::UserId,
) -> Result<bool, Error> {
    match crate::roles::check_target_hierarchy(ctx, guild_id, target_id).await {
        Ok(()) => Ok(true),
        Err(message) => {
            ctx.send(
                poise::CreateReply::default()
                    .content(message)
                    .ephemeral(true),
            )
            .await?;
            Ok(false)
        }
    }
}

/// 警告する（ポイントが貯まると自動処分）
#[poise::command(slash_command, guild_only)]
pub async fn warn(
    ctx: Context<'_>,
    #[description = "対象メンバー"] user: serenity::Member,
    #[description = "付与ポイント（省略時は設定のデフォルト）"] points: Option<i64>,
    #[description = "理由"] reason: Option<String>,
) -> Result<(), Error> {
    let Some((guild_id, settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    if !check_hierarchy(ctx, guild_id, user.user.id).await? {
        return Ok(());
    }
    let data = ctx.data();
    let http = &ctx.serenity_context().http;
    let user_id = user.user.id;
    let points = points.unwrap_or(settings.default_warn_points).clamp(1, 100);

    let case = action::record_case(
        data,
        guild_id,
        user_id,
        ctx.author().id.get(),
        "warn",
        reason.as_deref(),
        points,
    )
    .await?;
    action::post_case_log(http, &settings, &case).await;
    action::dm_notify(
        http,
        &settings,
        user_id,
        &format!(
            "警告を受けました（ケース #{}、+{}pt）。理由: {}",
            case.id,
            points,
            reason.as_deref().unwrap_or("（理由なし）")
        ),
    )
    .await;

    let total = db::sum_warn_points(&data.db, guild_id.get() as i64, user_id.get() as i64).await?;
    let mut reply = format!(
        "ケース #{}: <@{}> に警告（+{}pt、累計 {}pt）",
        case.id,
        user_id.get(),
        points,
        total
    );

    // ポイント到達時の自動処分（閾値を新たに超えたときだけ発動する。
    // 超えている間の警告で毎回処分し直さない）
    let prev_total = total - points;
    if let Some(warn_action) = settings
        .warn_action_for(total)
        .filter(|action| action.points > prev_total)
    {
        let auto_reason = format!("警告ポイント到達（累計 {total}pt）");
        // 自動処分のキック・BAN は実行者自身にその権限がある場合だけ行う。
        // 以前は MODERATE_MEMBERS だけのモデレーターでも、ポイントを積めば
        // bot の権限でキック・BAN できてしまっていた。
        let required = match warn_action.action.as_str() {
            "kick" => Some((serenity::Permissions::KICK_MEMBERS, "kick")),
            "ban" => Some((serenity::Permissions::BAN_MEMBERS, "ban")),
            _ => None,
        };
        let permitted = match required {
            Some((permission, _)) => invoker_has(ctx, permission).await,
            None => true,
        };
        let applied = if !permitted {
            Err::<(), Error>("実行者に必要な権限が無いため行いませんでした".into())
        } else {
            match warn_action.action.as_str() {
                "timeout" => {
                    action::timeout_member(
                        http,
                        guild_id,
                        user_id,
                        Duration::from_secs(warn_action.duration_secs.unwrap_or(600).max(1) as u64),
                    )
                    .await
                }
                "kick" => action::kick_member(http, guild_id, user_id, Some(&auto_reason)).await,
                "ban" => action::ban_user(http, guild_id, user_id, 0, Some(&auto_reason)).await,
                _ => Ok(()),
            }
        };
        match applied {
            Ok(()) => {
                if let Some((_, kind)) = required {
                    record_for_anti_nuke(ctx, guild_id, kind).await;
                }
                let auto_case = action::record_case(
                    data,
                    guild_id,
                    user_id,
                    action::BOT_MODERATOR_ID,
                    &warn_action.action,
                    Some(&auto_reason),
                    0,
                )
                .await?;
                action::post_case_log(http, &settings, &auto_case).await;
                reply.push_str(&format!(
                    "\n自動処分: {} を実行しました（ケース #{}）",
                    warn_action.action, auto_case.id
                ));
            }
            Err(e) => {
                reply.push_str(&format!(
                    "\n自動処分 {} に失敗しました: {e}",
                    warn_action.action
                ));
            }
        }
    }

    ctx.send(crate::no_ping_reply(reply)).await?;
    Ok(())
}

/// タイムアウトする
#[poise::command(slash_command, guild_only)]
pub async fn timeout(
    ctx: Context<'_>,
    #[description = "対象メンバー"] user: serenity::Member,
    #[description = "長さ（分、最大40320）"] minutes: u64,
    #[description = "理由"] reason: Option<String>,
) -> Result<(), Error> {
    let Some((guild_id, settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    if !check_hierarchy(ctx, guild_id, user.user.id).await? {
        return Ok(());
    }
    let minutes = minutes.clamp(1, 40_320);
    let http = &ctx.serenity_context().http;
    action::timeout_member(
        http,
        guild_id,
        user.user.id,
        Duration::from_secs(minutes * 60),
    )
    .await?;
    let case = action::record_case(
        ctx.data(),
        guild_id,
        user.user.id,
        ctx.author().id.get(),
        "timeout",
        reason.as_deref(),
        0,
    )
    .await?;
    action::post_case_log(http, &settings, &case).await;
    action::dm_notify(
        http,
        &settings,
        user.user.id,
        &format!(
            "タイムアウトされました（{minutes}分）。理由: {}",
            reason.as_deref().unwrap_or("（理由なし）")
        ),
    )
    .await;
    ctx.send(crate::no_ping_reply(format!(
        "ケース #{}: <@{}> を {}分タイムアウトしました",
        case.id,
        user.user.id.get(),
        minutes
    )))
    .await?;
    Ok(())
}

/// タイムアウトを解除する
#[poise::command(slash_command, guild_only)]
pub async fn untimeout(
    ctx: Context<'_>,
    #[description = "対象メンバー"] user: serenity::Member,
    #[description = "理由"] reason: Option<String>,
) -> Result<(), Error> {
    let Some((guild_id, settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    if !check_hierarchy(ctx, guild_id, user.user.id).await? {
        return Ok(());
    }
    let http = &ctx.serenity_context().http;
    action::untimeout_member(http, guild_id, user.user.id).await?;
    let case = action::record_case(
        ctx.data(),
        guild_id,
        user.user.id,
        ctx.author().id.get(),
        "untimeout",
        reason.as_deref(),
        0,
    )
    .await?;
    action::post_case_log(http, &settings, &case).await;
    ctx.send(crate::no_ping_reply(format!(
        "ケース #{}: <@{}> のタイムアウトを解除しました",
        case.id,
        user.user.id.get()
    )))
    .await?;
    Ok(())
}

/// キックする
#[poise::command(slash_command, guild_only)]
pub async fn kick(
    ctx: Context<'_>,
    #[description = "対象メンバー"] user: serenity::Member,
    #[description = "理由"] reason: Option<String>,
) -> Result<(), Error> {
    let Some((guild_id, settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    if !check_hierarchy(ctx, guild_id, user.user.id).await? {
        return Ok(());
    }
    let http = &ctx.serenity_context().http;
    action::dm_notify(
        http,
        &settings,
        user.user.id,
        &format!(
            "キックされました。理由: {}",
            reason.as_deref().unwrap_or("（理由なし）")
        ),
    )
    .await;
    action::kick_member(http, guild_id, user.user.id, reason.as_deref()).await?;
    record_for_anti_nuke(ctx, guild_id, "kick").await;
    let case = action::record_case(
        ctx.data(),
        guild_id,
        user.user.id,
        ctx.author().id.get(),
        "kick",
        reason.as_deref(),
        0,
    )
    .await?;
    action::post_case_log(http, &settings, &case).await;
    ctx.send(crate::no_ping_reply(format!(
        "ケース #{}: <@{}> をキックしました",
        case.id,
        user.user.id.get()
    )))
    .await?;
    Ok(())
}

/// BANする
#[poise::command(slash_command, guild_only)]
pub async fn ban(
    ctx: Context<'_>,
    #[description = "対象ユーザー"] user: serenity::User,
    #[description = "理由"] reason: Option<String>,
    #[description = "削除するメッセージの日数（0〜7）"] delete_days: Option<u8>,
) -> Result<(), Error> {
    let Some((guild_id, settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    // 階層チェック（退出者などメンバーでない相手は roles 側で比較を飛ばす）
    if !check_hierarchy(ctx, guild_id, user.id).await? {
        return Ok(());
    }
    let http = &ctx.serenity_context().http;
    action::dm_notify(
        http,
        &settings,
        user.id,
        &format!(
            "BANされました。理由: {}",
            reason.as_deref().unwrap_or("（理由なし）")
        ),
    )
    .await;
    action::ban_user(
        http,
        guild_id,
        user.id,
        delete_days.unwrap_or(0).min(7),
        reason.as_deref(),
    )
    .await?;
    record_for_anti_nuke(ctx, guild_id, "ban").await;
    let case = action::record_case(
        ctx.data(),
        guild_id,
        user.id,
        ctx.author().id.get(),
        "ban",
        reason.as_deref(),
        0,
    )
    .await?;
    action::post_case_log(http, &settings, &case).await;
    ctx.send(crate::no_ping_reply(format!(
        "ケース #{}: <@{}> をBANしました",
        case.id,
        user.id.get()
    )))
    .await?;
    Ok(())
}

/// ソフトBANする（BANして即解除し、メッセージを削除する）
#[poise::command(slash_command, guild_only)]
pub async fn softban(
    ctx: Context<'_>,
    #[description = "対象メンバー"] user: serenity::Member,
    #[description = "理由"] reason: Option<String>,
) -> Result<(), Error> {
    let Some((guild_id, settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    if !check_hierarchy(ctx, guild_id, user.user.id).await? {
        return Ok(());
    }
    let http = &ctx.serenity_context().http;
    action::ban_user(http, guild_id, user.user.id, 1, reason.as_deref()).await?;
    record_for_anti_nuke(ctx, guild_id, "ban").await;
    // BAN 解除に失敗すると相手は BAN されたままになる。以前は ? で抜けて
    // ケースも残らず、BAN 状態になったことが記録上どこにも出なかった。
    let unbanned = action::unban_user(http, guild_id, user.user.id).await;
    if let Err(e) = &unbanned {
        tracing::error!("ソフトBANの解除に失敗: {e}");
    }
    let case = action::record_case(
        ctx.data(),
        guild_id,
        user.user.id,
        ctx.author().id.get(),
        if unbanned.is_ok() { "softban" } else { "ban" },
        reason.as_deref(),
        0,
    )
    .await?;
    action::post_case_log(http, &settings, &case).await;
    let message = if unbanned.is_ok() {
        format!(
            "ケース #{}: <@{}> をソフトBANしました",
            case.id,
            user.user.id.get()
        )
    } else {
        format!(
            "ケース #{}: <@{}> をBANしましたが、解除に失敗したため BAN のままです。必要なら /unban してください",
            case.id,
            user.user.id.get()
        )
    };
    ctx.send(crate::no_ping_reply(message)).await?;
    Ok(())
}

/// サーバー未参加のユーザーをIDでBANする
#[poise::command(slash_command, guild_only)]
pub async fn hackban(
    ctx: Context<'_>,
    #[description = "対象ユーザーID"] user_id: String,
    #[description = "理由"] reason: Option<String>,
) -> Result<(), Error> {
    let Some((guild_id, settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    let Some(user_id) = parse_snowflake(&user_id) else {
        ctx.send(
            poise::CreateReply::default()
                .content("ユーザーIDの形式が正しくありません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    };
    // ID 指定でも、対象が現メンバーなら階層チェックを行う
    // （下位のモデレーターが上位者を ID 指定で BAN できてしまうため）
    if !check_hierarchy(ctx, guild_id, UserId::new(user_id)).await? {
        return Ok(());
    }
    let http = &ctx.serenity_context().http;
    action::ban_user(http, guild_id, UserId::new(user_id), 0, reason.as_deref()).await?;
    record_for_anti_nuke(ctx, guild_id, "ban").await;
    let case = action::record_case(
        ctx.data(),
        guild_id,
        UserId::new(user_id),
        ctx.author().id.get(),
        "ban",
        reason.as_deref(),
        0,
    )
    .await?;
    action::post_case_log(http, &settings, &case).await;
    ctx.send(crate::no_ping_reply(format!(
        "ケース #{}: <@{}> をID指定でBANしました",
        case.id, user_id
    )))
    .await?;
    Ok(())
}

/// BANを解除する
#[poise::command(slash_command, guild_only)]
pub async fn unban(
    ctx: Context<'_>,
    #[description = "対象ユーザーID"] user_id: String,
    #[description = "理由"] reason: Option<String>,
) -> Result<(), Error> {
    let Some((guild_id, settings)) = enabled_settings(ctx).await? else {
        return Ok(());
    };
    let Some(user_id) = parse_snowflake(&user_id) else {
        ctx.send(
            poise::CreateReply::default()
                .content("ユーザーIDの形式が正しくありません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    };
    let http = &ctx.serenity_context().http;
    action::unban_user(http, guild_id, UserId::new(user_id)).await?;
    let case = action::record_case(
        ctx.data(),
        guild_id,
        UserId::new(user_id),
        ctx.author().id.get(),
        "unban",
        reason.as_deref(),
        0,
    )
    .await?;
    action::post_case_log(http, &settings, &case).await;
    ctx.send(crate::no_ping_reply(format!(
        "ケース #{}: <@{}> のBANを解除しました",
        case.id, user_id
    )))
    .await?;
    Ok(())
}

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
    ctx.send(poise::CreateReply::default().content(reply).ephemeral(true))
        .await?;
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
        ctx.send(
            poise::CreateReply::default()
                .content("該当するケースはありません。")
                .ephemeral(true),
        )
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
        ctx.send(
            poise::CreateReply::default()
                .content("ケースが見つかりません。")
                .ephemeral(true),
        )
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
        ctx.send(
            poise::CreateReply::default()
                .content("ケースが見つかりません。")
                .ephemeral(true),
        )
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
        ctx.send(
            poise::CreateReply::default()
                .content("ケースが見つかりません。")
                .ephemeral(true),
        )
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
    ctx.send(
        poise::CreateReply::default()
            .content(format!("メモ #{id} を追加しました"))
            .ephemeral(true),
    )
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
        ctx.send(
            poise::CreateReply::default()
                .content("メモはありません。")
                .ephemeral(true),
        )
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
        ctx.send(
            poise::CreateReply::default()
                .content(format!("メモ #{id} を削除しました"))
                .ephemeral(true),
        )
        .await?;
    } else {
        ctx.send(
            poise::CreateReply::default()
                .content("メモが見つかりません。")
                .ephemeral(true),
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snowflake_rejects_zero_and_garbage() {
        assert_eq!(parse_snowflake("123"), Some(123));
        assert_eq!(parse_snowflake(" 456 "), Some(456));
        assert_eq!(parse_snowflake("0"), None);
        assert_eq!(parse_snowflake("abc"), None);
        assert_eq!(parse_snowflake("-1"), None);
    }
}
