//! モデレーションのスラッシュコマンド。種類ごとにファイルを分け、
//! 共通の確認処理はここに置く。

use crate::db;
use crate::moderation::ModerationSettings;
use crate::moderation::action;
use crate::{Context, Error};
use poise::serenity_prelude as serenity;
use serenity::{GuildId, UserId};
use std::time::Duration;

/// 設定を読み、機能が無効ならその旨を伝えて None を返す。
async fn enabled_settings(
    ctx: Context<'_>,
) -> Result<Option<(GuildId, ModerationSettings)>, Error> {
    let guild_id = ctx.guild_id().ok_or("ギルド内でのみ使えます")?;
    let settings: ModerationSettings = ctx.data().settings.module(guild_id.get());
    if !settings.enabled {
        ctx.send(crate::ephemeral_reply(
            "モデレーション機能は無効化されています。",
        ))
        .await?;
        return Ok(None);
    }
    Ok(Some((guild_id, settings)))
}

/// 実行者が指定の権限を持つか（インタラクションに含まれる実効権限で判定）。
/// コマンド自体は MODERATE_MEMBERS で使えるため、キック・BAN を伴う処理では
/// 別途これで確認する。
pub(crate) async fn invoker_has(ctx: Context<'_>, permission: serenity::Permissions) -> bool {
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

mod cases;
mod channel;
mod notes;
mod punish;

pub use cases::*;
pub use channel::*;
pub use notes::*;
pub use punish::*;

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
