//! Discord のイベントを各機能のハンドラへ振り分ける。

use crate::{Data, Error, greeter, invites, levels, music, proxy, security, verify};
use poise::serenity_prelude as serenity;
use serenity::FullEvent;

/// イベントハンドラのエラーを記録だけして握りつぶす。
/// `?` で伝播させると、同じイベントの後続ハンドラが実行されなくなるため。
fn log_handler_error(name: &str, result: Result<(), Error>) {
    if let Err(e) = result {
        tracing::error!("{name} ハンドラでエラー: {e}");
    }
}

/// イベント1件を処理する。ハンドラ同士はエラーを伝播させない: 1つの失敗で
/// 後続（特にセキュリティ系）が飛ぶのを防ぐ。セキュリティ系を先に実行する。
pub async fn dispatch(ctx: &serenity::Context, event: &FullEvent, data: &Data) {
    match event {
        FullEvent::Message { new_message } => {
            log_handler_error(
                "heat",
                security::heat::handle_message(ctx, data, new_message).await,
            );
            log_handler_error(
                "levels",
                levels::handler::handle_message(ctx, data, new_message).await,
            );
        }
        FullEvent::VoiceStateUpdate { new, .. } => {
            log_handler_error(
                "music",
                music::handler::handle_voice_state_update(ctx, data, new).await,
            );
        }
        FullEvent::GuildMemberAddition { new_member } => {
            log_handler_error(
                "join",
                security::join::handle_member_add(ctx, data, new_member).await,
            );
            log_handler_error(
                "invites",
                invites::handler::handle_member_add(ctx, data, new_member).await,
            );
            log_handler_error(
                "greeter",
                greeter::handler::handle_member_add(ctx, data, new_member).await,
            );
        }
        FullEvent::GuildAuditLogEntryCreate { entry, guild_id } => {
            log_handler_error(
                "anti_nuke",
                security::nuke::handle_audit_entry(ctx, data, *guild_id, entry).await,
            );
        }
        FullEvent::GuildMemberUpdate { event, .. }
            if event.guild_id == data.config.guild.guild_id =>
        {
            let settings = security::settings(data);
            log_handler_error(
                "quarantine_hold",
                security::quarantine::enforce_hold(
                    ctx,
                    data,
                    &settings,
                    event.guild_id,
                    event.user.id,
                    &event.roles,
                )
                .await
                .map(|_| ()),
            );
        }
        FullEvent::GuildMemberRemoval { guild_id, user, .. } => {
            log_handler_error(
                "invites_remove",
                invites::handler::handle_member_remove(ctx, data, *guild_id, user).await,
            );
        }
        FullEvent::InviteCreate { data: invite } => {
            log_handler_error(
                "invite_create",
                invites::handler::handle_invite_create(
                    data,
                    invite.guild_id,
                    &invite.code,
                    invite.inviter.as_ref().map(|u| u.id.get()),
                    invite.uses as i64,
                    i64::from(invite.max_uses),
                )
                .await,
            );
        }
        FullEvent::InviteDelete { data: invite } => {
            log_handler_error(
                "invite_delete",
                invites::handler::handle_invite_delete(data, invite.guild_id, &invite.code).await,
            );
        }
        FullEvent::InteractionCreate { interaction } => {
            dispatch_interaction(ctx, data, interaction).await;
        }
        _ => {}
    }
}

/// ボタン・モーダルを custom_id の先頭（`captcha:` など）で振り分ける。
async fn dispatch_interaction(
    ctx: &serenity::Context,
    data: &Data,
    interaction: &serenity::Interaction,
) {
    match interaction {
        serenity::Interaction::Component(comp) => {
            let custom_id = comp.data.custom_id.as_str();
            match namespace(custom_id) {
                "captcha" => log_handler_error(
                    "captcha_component",
                    verify::handler::handle_component(ctx, data, comp).await,
                ),
                "proxy" => log_handler_error(
                    "proxy_component",
                    proxy::handler::handle_component(ctx, data, comp).await,
                ),
                _ => tracing::warn!("unknown component: {custom_id}"),
            }
        }
        serenity::Interaction::Modal(modal) => {
            let custom_id = modal.data.custom_id.as_str();
            match namespace(custom_id) {
                "captcha" => log_handler_error(
                    "captcha_modal",
                    verify::handler::handle_modal(ctx, data, modal).await,
                ),
                _ => tracing::warn!("unknown modal: {custom_id}"),
            }
        }
        _ => {}
    }
}

fn namespace(custom_id: &str) -> &str {
    custom_id.split(':').next().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespace_is_prefix_before_colon() {
        assert_eq!(namespace("captcha:start"), "captcha");
        assert_eq!(namespace("proxy"), "proxy");
        assert_eq!(namespace(""), "");
    }
}
