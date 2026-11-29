use crate::verify::common::COLOR_SEA;
use crate::verify::handler::START_ID;
use crate::verify::{panel, state};
use crate::{Context, Error};
use poise::serenity_prelude as serenity;

async fn is_staff(ctx: Context<'_>) -> Result<bool, Error> {
    let Some(member) = ctx.author_member().await else {
        return Ok(false);
    };
    if member
        .roles
        .contains(&ctx.data().config.guild.staff_role_id)
    {
        return Ok(true);
    }
    // Dashboard で変更できる captcha_default_permission も実行時に見る
    // （コマンドの default_member_permissions は起動時固定なので、ここで補う）。
    let settings = crate::verify::settings(ctx.data());
    let Some(required) = serenity::Permissions::from_name(
        &settings
            .captcha_default_permission
            .trim()
            .to_ascii_uppercase(),
    ) else {
        return Ok(false);
    };
    let Some(guild) = ctx.guild() else {
        return Ok(false);
    };
    if guild.owner_id == member.user.id {
        return Ok(true);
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
    Ok(
        permissions.contains(serenity::Permissions::ADMINISTRATOR)
            || permissions.contains(required),
    )
}

/// 認証パネルを設置
#[poise::command(slash_command, guild_only)]
pub async fn captcha(ctx: Context<'_>) -> Result<(), Error> {
    if !is_staff(ctx).await? {
        ctx.send(
            poise::CreateReply::default()
                .content("権限がありません。")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }

    let embed = serenity::CreateEmbed::new()
        .color(COLOR_SEA)
        .description(format!(
            "**{}**",
            panel::message(state::TIME_LIMIT.as_secs())
        ))
        .attachment(panel::FILE_NAME);

    let button = serenity::CreateButton::new(START_ID)
        .label("認証する")
        .style(serenity::ButtonStyle::Success);

    ctx.send(
        poise::CreateReply::default()
            .embed(embed)
            .attachment(serenity::CreateAttachment::bytes(
                panel::PNG,
                panel::FILE_NAME,
            ))
            .components(vec![serenity::CreateActionRow::Buttons(vec![button])]),
    )
    .await?;

    Ok(())
}
