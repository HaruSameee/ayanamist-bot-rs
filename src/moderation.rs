pub mod action;
pub mod command;

use serde::{Deserialize, Serialize};

/// guild_settings 上のモジュール名。
pub const MODULE: &str = "moderation";

impl crate::settings::ModuleSettings for ModerationSettings {
    const MODULE: &'static str = MODULE;
}

/// 警告ポイント到達時の自動処分。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WarnAction {
    /// 累計ポイントがこの値以上で発動する。
    pub points: i64,
    /// "timeout" / "kick" / "ban"
    pub action: String,
    /// timeout の長さ（秒）。timeout のときだけ使う。
    pub duration_secs: Option<i64>,
}

impl WarnAction {
    /// 処分の重さ。同じしきい値が複数ある場合は重い方を優先する。
    fn severity(&self) -> i64 {
        match self.action.as_str() {
            "ban" => 3,
            "kick" => 2,
            "timeout" => 1,
            _ => 0,
        }
    }
}

/// モデレーション機能の設定。Dashboard の guild_settings で管理する。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModerationSettings {
    pub enabled: bool,
    /// モドログの送信先チャンネル。None ならログを送らない。
    pub log_channel_id: Option<u64>,
    /// 処分時に対象者へ DM で通知するか。
    pub dm_notify: bool,
    /// /warn でポイントを省略したときのデフォルト。
    pub default_warn_points: i64,
    /// 警告ポイントの自動処分段階（最大5段階を想定）。
    pub warn_actions: Vec<WarnAction>,
}

impl Default for ModerationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            log_channel_id: None,
            dm_notify: true,
            default_warn_points: 1,
            warn_actions: vec![
                WarnAction {
                    points: 3,
                    action: "timeout".to_string(),
                    duration_secs: Some(600),
                },
                WarnAction {
                    points: 5,
                    action: "timeout".to_string(),
                    duration_secs: Some(24 * 60 * 60),
                },
                WarnAction {
                    points: 8,
                    action: "kick".to_string(),
                    duration_secs: None,
                },
                WarnAction {
                    points: 10,
                    action: "ban".to_string(),
                    duration_secs: None,
                },
            ],
        }
    }
}

impl ModerationSettings {
    /// 累計ポイントに対して発動すべき最も重い自動処分を返す。
    pub fn warn_action_for(&self, total_points: i64) -> Option<&WarnAction> {
        self.warn_actions
            .iter()
            .filter(|a| a.points <= total_points)
            .max_by_key(|a| (a.points, a.severity()))
    }
}

/// Embed の description 上限（4096字）を超えないよう切り詰める。
/// 長い理由やメモで送信自体が失敗するのを防ぐ。
pub fn truncate_for_embed(text: &str) -> String {
    const LIMIT: usize = 4000;
    if text.chars().count() <= LIMIT {
        return text.to_string();
    }
    let mut out: String = text.chars().take(LIMIT).collect();
    out.push_str("\n…（以下省略）");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warn_action_picks_highest_reached_threshold() {
        let settings = ModerationSettings::default();
        assert_eq!(settings.warn_action_for(2), None);
        assert_eq!(settings.warn_action_for(3).unwrap().action, "timeout");
        assert_eq!(
            settings.warn_action_for(3).unwrap().duration_secs,
            Some(600)
        );
        assert_eq!(
            settings.warn_action_for(7).unwrap().duration_secs,
            Some(86400)
        );
        assert_eq!(settings.warn_action_for(9).unwrap().action, "kick");
        assert_eq!(settings.warn_action_for(100).unwrap().action, "ban");
    }

    #[test]
    fn warn_action_tie_prefers_heavier_action() {
        let settings = ModerationSettings {
            warn_actions: vec![
                WarnAction {
                    points: 5,
                    action: "timeout".to_string(),
                    duration_secs: Some(60),
                },
                WarnAction {
                    points: 5,
                    action: "ban".to_string(),
                    duration_secs: None,
                },
            ],
            ..Default::default()
        };
        assert_eq!(settings.warn_action_for(5).unwrap().action, "ban");
    }

    #[test]
    fn settings_json_roundtrip_with_defaults() {
        // 空 JSON でもデフォルトで埋まる（Dashboard が部分的に書いても壊れない）
        let parsed: ModerationSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, ModerationSettings::default());
    }
}
