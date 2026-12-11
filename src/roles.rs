//! ロールの階層・権限チェック。
//!
//! 報酬ロール設定やモデレーション実行時に、実行者より上位のロールや
//! 危険な権限を持つロールを扱わせないための共通ガード。
//! MODERATE_MEMBERS だけを持つメンバーが bot の権限を使って
//! 管理者ロールを手に入れる、といった権限昇格を防ぐ。

use crate::Context;
use poise::serenity_prelude as serenity;
use serenity::{GuildId, Member, Permissions, Role, RoleId, UserId};
use std::collections::HashMap;

/// 報酬ロールに設定させない危険な権限。
pub fn dangerous_permissions() -> Permissions {
    Permissions::ADMINISTRATOR
        | Permissions::MANAGE_GUILD
        | Permissions::MANAGE_ROLES
        | Permissions::MANAGE_CHANNELS
        | Permissions::MANAGE_WEBHOOKS
        | Permissions::BAN_MEMBERS
        | Permissions::KICK_MEMBERS
        | Permissions::MODERATE_MEMBERS
        | Permissions::MANAGE_EVENTS
        | Permissions::MENTION_EVERYONE
}

/// ロールが危険な権限を含むか。
pub fn is_dangerous_role(role: &Role) -> bool {
    role.permissions.intersects(dangerous_permissions())
}

/// メンバーの最上位ロールの position。ロールが無ければ 0（@everyone）。
pub fn top_role_position(roles: &HashMap<RoleId, Role>, member: &Member) -> u16 {
    member
        .roles
        .iter()
        .filter_map(|id| roles.get(id))
        .map(|role| role.position)
        .max()
        .unwrap_or(0)
}

struct GuildRoles {
    owner_id: UserId,
    roles: HashMap<RoleId, Role>,
}

/// ギルドのオーナーとロール一覧（キャッシュ優先、無ければ REST）。
async fn guild_roles(ctx: Context<'_>, guild_id: GuildId) -> Result<GuildRoles, String> {
    if let Some(guild) = ctx.guild() {
        return Ok(GuildRoles {
            owner_id: guild.owner_id,
            roles: guild.roles.clone(),
        });
    }
    let partial = guild_id
        .to_partial_guild(ctx.http())
        .await
        .map_err(|e| format!("ギルド情報の取得に失敗しました: {e}"))?;
    Ok(GuildRoles {
        owner_id: partial.owner_id,
        roles: partial.roles,
    })
}

async fn fetch_member(
    ctx: Context<'_>,
    guild_id: GuildId,
    user_id: UserId,
) -> Result<Member, String> {
    guild_id
        .member(ctx.http(), user_id)
        .await
        .map_err(|e| format!("メンバー情報の取得に失敗しました: {e}"))
}

/// 報酬ロール（レベルロール・招待ランク）への設定可否を検証する。
///
/// - 危険な権限を持つロールは不可（オーナーを除く）
/// - 実行者の最上位ロールより下のロールだけ可（オーナーを除く）
/// - bot の最上位ロールより下でないと、付与時に Discord に拒否される
pub async fn check_reward_role(
    ctx: Context<'_>,
    guild_id: GuildId,
    role: &Role,
) -> Result<(), String> {
    let view = guild_roles(ctx, guild_id).await?;
    let author_id = ctx.author().id;
    if view.owner_id != author_id {
        if is_dangerous_role(role) {
            return Err(
                "危険な権限（管理者・ロールの管理・BAN など）を持つロールは報酬に設定できません"
                    .to_string(),
            );
        }
        let author = fetch_member(ctx, guild_id, author_id).await?;
        if role.position >= top_role_position(&view.roles, &author) {
            return Err("自分の最上位ロール以上のロールは報酬に設定できません".to_string());
        }
    }
    let bot_id = ctx.serenity_context().cache.current_user().id;
    if let Ok(bot_member) = guild_id.member(ctx.http(), bot_id).await
        && role.position >= top_role_position(&view.roles, &bot_member)
    {
        return Err("bot の最上位ロール以上のロールは付与できないため設定できません".to_string());
    }
    Ok(())
}

