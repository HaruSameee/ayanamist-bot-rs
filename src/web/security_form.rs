//! security モジュールのフォーム編集画面。
//! JSON を直接書く代わりに、項目ごとの入力欄で編集できるようにする。
//! 保存は従来どおり typed な検証を通してから guild_settings へ書く。

use super::{WebState, auth, esc};
use crate::security::{
    AntiNukeSettings, HeatSettings, JoinGateSettings, JoinRaidSettings, ModAction,
    QuarantineSettings, RateLimit, SecuritySettings,
};
use std::collections::HashMap;
use std::fmt::Display;

// ---------- 表示用ヘルパー ----------

fn section(title: &str, inner: &str) -> String {
    format!(
        "<fieldset><legend>{}</legend>{inner}</fieldset>",
        esc(title)
    )
}

fn bool_field(name: &str, label: &str, value: bool) -> String {
    let checked = if value { " checked" } else { "" };
    format!(
        "<label class=\"check\"><input type=\"checkbox\" name=\"{name}\"{checked}> {}</label>",
        esc(label)
    )
}

fn num_field(name: &str, label: &str, value: impl Display, step: &str) -> String {
    format!(
        "<div class=\"field\"><label for=\"f-{name}\">{}</label><input id=\"f-{name}\" type=\"number\" name=\"{name}\" value=\"{value}\" step=\"{step}\"></div>",
        esc(label)
    )
}

fn text_field(name: &str, label: &str, value: &str) -> String {
    format!(
        "<div class=\"field\"><label for=\"f-{name}\">{}</label><input id=\"f-{name}\" type=\"text\" name=\"{name}\" value=\"{}\"></div>",
        esc(label),
        esc(value)
    )
}

fn opt_id_field(name: &str, label: &str, value: Option<u64>) -> String {
    let text = value.map(|id| id.to_string()).unwrap_or_default();
    text_field(name, label, &text)
}

fn ids_field(name: &str, label: &str, values: &[u64]) -> String {
    let joined = values
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    text_field(name, &format!("{label}（カンマ区切り）"), &joined)
}

fn lines_field(name: &str, label: &str, values: &[String]) -> String {
    format!(
        "<div class=\"field\"><label for=\"f-{name}\">{}</label><textarea id=\"f-{name}\" name=\"{name}\" class=\"small\">{}</textarea></div>",
        esc(label),
        esc(&values.join("\n"))
    )
}

fn action_field(name: &str, label: &str, value: ModAction) -> String {
    let options = [
        (ModAction::None, "none"),
        (ModAction::Timeout, "timeout"),
        (ModAction::Kick, "kick"),
        (ModAction::Ban, "ban"),
        (ModAction::Quarantine, "quarantine"),
    ]
    .iter()
    .map(|(action, key)| {
        let selected = if *action == value { " selected" } else { "" };
        format!(
            "<option value=\"{key}\"{selected}>{}</option>",
            action.label()
        )
    })
    .collect::<String>();
    format!(
        "<div class=\"field\"><label for=\"f-{name}\">{}</label><select id=\"f-{name}\" name=\"{name}\">{options}</select></div>",
        esc(label)
    )
}

fn ratelimit_fields(prefix: &str, label: &str, limit: &RateLimit) -> String {
    format!(
        "<div class=\"field\"><span class=\"flabel\">{}</span><span class=\"pair\">{} /分 ・ {} /時</span></div>",
        esc(label),
        format!(
            "<input type=\"number\" name=\"{prefix}.per_minute\" value=\"{}\">",
            limit.per_minute
        ),
        format!(
            "<input type=\"number\" name=\"{prefix}.per_hour\" value=\"{}\">",
            limit.per_hour
        ),
    )
}

