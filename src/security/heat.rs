use crate::db;
use crate::security::{self, HeatSettings, ModAction};
use crate::{Data, Error};
use poise::serenity_prelude as serenity;
use serenity::Message;

/// メッセージ評価の結果。
#[derive(Debug, Clone, PartialEq)]
pub struct Assessment {
    pub added: f64,
    pub link_blacklist_hit: bool,
    pub reasons: Vec<String>,
}

/// 絵文字らしい文字とカスタム絵文字マークアップの数を数える（概算）。
fn count_emoji(content: &str) -> usize {
    let unicode = content
        .chars()
        .filter(|c| {
            let code = *c as u32;
            (0x1F000..=0x1FAFF).contains(&code) || (0x2600..=0x27BF).contains(&code)
        })
        .count();
    let custom = content.matches("<:").count() + content.matches("<a:").count();
    unicode + custom
}

/// リンクのドメインを取り出す。
fn link_domains(content: &str) -> Vec<String> {
    let mut domains = Vec::new();
    for part in content.split_whitespace() {
        // [表示文字](https://...) のようなマスクドリンクでも拾えるよう、
        // トークンの先頭だけでなく途中にあるスキームも探す。
        let lower = part.to_ascii_lowercase();
        for scheme in ["https://", "http://"] {
            let mut rest = lower.as_str();
            while let Some(pos) = rest.find(scheme) {
                let after = &rest[pos + scheme.len()..];
                let domain = after
                    .split([
                        '/', '?', '#', '"', '\'', '<', '>', '(', ')', '[', ']', '|', '`',
                    ])
                    .next()
                    .unwrap_or("")
                    .split('@')
                    .next_back()
                    .unwrap_or("")
                    .split(':')
                    .next()
                    .unwrap_or("");
                if !domain.is_empty() {
                    domains.push(domain.to_string());
                }
                rest = after;
            }
        }
    }
    domains
}

/// メッセージ内容から加算ヒートを評価する。
pub fn assess(
    settings: &HeatSettings,
    content: &str,
    recent_contents: &[String],
    mention_count: usize,
    mentions_everyone: bool,
) -> Assessment {
    let mut added = 0.0;
    let mut reasons = Vec::new();
    let mut push = |value: f64, label: &str| {
        if value > 0.0 {
            added += value;
            reasons.push(label.to_string());
        }
    };

    if !content.is_empty() && recent_contents.iter().any(|c| c == content) {
        push(settings.repeat_heat, "同一内容の連投");
    }

    let lower = content.to_ascii_lowercase();
    if lower.contains("discord.gg/")
        || lower.contains("discord.com/invite")
        || lower.contains("discordapp.com/invite")
    {
        push(settings.ads_heat, "招待リンク");
    }

    let domains = link_domains(content);
    let blacklist_hit = domains.iter().any(|domain| {
        settings.link_blacklist.iter().any(|blocked| {
            let blocked = blocked.to_ascii_lowercase();
            domain == &blocked || domain.ends_with(&format!(".{blocked}"))
        })
    });
    if !domains.is_empty() && !blacklist_hit {
        push(settings.link_heat, "リンク");
    }

    if settings
        .word_blacklist
        .iter()
        .any(|word| !word.is_empty() && lower.contains(&word.to_ascii_lowercase()))
    {
        push(settings.word_heat, "ブラックリスト単語");
    }

    if mention_count >= settings.mention_threshold {
        push(settings.mention_heat, "メンション過多");
    }
    if mentions_everyone {
        push(settings.everyone_heat, "@everyone/@here");
    }
    if count_emoji(content) > settings.emoji_threshold {
        push(settings.emoji_heat, "絵文字過多");
    }

    Assessment {
        added,
        link_blacklist_hit: blacklist_hit,
        reasons,
    }
}

