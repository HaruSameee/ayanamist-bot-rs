use crate::db;
use crate::security;
use crate::{Data, Error};
use poise::serenity_prelude as serenity;
use serenity::{AuditLogEntry, GuildId};

/// 監査ログのアクション番号から Anti-Nuke の種別を返す。
/// 番号は Discord の監査ログイベント種別（22=BAN追加, 20=キック, 10/12=チャンネル作成/削除,
/// 30/32=ロール作成/削除, 50=Webhook作成）。
pub fn classify(action_num: u8) -> Option<&'static str> {
    match action_num {
        22 => Some("ban"),
        20 => Some("kick"),
        10 => Some("channel_create"),
        12 => Some("channel_delete"),
        30 => Some("role_create"),
        32 => Some("role_delete"),
        50 => Some("webhook_create"),
        _ => None,
    }
}

/// 監査ログ1件を評価し、実行者が上限を超えたら Anti-Nuke 処分する。
pub async fn handle_audit_entry(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    entry: &AuditLogEntry,
) -> Result<(), Error> {
    if guild_id != data.config.guild.guild_id {
        return Ok(());
    }
    let settings = security::settings(data);
    if !settings.anti_nuke.enabled {
        return Ok(());
    }
    let Some(kind) = classify(entry.action.num()) else {
        return Ok(());
    };
    let executor = entry.user_id;
    if executor == ctx.cache.current_user().id {
        // bot が実行した操作の監査ログ。bot のコマンド経由の BAN・キックは
        // 呼び出し元のコマンドが実行者の名前で record_action を呼ぶため、ここでは数えない。
        return Ok(());
    }
    record_action(ctx, data, guild_id, executor, kind).await
}

/// Anti-Nuke の回数に1件数え、上限を超えたら実行者を処分してオーナーに知らせる。
///
/// 監査ログ経由（Discord の画面から直接 BAN した等）と、bot のモデレーション
/// コマンド経由（/ban など。監査ログ上の実行者は bot になる）の両方から呼ぶ。
/// 以前はコマンド経由の分が「bot 自身の操作」として数えられず、
/// 乗っ取られたモデレーターが /ban を連打しても Anti-Nuke が働かなかった。
pub async fn record_action(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    executor: serenity::UserId,
    kind: &'static str,
) -> Result<(), Error> {
    if guild_id != data.config.guild.guild_id {
        return Ok(());
    }
    let settings = security::settings(data);
    if !settings.anti_nuke.enabled {
        return Ok(());
    }
    if executor == ctx.cache.current_user().id {
        return Ok(()); // bot 自身の自動処分は対象外
    }
    if security::is_owner(ctx, guild_id, executor) {
        return Ok(());
    }
    // 免除はオーナーが明示した信頼リストだけ。スタッフロールは対象外にしない
    // （乗っ取られたスタッフが最もありがちな攻撃経路のため）。
    if let Ok(member) = guild_id.member(ctx, executor).await
        && security::is_nuke_trusted(&settings, &member)
    {
        return Ok(());
    }
    let Some(limit) = settings.anti_nuke.limit_for(kind) else {
        return Ok(());
    };

    let now = db::now_unix();
    let key = (guild_id.get(), executor.get(), kind.to_string());
    let (count_minute, count_hour) = {
        let mut window = data
            .security_state
            .nuke_windows
            .entry(key.clone())
            .or_default();
        window.push_back(now);
        while window.front().is_some_and(|t| *t <= now - 3600) {
            window.pop_front();
        }
        let count_hour = window.len() as i64;
        let count_minute = window.iter().filter(|t| **t > now - 60).count() as i64;
        (count_minute, count_hour)
    };

    if count_minute <= limit.per_minute && count_hour <= limit.per_hour {
        return Ok(());
    }

    // 再発火を防ぐためウィンドウを消してから処分する
    data.security_state.nuke_windows.remove(&key);
    let reason = format!(
        "Anti-Nuke: {kind} の上限超過（1分 {count_minute} 件 / 上限 {}、1時間 {count_hour} 件 / 上限 {}）",
        limit.per_minute, limit.per_hour
    );
    tracing::warn!("Anti-Nuke 発動: executor {} — {}", executor.get(), reason);
    // 処分を試みる。失敗してもオーナーへの通知は必ず行う（ここで ? で
    // 抜けると、最も知らせるべき失敗ケースで通知が飛ばなくなる）。
    let mut outcome = "対象メンバーの取得に失敗したため、処分できませんでした".to_string();
    if settings.anti_nuke.action == security::ModAction::None {
        outcome = "処分は「なし」に設定されているため、通知のみです".to_string();
    } else if let Ok(member) = guild_id.member(ctx, executor).await {
        match security::apply_action(
            ctx,
            data,
            guild_id,
            &member,
            settings.anti_nuke.action,
            "anti_nuke",
            &reason,
            settings.join_gate.timeout_secs,
        )
        .await
        {
            Ok(_) => outcome = "処分を実行しました".to_string(),
            Err(e) => {
                tracing::error!("Anti-Nuke の処分に失敗: {e}");
                outcome = format!("処分に失敗しました: {e}");
            }
        }
    }

    // ギルドオーナーへ DM 通知
    let owner_id = ctx.cache.guild(guild_id).map(|guild| guild.owner_id);
    if let Some(owner_id) = owner_id
        && let Ok(owner) = owner_id.to_user(ctx).await
        && let Ok(channel) = owner.create_dm_channel(ctx).await
        && let Err(e) = channel
            .say(
                ctx,
                format!(
                    "🛡 Anti-Nuke が発動しました。\n実行者: <@{}>\n{reason}\n結果: {outcome}",
                    executor.get()
                ),
            )
            .await
    {
        tracing::warn!("オーナーへの Anti-Nuke 通知に失敗: {e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_known_actions() {
        assert_eq!(classify(22), Some("ban"));
        assert_eq!(classify(20), Some("kick"));
        assert_eq!(classify(10), Some("channel_create"));
        assert_eq!(classify(12), Some("channel_delete"));
        assert_eq!(classify(30), Some("role_create"));
        assert_eq!(classify(32), Some("role_delete"));
        assert_eq!(classify(50), Some("webhook_create"));
        assert_eq!(classify(24), None);
        assert_eq!(classify(1), None);
    }
}