/// フォーム全体の HTML（layout の中身）。
pub fn render_form(settings: &SecuritySettings, csrf: &str, notice: &str) -> String {
    let s = settings;
    let mut body = String::new();
    body.push_str(notice);
    body.push_str(
        "<p class=\"muted\">セキュリティ設定はサーバーオーナーのみが保存できます。保存すると bot へ即時反映されます。ID は Discord の開発者モードでコピーした数値です。</p>",
    );
    body.push_str("<form method=\"post\" action=\"/settings/security/form\">");
    body.push_str(&format!(
        "<input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">"
    ));

    // 全体
    let mut inner = String::new();
    inner.push_str(&opt_id_field(
        "log_channel_id",
        "セキュリティログの送信先チャンネルID（空欄ならモデレーションのログを使う）",
        s.log_channel_id,
    ));
    inner.push_str(&ids_field(
        "exempt_role_ids",
        "AutoMod / Anti-Nuke の対象外ロールID",
        &s.exempt_role_ids,
    ));
    inner.push_str(&action_field(
        "join_lockdown",
        "参加ロックダウン中の処分",
        s.join_lockdown,
    ));
    body.push_str(&section("全体", &inner));

    // 隔離
    let q = &s.quarantine;
    let mut inner = String::new();
    inner.push_str(&bool_field(
        "quarantine.enabled",
        "隔離を有効にする",
        q.enabled,
    ));
    inner.push_str(&opt_id_field(
        "quarantine.role_id",
        "隔離ロールID",
        q.role_id,
    ));
    inner.push_str(&bool_field(
        "quarantine.hold",
        "Quarantine Hold（隔離中メンバーのロール変更を巻き戻す）",
        q.hold,
    ));
    body.push_str(&section("隔離（Quarantine）", &inner));

    // AutoMod Heat
    let h = &s.heat;
    let mut inner = String::new();
    inner.push_str(&bool_field(
        "heat.enabled",
        "AutoMod（Heat）を有効にする",
        h.enabled,
    ));
    inner.push_str(&num_field(
        "heat.decay_per_sec",
        "ヒート減衰（/秒）",
        h.decay_per_sec,
        "any",
    ));
    inner.push_str(&num_field(
        "heat.timeout_threshold",
        "タイムアウト閾値",
        h.timeout_threshold,
        "any",
    ));
    inner.push_str(&num_field(
        "heat.kick_threshold",
        "キック閾値（0以下で無効）",
        h.kick_threshold,
        "any",
    ));
    inner.push_str(&num_field(
        "heat.ban_threshold",
        "BAN閾値（0以下で無効）",
        h.ban_threshold,
        "any",
    ));
    inner.push_str(&num_field(
        "heat.timeout_base_secs",
        "タイムアウト基礎時間（秒）",
        h.timeout_base_secs,
        "1",
    ));
    inner.push_str(&num_field(
        "heat.timeout_max_secs",
        "タイムアウト上限（秒）",
        h.timeout_max_secs,
        "1",
    ));
    inner.push_str(&num_field(
        "heat.repeat_heat",
        "同一内容の連投",
        h.repeat_heat,
        "any",
    ));
    inner.push_str(&num_field(
        "heat.link_heat",
        "通常リンク",
        h.link_heat,
        "any",
    ));
    inner.push_str(&num_field("heat.ads_heat", "宣伝リンク", h.ads_heat, "any"));
    inner.push_str(&num_field(
        "heat.word_heat",
        "ブラックリスト単語",
        h.word_heat,
        "any",
    ));
    inner.push_str(&num_field(
        "heat.mention_threshold",
        "メンション加算の個数",
        h.mention_threshold,
        "1",
    ));
    inner.push_str(&num_field(
        "heat.mention_heat",
        "メンション過多",
        h.mention_heat,
        "any",
    ));
    inner.push_str(&num_field(
        "heat.everyone_heat",
        "@everyone / @here",
        h.everyone_heat,
        "any",
    ));
    inner.push_str(&num_field(
        "heat.emoji_threshold",
        "絵文字加算の個数",
        h.emoji_threshold,
        "1",
    ));
    inner.push_str(&num_field(
        "heat.emoji_heat",
        "絵文字過多",
        h.emoji_heat,
        "any",
    ));
    inner.push_str(&lines_field(
        "heat.word_blacklist",
        "単語ブラックリスト（1行に1つ）",
        &h.word_blacklist,
    ));
    inner.push_str(&lines_field(
        "heat.link_blacklist",
        "リンクブラックリストのドメイン（1行に1つ、一致したら即処分）",
        &h.link_blacklist,
    ));
    inner.push_str(&action_field(
        "heat.link_blacklist_action",
        "リンクブラックリストの処分",
        h.link_blacklist_action,
    ));
    body.push_str(&section("AutoMod（Heat）", &inner));

    // Join Gate
    let g = &s.join_gate;
    let mut inner = String::new();
    inner.push_str(&bool_field(
        "join_gate.enabled",
        "Join Gate を有効にする",
        g.enabled,
    ));
    inner.push_str(&action_field(
        "join_gate.no_avatar_action",
        "アバター未設定への処分",
        g.no_avatar_action,
    ));
    inner.push_str(&num_field(
        "join_gate.min_account_age_days",
        "新規アカウントとみなす日数（0で無効）",
        g.min_account_age_days,
        "1",
    ));
    inner.push_str(&action_field(
        "join_gate.young_account_action",
        "新規アカウントへの処分",
        g.young_account_action,
    ));
    inner.push_str(&action_field(
        "join_gate.username_word_action",
        "ユーザー名の要注意単語への処分",
        g.username_word_action,
    ));
    inner.push_str(&lines_field(
        "join_gate.username_wordlist",
        "ユーザー名の要注意単語（1行に1つ）",
        &g.username_wordlist,
    ));
    inner.push_str(&action_field(
        "join_gate.bot_action",
        "Bot アカウント追加への処分",
        g.bot_action,
    ));
    inner.push_str(&num_field(
        "join_gate.timeout_secs",
        "Gate のタイムアウト時間（秒）",
        g.timeout_secs,
        "1",
    ));
    body.push_str(&section("Join Gate（参加審査）", &inner));

    // Join Raid
    let r = &s.join_raid;
    let mut inner = String::new();
    inner.push_str(&bool_field(
        "join_raid.enabled",
        "Join Raid 検知を有効にする",
        r.enabled,
    ));
    inner.push_str(&num_field(
        "join_raid.join_threshold",
        "レイドとみなす参加件数",
        r.join_threshold,
        "1",
    ));
    inner.push_str(&num_field(
        "join_raid.window_secs",
        "集計ウィンドウ（秒）",
        r.window_secs,
        "1",
    ));
    inner.push_str(&num_field(
        "join_raid.duration_secs",
        "レイドモード継続時間（秒）",
        r.duration_secs,
        "1",
    ));
    inner.push_str(&action_field(
        "join_raid.action",
        "レイド中の処分",
        r.action,
    ));
    body.push_str(&section("Join Raid（大量参加の検知）", &inner));

    // Anti-Nuke
    let n = &s.anti_nuke;
    let mut inner = String::new();
    inner.push_str(&bool_field(
        "anti_nuke.enabled",
        "Anti-Nuke を有効にする",
        n.enabled,
    ));
    inner.push_str(&ratelimit_fields("anti_nuke.ban", "BAN", &n.ban));
    inner.push_str(&ratelimit_fields("anti_nuke.kick", "キック", &n.kick));
    inner.push_str(&ratelimit_fields(
        "anti_nuke.channel_create",
        "チャンネル作成",
        &n.channel_create,
    ));
    inner.push_str(&ratelimit_fields(
        "anti_nuke.channel_delete",
        "チャンネル削除",
        &n.channel_delete,
    ));
    inner.push_str(&ratelimit_fields(
        "anti_nuke.role_create",
        "ロール作成",
        &n.role_create,
    ));
    inner.push_str(&ratelimit_fields(
        "anti_nuke.role_delete",
        "ロール削除",
        &n.role_delete,
    ));
    inner.push_str(&ratelimit_fields(
        "anti_nuke.webhook_create",
        "Webhook 作成",
        &n.webhook_create,
    ));
    inner.push_str(&action_field(
        "anti_nuke.action",
        "上限超過時の処分",
        n.action,
    ));
    inner.push_str(&ids_field(
        "anti_nuke.trusted_user_ids",
        "信頼するユーザーID",
        &n.trusted_user_ids,
    ));
    inner.push_str(&ids_field(
        "anti_nuke.trusted_role_ids",
        "信頼するロールID",
        &n.trusted_role_ids,
    ));
    body.push_str(&section("Anti-Nuke（荒らし対策）", &inner));

    body.push_str("<p><button type=\"submit\">保存する</button></p></form>");
    body
}