/// 発言ヒートを評価し、しきい値到達で自動処分する。
pub async fn handle_message(
    ctx: &serenity::Context,
    data: &Data,
    msg: &Message,
) -> Result<(), Error> {
    if msg.author.bot {
        return Ok(());
    }
    let Some(guild_id) = msg.guild_id else {
        return Ok(());
    };
    if guild_id != data.config.guild.guild_id {
        return Ok(());
    }
    let settings = security::settings(data);
    if !settings.heat.enabled {
        return Ok(());
    }
    if security::is_owner(ctx, guild_id, msg.author.id) {
        return Ok(());
    }
    if let Some(member) = &msg.member
        && security::is_exempt(data, &settings, &member.roles)
    {
        return Ok(());
    }

    let hs = &settings.heat;
    let key = (guild_id.get(), msg.author.id.get());
    let now = db::now_unix();

    let (assessment, heat_now, strikes, action) = {
        let mut entry = data.security_state.heat.entry(key).or_default();
        let elapsed = (now - entry.last_at).max(0) as f64;
        entry.heat = (entry.heat - hs.decay_per_sec * elapsed).max(0.0);
        entry.last_at = now;
        let recent: Vec<String> = entry.last_contents.iter().cloned().collect();
        let assessment = assess(
            hs,
            &msg.content,
            &recent,
            msg.mentions.len(),
            msg.mention_everyone,
        );
        entry.heat += assessment.added;
        if !msg.content.is_empty() {
            entry.last_contents.push_back(msg.content.clone());
            while entry.last_contents.len() > 3 {
                entry.last_contents.pop_front();
            }
        }
        let heat_now = entry.heat;
        let strikes = entry.strikes;
        // しきい値の判定と「処分済み」の記録はロックを持ったまま行う。
        // 以前は処分（await を含む）が終わってからヒートを 0 に戻していたため、
        // 連投中の他のメッセージも同じしきい値を超えたと判定し、
        // 同じ相手に処分とケース記録が重複していた。
        let action = if assessment.link_blacklist_hit {
            None
        } else {
            decide_action(hs, heat_now)
        };
        if action.is_some() {
            entry.heat = 0.0;
            entry.strikes += 1;
        }
        (assessment, heat_now, strikes, action)
    };

    if assessment.link_blacklist_hit {
        msg.delete(ctx)
            .await
            .map_err(|e| tracing::warn!("ブラックリストリンクのメッセージ削除に失敗: {e}"))
            .ok();
        let member = guild_id.member(ctx, msg.author.id).await?;
        security::apply_action(
            ctx,
            data,
            guild_id,
            &member,
            hs.link_blacklist_action,
            "automod_link_blacklist",
            "リンクブラックリストに一致",
            hs.timeout_base_secs,
        )
        .await?;
        data.security_state.heat.remove(&key);
        return Ok(());
    }

    if let Some((action, case_action)) = action {
        msg.delete(ctx)
            .await
            .map_err(|e| tracing::warn!("AutoMod対象メッセージの削除に失敗: {e}"))
            .ok();
        let duration = (hs.timeout_base_secs)
            .saturating_mul(1u64 << strikes.min(10) as u32)
            .min(hs.timeout_max_secs);
        let result = async {
            let member = guild_id.member(ctx, msg.author.id).await?;
            security::apply_action(
                ctx,
                data,
                guild_id,
                &member,
                action,
                case_action,
                &format!(
                    "ヒート {:.0} 到達（{}）",
                    heat_now,
                    assessment.reasons.join("・")
                ),
                duration,
            )
            .await
        }
        .await;
        if let Err(e) = result {
            // 処分できなかったので、先に記録した分を戻して次の発言で再判定させる
            if let Some(mut entry) = data.security_state.heat.get_mut(&key) {
                entry.heat = entry.heat.max(heat_now);
                entry.strikes = entry.strikes.saturating_sub(1);
            }
            return Err(e);
        }
    }
    Ok(())
}

/// ヒート値から処分を決める。BAN・キックはしきい値 0 で無効。
fn decide_action(hs: &HeatSettings, heat: f64) -> Option<(ModAction, &'static str)> {
    if hs.ban_threshold > 0.0 && heat >= hs.ban_threshold {
        Some((ModAction::Ban, "automod_ban"))
    } else if hs.kick_threshold > 0.0 && heat >= hs.kick_threshold {
        Some((ModAction::Kick, "automod_kick"))
    } else if hs.timeout_threshold > 0.0 && heat >= hs.timeout_threshold {
        Some((ModAction::Timeout, "automod_timeout"))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> HeatSettings {
        HeatSettings {
            word_blacklist: vec!["badword".to_string()],
            link_blacklist: vec!["evil.example".to_string()],
            ..Default::default()
        }
    }

    #[test]
    fn masked_and_wrapped_links_are_detected() {
        assert_eq!(
            link_domains("[click](https://evil.example/x)"),
            vec!["evil.example".to_string()]
        );
        assert_eq!(
            link_domains("<https://evil.example>"),
            vec!["evil.example".to_string()]
        );
        assert_eq!(
            link_domains("see https://sub.evil.example:8443/a?b=c"),
            vec!["sub.evil.example".to_string()]
        );
        assert!(link_domains("リンクなし").is_empty());
    }

    #[test]
    fn repeat_and_ads_add_heat() {
        let s = settings();
        let recent = vec!["hello".to_string()];
        let a = assess(&s, "hello", &recent, 0, false);
        assert_eq!(a.added, s.repeat_heat);

        let a = assess(&s, "join discord.gg/abcdef", &[], 0, false);
        assert_eq!(a.added, s.ads_heat + s.link_heat.min(0.0));
        assert!(a.reasons.iter().any(|r| r.contains("招待")));
    }

    #[test]
    fn blacklist_word_and_link() {
        let s = settings();
        let a = assess(&s, "this has BADWORD in it", &[], 0, false);
        assert_eq!(a.added, s.word_heat);

        let a = assess(&s, "see https://sub.evil.example/path", &[], 0, false);
        assert!(a.link_blacklist_hit);

        let a = assess(&s, "see https://example.com/path", &[], 0, false);
        assert!(!a.link_blacklist_hit);
        assert_eq!(a.added, s.link_heat);
    }

    #[test]
    fn decide_action_picks_strongest_reached() {
        let s = HeatSettings {
            timeout_threshold: 10.0,
            kick_threshold: 20.0,
            ban_threshold: 30.0,
            ..Default::default()
        };
        assert!(decide_action(&s, 9.9).is_none());
        assert_eq!(decide_action(&s, 10.0).unwrap().0, ModAction::Timeout);
        assert_eq!(decide_action(&s, 25.0).unwrap().0, ModAction::Kick);
        assert_eq!(decide_action(&s, 99.0).unwrap().0, ModAction::Ban);
    }

    #[test]
    fn zero_threshold_disables_action() {
        // しきい値 0 は「無効」。以前はタイムアウトだけ 0 で全発言が処分対象になった。
        let s = HeatSettings {
            timeout_threshold: 0.0,
            kick_threshold: 0.0,
            ban_threshold: 0.0,
            ..Default::default()
        };
        assert!(decide_action(&s, 0.0).is_none());
        assert!(decide_action(&s, 1000.0).is_none());
    }

    #[test]
    fn mentions_and_everyone() {
        let s = settings();
        let a = assess(&s, "hi", &[], 5, true);
        assert_eq!(a.added, s.mention_heat + s.everyone_heat);
    }
}
