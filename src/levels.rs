pub mod card;
pub mod command;
pub mod handler;

use serde::{Deserialize, Serialize};

/// guild_settings 上のモジュール名。
pub const MODULE: &str = "levels";

impl crate::settings::ModuleSettings for LevelSettings {
    const MODULE: &'static str = MODULE;
}

/// レベル機能の設定。Dashboard の guild_settings で管理する。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LevelSettings {
    pub enabled: bool,
    /// 発言1回で得るXPの下限・上限（この範囲でランダム）。
    pub message_xp_min: i64,
    pub message_xp_max: i64,
    /// 発言XPのクールダウン（秒）。
    pub message_cooldown_secs: i64,
    /// だーれだ正解で得るXP。
    pub dareda_xp: i64,
    /// 有効な招待1件で招待者が得るXP。
    pub invite_xp: i64,
    /// レベルアップ通知を出すか。
    pub announce: bool,
    /// レベルアップ通知にレベルカード画像を付けるか。
    pub level_card: bool,
    /// レベルアップ通知の送信先。None なら発言したチャンネル（発言以外の経路では通知しない）。
    pub announce_channel_id: Option<u64>,
    /// XP対象外のチャンネル。
    pub excluded_channel_ids: Vec<u64>,
    /// XP対象外のロール（1つでも持っていたら対象外）。
    pub excluded_role_ids: Vec<u64>,
}

impl Default for LevelSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            message_xp_min: 15,
            message_xp_max: 25,
            message_cooldown_secs: 60,
            dareda_xp: 50,
            invite_xp: 100,
            announce: true,
            level_card: true,
            announce_channel_id: None,
            excluded_channel_ids: Vec::new(),
            excluded_role_ids: Vec::new(),
        }
    }
}

/// レベル `level` から次のレベルへ上がるのに必要なXP（MEE6 のカーブ）。
pub fn xp_to_next_level(level: i64) -> i64 {
    5 * level * level + 50 * level + 100
}

/// レベル `level` に到達するのに必要な累計XP。
pub fn total_xp_for_level(level: i64) -> i64 {
    let mut total = 0;
    for current in 0..level {
        total += xp_to_next_level(current);
    }
    total
}

/// 累計XPから現在のレベルを求める。
pub fn level_from_xp(xp: i64) -> i64 {
    let mut level = 0;
    let mut remaining = xp.max(0);
    loop {
        let needed = xp_to_next_level(level);
        if remaining < needed {
            return level;
        }
        remaining -= needed;
        level += 1;
    }
}

/// 現在のレベル内での進捗（レベル内XP, 次レベルまでの必要XP）を返す。
pub fn level_progress(xp: i64) -> (i64, i64, i64) {
    let level = level_from_xp(xp);
    let into = xp.max(0) - total_xp_for_level(level);
    (level, into, xp_to_next_level(level))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_matches_mee6() {
        assert_eq!(xp_to_next_level(0), 100);
        assert_eq!(xp_to_next_level(1), 155);
        assert_eq!(xp_to_next_level(2), 220);
        assert_eq!(total_xp_for_level(0), 0);
        assert_eq!(total_xp_for_level(1), 100);
        assert_eq!(total_xp_for_level(2), 255);
    }

    #[test]
    fn level_from_xp_boundaries() {
        assert_eq!(level_from_xp(0), 0);
        assert_eq!(level_from_xp(99), 0);
        assert_eq!(level_from_xp(100), 1);
        assert_eq!(level_from_xp(254), 1);
        assert_eq!(level_from_xp(255), 2);
        assert_eq!(level_from_xp(-10), 0);
    }

    #[test]
    fn progress_reports_within_level() {
        assert_eq!(level_progress(130), (1, 30, 155));
        assert_eq!(level_progress(0), (0, 0, 100));
    }
}
