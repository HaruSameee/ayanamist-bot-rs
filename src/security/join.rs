use crate::db;
use crate::security::{self, ModAction};
use crate::{Data, Error};
use poise::serenity_prelude as serenity;
use serenity::Member;

/// 参加イベント: レイド検知 → 参加ロックダウン → Join Gate の順に評価する。
pub async fn handle_member_add(
    ctx: &serenity::Context,
    data: &Data,
    member: &Member,
) -> Result<(), Error> {
    if member.guild_id != data.config.guild.guild_id {
        return Ok(());
    }
    let settings = security::settings(data);
    let guild_id = member.guild_id;
    let now = db::now_unix();

    // レイド検知: ウィンドウ内の参加数を数え、しきい値でレイドモードに入る
    let raid = &settings.join_raid;
    let mut raid_active = data
        .security_state
        .raid_until
        .get(&guild_id.get())
        .is_some_and(|until| *until > now);
    if raid.enabled {
        let mut joins = data
            .security_state
            .joins
            .entry(guild_id.get())
            .or_default();
        joins.push_back(now);
        while joins.front().is_some_and(|t| *t <= now - raid.window_secs) {
            joins.pop_front();
        }
        if joins.len() >= raid.join_threshold {
            drop(joins);
            data.security_state
                .raid_until
                .insert(guild_id.get(), now + raid.duration_secs);
            if !raid_active {
                tracing::warn!("レイドモード開始（{} 秒）", raid.duration_secs);
                if let Some(channel_id) = security::log_channel_id(data) {
                    serenity::ChannelId::new(channel_id)
                        .say(
                            ctx,
                            format!(
                                "🛡 レイドモードを開始しました（{} 分間、参加者へ {} を適用）",
                                raid.duration_secs / 60,
                                raid.action.label()
                            ),
                        )
                        .await
                        .map_err(|e| tracing::warn!("セキュリティログの投稿に失敗: {e}"))
                        .ok();
                }
            }
            raid_active = true;
        }
    }
    if raid_active && raid.action != ModAction::None {
        security::apply_action(
            ctx,
            data,
            guild_id,
            member,
            raid.action,
            "raid_action",
            "レイドモード中の参加",
            settings.join_gate.timeout_secs,
        )
        .await?;
        return Ok(());
    }

    // 参加ロックダウン
    if settings.join_lockdown != ModAction::None {
        security::apply_action(
            ctx,
            data,
            guild_id,
            member,
            settings.join_lockdown,
            "join_lockdown",
            "参加ロックダウン中",
            settings.join_gate.timeout_secs,
        )
        .await?;
        return Ok(());
    }

    // Join Gate
    let gate = &settings.join_gate;
    if !gate.enabled {
        return Ok(());
    }
    let user = &member.user;
    let verdict: Option<(ModAction, &str)> = if user.bot && gate.bot_action != ModAction::None {
        Some((gate.bot_action, "Botアカウントの追加"))
    } else if gate.min_account_age_days > 0
        && gate.young_account_action != ModAction::None
        && now - user.created_at().timestamp() < gate.min_account_age_days * 24 * 60 * 60
    {
        Some((gate.young_account_action, "作成直後のアカウント"))
    } else if user.avatar.is_none() && gate.no_avatar_action != ModAction::None {
        Some((gate.no_avatar_action, "アバター未設定"))
    } else if gate.username_word_action != ModAction::None
        && gate
            .username_wordlist
            .iter()
            .any(|word| {
                !word.is_empty()
                    && user
                        .name
                        .to_ascii_lowercase()
                        .contains(&word.to_ascii_lowercase())
            })
    {
        Some((gate.username_word_action, "ユーザー名に禁止単語"))
    } else {
        None
    };

    if let Some((action, reason)) = verdict {
        security::apply_action(
            ctx,
            data,
            guild_id,
            member,
            action,
            "join_gate",
            reason,
            gate.timeout_secs,
        )
        .await?;
    }
    Ok(())
}