// ---------- パース用ヘルパー ----------

type FormMap = HashMap<String, String>;

fn get_bool(map: &FormMap, key: &str) -> bool {
    // チェックボックスはチェックしたときだけ送信される
    map.contains_key(key)
}

fn parse_num<T: std::str::FromStr>(
    map: &FormMap,
    key: &str,
    base: T,
    errors: &mut Vec<String>,
) -> T {
    match map.get(key) {
        Some(raw) => match raw.trim().parse::<T>() {
            Ok(value) => value,
            Err(_) => {
                errors.push(key.to_string());
                base
            }
        },
        None => base,
    }
}

fn get_opt_id(
    map: &FormMap,
    key: &str,
    base: Option<u64>,
    errors: &mut Vec<String>,
) -> Option<u64> {
    match map.get(key).map(|v| v.trim()) {
        Some("") | None => None,
        Some(raw) => match raw.parse::<u64>() {
            Ok(id) => Some(id),
            Err(_) => {
                errors.push(key.to_string());
                base
            }
        },
    }
}

fn get_ids(map: &FormMap, key: &str, errors: &mut Vec<String>) -> Vec<u64> {
    let Some(raw) = map.get(key) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for part in raw.split([',', ' ', '\n', '\t']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match part.parse::<u64>() {
            Ok(id) => out.push(id),
            Err(_) => errors.push(format!("{key}: {part}")),
        }
    }
    out
}

