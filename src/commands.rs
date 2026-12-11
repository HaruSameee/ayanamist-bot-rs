//! スラッシュコマンドの一覧と、それぞれの既定権限（default_member_permissions）。
//!
//! 既定権限は Discord 側でサーバー管理者が上書きできるので、キック・BAN など
//! 実行者の権限が要る処理は、各コマンドの中でも確かめている。

use crate::{
    Data, Error, bot, invites, levels, madomagi, moderation, music, pokemon, proxy, security,
    verify,
};
use poise::serenity_prelude as serenity;

/// 登録するコマンドをすべて返す。`captcha_perm` は `/captcha` の既定権限（config の値）。
pub fn all(captcha_perm: serenity::Permissions) -> Vec<poise::Command<Data, Error>> {
    let mut commands = vec![
        bot::command::ping(),
        proxy::command::proxy(),
        proxy::command::proxycheck(),
        pokemon::command::dareda(),
        madomagi::command::dj(),
        madomagi::command::sayakais(),
        invites::command::invites(),
        invites::command::leaderboard(),
        invites::command::info(),
        invites::command::ranks(),
        levels::command::rank(),
        levels::command::levels(),
        levels::command::levelroles(),
        music::command::join(),
        music::command::play(),
        music::command::skip(),
        music::command::stop(),
        music::command::leave(),
        music::command::pause(),
        music::command::resume(),
        music::command::queue(),
        music::command::nowplaying(),
        music::command::volume(),
        music::command::loop_cmd(),
        music::command::shuffle(),
    ];

    let mut captcha_command = verify::command::captcha();

    captcha_command.default_member_permissions = captcha_perm;

    commands.push(captcha_command);

    let moderate = serenity::Permissions::MODERATE_MEMBERS;
    let kick_perm = serenity::Permissions::KICK_MEMBERS;
    let ban_perm = serenity::Permissions::BAN_MEMBERS;
    let channels_perm = serenity::Permissions::MANAGE_CHANNELS;
    let mut add_mod = |mut cmd: poise::Command<Data, Error>, perm: serenity::Permissions| {
        cmd.default_member_permissions = perm;
        commands.push(cmd);
    };
    add_mod(moderation::command::warn(), moderate);
    add_mod(moderation::command::timeout(), moderate);
    add_mod(moderation::command::untimeout(), moderate);
    add_mod(moderation::command::purge(), moderate);
    add_mod(moderation::command::slowmode(), moderate);
    add_mod(moderation::command::cases(), moderate);
    add_mod(moderation::command::caseinfo(), moderate);
    add_mod(moderation::command::caseedit(), moderate);
    add_mod(moderation::command::casetoggle(), moderate);
    add_mod(moderation::command::noteadd(), moderate);
    add_mod(moderation::command::notes(), moderate);
    add_mod(moderation::command::notedel(), moderate);
    add_mod(security::command::quarantine(), moderate);
    add_mod(security::command::unquarantine(), moderate);
    add_mod(security::command::quarantined(), moderate);
    add_mod(security::command::heat(), moderate);
    add_mod(security::command::raidstatus(), moderate);
    add_mod(security::command::lockdown(), channels_perm);
    add_mod(security::command::unlock(), channels_perm);
    add_mod(security::command::lockdownall(), channels_perm);
    add_mod(security::command::unlockall(), channels_perm);
    add_mod(security::command::lockdownjoin(), moderate);
    add_mod(levels::command::addxp(), moderate);
    add_mod(levels::command::setxp(), moderate);
    add_mod(levels::command::levelroleadd(), moderate);
    add_mod(levels::command::levelroleremove(), moderate);
    add_mod(levels::command::levelrefresh(), moderate);
    add_mod(invites::command::addinvites(), moderate);
    add_mod(invites::command::removeinvites(), moderate);
    add_mod(invites::command::resetinvites(), moderate);
    add_mod(invites::command::rankadd(), moderate);
    add_mod(invites::command::rankremove(), moderate);
    add_mod(invites::command::rankrefresh(), moderate);
    add_mod(moderation::command::kick(), kick_perm);
    add_mod(moderation::command::ban(), ban_perm);
    add_mod(moderation::command::softban(), ban_perm);
    add_mod(moderation::command::hackban(), ban_perm);
    add_mod(moderation::command::unban(), ban_perm);

    commands
}

#[cfg(test)]
mod tests {
    use super::*;
    use poise::serenity_prelude::Permissions as P;
    use std::collections::HashMap;

    #[test]
    fn default_permissions_are_unchanged() {
        let commands = all(P::ADMINISTRATOR);
        let actual: HashMap<&str, P> = commands
            .iter()
            .map(|c| (c.name.as_str(), c.default_member_permissions))
            .collect();
        assert_eq!(actual.len(), commands.len(), "コマンド名が重複している");

        let expected: HashMap<&str, P> = [
            ("captcha", P::ADMINISTRATOR),
            ("warn", P::MODERATE_MEMBERS),
            ("timeout", P::MODERATE_MEMBERS),
            ("untimeout", P::MODERATE_MEMBERS),
            ("purge", P::MODERATE_MEMBERS),
            ("slowmode", P::MODERATE_MEMBERS),
            ("cases", P::MODERATE_MEMBERS),
            ("caseinfo", P::MODERATE_MEMBERS),
            ("caseedit", P::MODERATE_MEMBERS),
            ("casetoggle", P::MODERATE_MEMBERS),
            ("noteadd", P::MODERATE_MEMBERS),
            ("notes", P::MODERATE_MEMBERS),
            ("notedel", P::MODERATE_MEMBERS),
            ("quarantine", P::MODERATE_MEMBERS),
            ("unquarantine", P::MODERATE_MEMBERS),
            ("quarantined", P::MODERATE_MEMBERS),
            ("heat", P::MODERATE_MEMBERS),
            ("raidstatus", P::MODERATE_MEMBERS),
            ("lockdown", P::MANAGE_CHANNELS),
            ("unlock", P::MANAGE_CHANNELS),
            ("lockdownall", P::MANAGE_CHANNELS),
            ("unlockall", P::MANAGE_CHANNELS),
            ("lockdownjoin", P::MODERATE_MEMBERS),
            ("addxp", P::MODERATE_MEMBERS),
            ("setxp", P::MODERATE_MEMBERS),
            ("levelroleadd", P::MODERATE_MEMBERS),
            ("levelroleremove", P::MODERATE_MEMBERS),
            ("levelrefresh", P::MODERATE_MEMBERS),
            ("addinvites", P::MODERATE_MEMBERS),
            ("removeinvites", P::MODERATE_MEMBERS),
            ("resetinvites", P::MODERATE_MEMBERS),
            ("rankadd", P::MODERATE_MEMBERS),
            ("rankremove", P::MODERATE_MEMBERS),
            ("rankrefresh", P::MODERATE_MEMBERS),
            ("kick", P::KICK_MEMBERS),
            ("ban", P::BAN_MEMBERS),
            ("softban", P::BAN_MEMBERS),
            ("hackban", P::BAN_MEMBERS),
            ("unban", P::BAN_MEMBERS),
        ]
        .into_iter()
        .collect();
        for (name, perm) in &expected {
            assert_eq!(actual.get(name), Some(perm), "/{name} の既定権限");
        }
        // 一覧に無いコマンドは誰でも使える（既定権限なし）
        for (name, perm) in &actual {
            if !expected.contains_key(name) {
                assert!(perm.is_empty(), "/{name} に既定権限が付いている");
            }
        }
        assert_eq!(commands.len(), 64);
    }
}