/// 階層チェックをして、違反なら理由を実行者にだけ返信する。続けてよければ true。
pub async fn guard_target(
    ctx: Context<'_>,
    guild_id: GuildId,
    target_id: UserId,
) -> Result<bool, crate::Error> {
    match check_target_hierarchy(ctx, guild_id, target_id).await {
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

/// 復元するロールの階層チェック（隔離解除など）。
///
/// 対象メンバーの「今の」ロールで階層を比べるだけでは、隔離中で隔離ロール
/// しか持っていない相手に対して、実行者より上のロールまで復元できてしまう。
/// 復元予定のロールが実行者の最上位ロールより下にあることを確認する
/// （オーナーは除く）。
pub async fn check_restorable_roles(
    ctx: Context<'_>,
    guild_id: GuildId,
    role_ids: &[RoleId],
) -> Result<(), String> {
    let view = guild_roles(ctx, guild_id).await?;
    let author_id = ctx.author().id;
    if view.owner_id == author_id {
        return Ok(());
    }
    let highest = role_ids
        .iter()
        .filter_map(|id| view.roles.get(id))
        .map(|role| role.position)
        .max()
        .unwrap_or(0);
    let author = fetch_member(ctx, guild_id, author_id).await?;
    if highest >= top_role_position(&view.roles, &author) {
        return Err(
            "復元されるロールに自分の最上位ロール以上のものが含まれるため、解除できません（オーナーに依頼してください）"
                .to_string(),
        );
    }
    Ok(())
}

/// モデレーション対象の階層チェック。
///
/// - 自分自身・ギルドオーナーは対象にできない
/// - 実行者と同等以上の役職のメンバーは対象にできない（オーナーを除く）
/// - bot の役職より上のメンバーは Discord 側で処分できない
pub async fn check_target_hierarchy(
    ctx: Context<'_>,
    guild_id: GuildId,
    target_id: UserId,
) -> Result<(), String> {
    if target_id == ctx.author().id {
        return Err("自分自身には使えません".to_string());
    }
    let view = guild_roles(ctx, guild_id).await?;
    if view.owner_id == target_id {
        return Err("サーバーオーナーには使えません".to_string());
    }
    // 対象メンバーの取得。404（ギルドメンバーでない）のときだけ階層比較を
    // 飛ばす。退出者や未参加者には比較する役職がないためで、自分・オーナーの
    // 除外は上の段で済ませてある。それ以外の取得失敗は安全側に倒して弾く。
    let target = match guild_id.member(ctx.http(), target_id).await {
        Ok(member) => member,
        Err(e) if is_not_found(&e) => return Ok(()),
        Err(e) => return Err(format!("メンバー情報の取得に失敗しました: {e}")),
    };
    if view.owner_id != ctx.author().id {
        let author = fetch_member(ctx, guild_id, ctx.author().id).await?;
        if top_role_position(&view.roles, &target) >= top_role_position(&view.roles, &author) {
            return Err("自分と同等以上の役職のメンバーには使えません".to_string());
        }
    }
    let bot_id = ctx.serenity_context().cache.current_user().id;
    if let Ok(bot_member) = guild_id.member(ctx.http(), bot_id).await
        && top_role_position(&view.roles, &target) >= top_role_position(&view.roles, &bot_member)
    {
        return Err("bot の役職より上のメンバーには使えません".to_string());
    }
    Ok(())
}

/// Discord API の 404（対象が存在しない）かどうか。
pub(crate) fn is_not_found(error: &serenity::Error) -> bool {
    matches!(
        error,
        serenity::Error::Http(http)
            if http.status_code().map(|code| code.as_u16()) == Some(404)
    )
}

/// 付与してよいロールだけに絞る（付与時の再検証）。
/// 設定時に検証していても、修正前に保存された DB の行や、後から権限が
/// 変わったロールが残っている可能性があるため、実際に付与する直前にも
/// 「危険な権限を持たない」「bot の最上位ロールより下」を確認する。
pub async fn filter_grantable_roles(
    ctx: &serenity::Context,
    guild_id: GuildId,
    candidates: &[serenity::RoleId],
) -> Vec<serenity::RoleId> {
    // CacheRef は Send ではなく Drop を持つため、await の前に落とす
    let cached_roles = { ctx.cache.guild(guild_id).map(|guild| guild.roles.clone()) };
    let roles: HashMap<RoleId, Role> = match cached_roles {
        Some(roles) => roles,
        None => match guild_id.roles(&ctx.http).await {
            Ok(map) => map,
            Err(e) => {
                tracing::warn!("ロール一覧の取得に失敗したため付与を中止します: {e}");
                return Vec::new();
            }
        },
    };
    let bot_id = ctx.cache.current_user().id;
    let bot_top = match guild_id.member(&ctx.http, bot_id).await {
        Ok(bot_member) => top_role_position(&roles, &bot_member),
        Err(_) => u16::MAX,
    };
    candidates
        .iter()
        .copied()
        .filter(|role_id| match roles.get(role_id) {
            Some(role) => !is_dangerous_role(role) && role.position < bot_top,
            None => false,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dangerous_permissions_cover_admin_paths() {
        let perms = dangerous_permissions();
        assert!(perms.contains(Permissions::ADMINISTRATOR));
        assert!(perms.contains(Permissions::MANAGE_ROLES));
        assert!(perms.contains(Permissions::BAN_MEMBERS));
        assert!(!perms.contains(Permissions::SEND_MESSAGES));
        assert!(!perms.contains(Permissions::CONNECT));
    }
}