fn get_lines(map: &FormMap, key: &str) -> Vec<String> {
    map.get(key)
        .map(|raw| {
            raw.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn get_action(map: &FormMap, key: &str, base: ModAction, errors: &mut Vec<String>) -> ModAction {
    match map.get(key) {
        Some(raw) => match ModAction::parse(raw) {
            Some(action) => action,
            None => {
                errors.push(key.to_string());
                base
            }
        },
        None => base,
    }
}

fn get_ratelimit(
    map: &FormMap,
    prefix: &str,
    base: &RateLimit,
    errors: &mut Vec<String>,
) -> RateLimit {
    RateLimit {
        per_minute: parse_num(
            map,
            &format!("{prefix}.per_minute"),
            base.per_minute,
            errors,
        ),
        per_hour: parse_num(map, &format!("{prefix}.per_hour"), base.per_hour, errors),
    }
}

/// フォームの送信内容を SecuritySettings へ変換する。
/// 変換できない項目は元の値を残し、項目名をエラーとして返す。
pub fn parse_form(map: &FormMap, base: &SecuritySettings) -> (SecuritySettings, Vec<String>) {
    let mut errors = Vec::new();
    let b = base;
    let parsed = SecuritySettings {
        log_channel_id: get_opt_id(map, "log_channel_id", b.log_channel_id, &mut errors),
        exempt_role_ids: get_ids(map, "exempt_role_ids", &mut errors),
        join_lockdown: get_action(map, "join_lockdown", b.join_lockdown, &mut errors),
        quarantine: QuarantineSettings {
            enabled: get_bool(map, "quarantine.enabled"),
            role_id: get_opt_id(map, "quarantine.role_id", b.quarantine.role_id, &mut errors),
            hold: get_bool(map, "quarantine.hold"),
        },
        heat: HeatSettings {
            enabled: get_bool(map, "heat.enabled"),
            decay_per_sec: parse_num(map, "heat.decay_per_sec", b.heat.decay_per_sec, &mut errors),
            timeout_threshold: parse_num(
                map,
                "heat.timeout_threshold",
                b.heat.timeout_threshold,
                &mut errors,
            ),
            kick_threshold: parse_num(
                map,
                "heat.kick_threshold",
                b.heat.kick_threshold,
                &mut errors,
            ),
            ban_threshold: parse_num(map, "heat.ban_threshold", b.heat.ban_threshold, &mut errors),
            timeout_base_secs: parse_num(
                map,
                "heat.timeout_base_secs",
                b.heat.timeout_base_secs,
                &mut errors,
            ),
            timeout_max_secs: parse_num(
                map,
                "heat.timeout_max_secs",
                b.heat.timeout_max_secs,
                &mut errors,
            ),
            repeat_heat: parse_num(map, "heat.repeat_heat", b.heat.repeat_heat, &mut errors),
            link_heat: parse_num(map, "heat.link_heat", b.heat.link_heat, &mut errors),
            ads_heat: parse_num(map, "heat.ads_heat", b.heat.ads_heat, &mut errors),
            word_heat: parse_num(map, "heat.word_heat", b.heat.word_heat, &mut errors),
            mention_threshold: parse_num(
                map,
                "heat.mention_threshold",
                b.heat.mention_threshold,
                &mut errors,
            ),
            mention_heat: parse_num(map, "heat.mention_heat", b.heat.mention_heat, &mut errors),
            everyone_heat: parse_num(map, "heat.everyone_heat", b.heat.everyone_heat, &mut errors),
            emoji_threshold: parse_num(
                map,
                "heat.emoji_threshold",
                b.heat.emoji_threshold,
                &mut errors,
            ),
            emoji_heat: parse_num(map, "heat.emoji_heat", b.heat.emoji_heat, &mut errors),
            word_blacklist: get_lines(map, "heat.word_blacklist"),
            link_blacklist: get_lines(map, "heat.link_blacklist"),
            link_blacklist_action: get_action(
                map,
                "heat.link_blacklist_action",
                b.heat.link_blacklist_action,
                &mut errors,
            ),
        },
        join_gate: JoinGateSettings {
            enabled: get_bool(map, "join_gate.enabled"),
            no_avatar_action: get_action(
                map,
                "join_gate.no_avatar_action",
                b.join_gate.no_avatar_action,
                &mut errors,
            ),
            min_account_age_days: parse_num(
                map,
                "join_gate.min_account_age_days",
                b.join_gate.min_account_age_days,
                &mut errors,
            ),
            young_account_action: get_action(
                map,
                "join_gate.young_account_action",
                b.join_gate.young_account_action,
                &mut errors,
            ),
            username_word_action: get_action(
                map,
                "join_gate.username_word_action",
                b.join_gate.username_word_action,
                &mut errors,
            ),
            username_wordlist: get_lines(map, "join_gate.username_wordlist"),
            bot_action: get_action(
                map,
                "join_gate.bot_action",
                b.join_gate.bot_action,
                &mut errors,
            ),
            timeout_secs: parse_num(
                map,
                "join_gate.timeout_secs",
                b.join_gate.timeout_secs,
                &mut errors,
            ),
        },
        join_raid: JoinRaidSettings {
            enabled: get_bool(map, "join_raid.enabled"),
            join_threshold: parse_num(
                map,
                "join_raid.join_threshold",
                b.join_raid.join_threshold,
                &mut errors,
            ),
            window_secs: parse_num(
                map,
                "join_raid.window_secs",
                b.join_raid.window_secs,
                &mut errors,
            ),
            duration_secs: parse_num(
                map,
                "join_raid.duration_secs",
                b.join_raid.duration_secs,
                &mut errors,
            ),
            action: get_action(map, "join_raid.action", b.join_raid.action, &mut errors),
        },
        anti_nuke: AntiNukeSettings {
            enabled: get_bool(map, "anti_nuke.enabled"),
            ban: get_ratelimit(map, "anti_nuke.ban", &b.anti_nuke.ban, &mut errors),
            kick: get_ratelimit(map, "anti_nuke.kick", &b.anti_nuke.kick, &mut errors),
            channel_create: get_ratelimit(
                map,
                "anti_nuke.channel_create",
                &b.anti_nuke.channel_create,
                &mut errors,
            ),
            channel_delete: get_ratelimit(
                map,
                "anti_nuke.channel_delete",
                &b.anti_nuke.channel_delete,
                &mut errors,
            ),
            role_create: get_ratelimit(
                map,
                "anti_nuke.role_create",
                &b.anti_nuke.role_create,
                &mut errors,
            ),
            role_delete: get_ratelimit(
                map,
                "anti_nuke.role_delete",
                &b.anti_nuke.role_delete,
                &mut errors,
            ),
            webhook_create: get_ratelimit(
                map,
                "anti_nuke.webhook_create",
                &b.anti_nuke.webhook_create,
                &mut errors,
            ),
            action: get_action(map, "anti_nuke.action", b.anti_nuke.action, &mut errors),
            trusted_user_ids: get_ids(map, "anti_nuke.trusted_user_ids", &mut errors),
            trusted_role_ids: get_ids(map, "anti_nuke.trusted_role_ids", &mut errors),
        },
    };
    (parsed, errors)
}

/// 現在の設定を読み、フォームのページ全体（layout 込み）を返す。
pub fn render_page(
    state: &WebState,
    user: &auth::SessionUser,
    settings: &SecuritySettings,
    notice: &str,
) -> String {
    let csrf = auth::csrf_token(state, user.uid);
    let body = render_form(settings, &csrf, notice);
    super::layout("設定: security", &user.name, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_map() -> FormMap {
        HashMap::from([
            ("quarantine.enabled".to_string(), "on".to_string()),
            ("quarantine.role_id".to_string(), "123".to_string()),
            ("heat.enabled".to_string(), "on".to_string()),
            ("heat.decay_per_sec".to_string(), "2.5".to_string()),
            ("heat.word_blacklist".to_string(), "foo\nbar\n".to_string()),
            ("join_gate.enabled".to_string(), "on".to_string()),
            ("join_raid.enabled".to_string(), "on".to_string()),
            ("join_raid.action".to_string(), "ban".to_string()),
            ("anti_nuke.enabled".to_string(), "on".to_string()),
            ("anti_nuke.ban.per_minute".to_string(), "5".to_string()),
            (
                "anti_nuke.trusted_user_ids".to_string(),
                "111, 222".to_string(),
            ),
            ("exempt_role_ids".to_string(), "".to_string()),
        ])
    }

    #[test]
    fn parses_form_values() {
        let (parsed, errors) = parse_form(&base_map(), &SecuritySettings::default());
        assert!(errors.is_empty(), "{errors:?}");
        assert!(parsed.quarantine.enabled);
        assert!(!parsed.quarantine.hold); // チェックなしは false
        assert_eq!(parsed.quarantine.role_id, Some(123));
        assert_eq!(parsed.heat.decay_per_sec, 2.5);
        assert_eq!(parsed.heat.word_blacklist, vec!["foo", "bar"]);
        assert_eq!(parsed.join_raid.action, ModAction::Ban);
        assert_eq!(parsed.anti_nuke.ban.per_minute, 5);
        assert_eq!(parsed.anti_nuke.trusted_user_ids, vec![111, 222]);
        assert!(parsed.exempt_role_ids.is_empty());
        assert_eq!(parsed.log_channel_id, None);
    }

    #[test]
    fn form_renders_all_sections() {
        let html = render_form(&SecuritySettings::default(), "csrf-token", "");
        assert!(html.contains("action="/settings/security/form""));
        assert!(html.contains("name="anti_nuke.ban.per_minute""));
        assert!(html.contains("name="heat.word_blacklist""));
        assert!(html.contains("name="quarantine.role_id""));
        assert!(html.contains("name="csrf" value="csrf-token""));
    }

    #[test]
    fn bad_values_are_reported_and_fall_back() {
        let mut map = base_map();
        map.insert("heat.decay_per_sec".to_string(), "abc".to_string());
        map.insert("exempt_role_ids".to_string(), "xyz".to_string());
        let base = SecuritySettings::default();
        let (parsed, errors) = parse_form(&map, &base);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert_eq!(parsed.heat.decay_per_sec, base.heat.decay_per_sec);
    }
}
