pub mod command;
pub mod handler;

use crate::Data;
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// guild_settings 上のモジュール名。
pub const MODULE: &str = "music";

/// 添付ファイルのサイズ上限（30MB）。
pub const MAX_ATTACHMENT_BYTES: u64 = 30 * 1024 * 1024;
/// 添付ファイルの長さ上限（5分）。
pub const MAX_ATTACHMENT_DURATION: Duration = Duration::from_secs(5 * 60);

/// 音楽機能の設定。Dashboard の guild_settings で管理する。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MusicSettings {
    pub enabled: bool,
    /// 再生開始時のデフォルト音量（%）。個別に volume コマンドで変更できる。
    pub default_volume_percent: u32,
    /// DJ ロール。音楽コマンドは「管理者（ADMINISTRATOR）またはこのロールを
    /// 持つメンバー」だけが使える。None なら管理者だけが使える。
    pub dj_role_id: Option<u64>,
    /// VC に bot 以外のメンバーがいなくなったら自動で退出する。
    pub auto_leave_when_empty: bool,
}

impl Default for MusicSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            default_volume_percent: 100,
            dj_role_id: None,
            auto_leave_when_empty: true,
        }
    }
}

pub fn settings(data: &Data) -> MusicSettings {
    data.settings
        .get_or_default(data.config.guild.guild_id.get(), MODULE)
}

/// 再生中・待機中トラックの表示用情報。songbird のキューはメタデータを
/// 保持しないため、エンキュー時にここへ控えておく。
#[derive(Debug, Clone)]
pub struct TrackInfo {
    pub title: String,
    pub duration: Option<Duration>,
    pub requester_id: u64,
}

/// 音楽モジュールの揮発性状態（再起動で消えてよいものだけを置く）。
#[derive(Clone, Default)]
pub struct MusicState {
    /// (guild_id, track uuid) -> 表示用情報。
    pub track_info: Arc<DashMap<(u64, Uuid), TrackInfo>>,
    /// guild_id -> 現在の音量（0.0〜2.0）。
    pub volumes: Arc<DashMap<u64, f32>>,
}

impl MusicState {
    /// ギルドの現在音量。未設定なら設定のデフォルトを使う。
    pub fn volume(&self, guild_id: u64, settings: &MusicSettings) -> f32 {
        self.volumes.get(&guild_id).map(|v| *v).unwrap_or_else(|| {
            clamp_volume_percent(settings.default_volume_percent)
        })
    }

    /// ギルドのトラック情報を掃除する（stop / 退出時）。
    pub fn clear_guild(&self, guild_id: u64) {
        self.track_info.retain(|(gid, _), _| *gid != guild_id);
    }
}

/// 音量 %（0〜200）を songbird の倍率（0.0〜2.0）へ変換する。
pub fn clamp_volume_percent(percent: u32) -> f32 {
    percent.min(200) as f32 / 100.0
}

/// play の入力が URL か検索ワードか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryKind {
    Url,
    Search,
}

pub fn classify_query(query: &str) -> QueryKind {
    let q = query.trim();
    if q.starts_with("http://") || q.starts_with("https://") {
        QueryKind::Url
    } else {
        QueryKind::Search
    }
}

/// 長さを `m:ss`（1時間以上は `h:mm:ss`）に整形する。不明なら `--:--`。
pub fn format_duration(duration: Option<Duration>) -> String {
    let Some(d) = duration else {
        return "--:--".to_string();
    };
    let secs = d.as_secs();
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_urls_and_searches() {
        assert_eq!(classify_query("https://youtu.be/abc"), QueryKind::Url);
        assert_eq!(classify_query("http://example.com/a.mp3"), QueryKind::Url);
        assert_eq!(classify_query("  https://example.com  "), QueryKind::Url);
        assert_eq!(classify_query("東京テディベア"), QueryKind::Search);
        assert_eq!(classify_query("httpx://not-a-url"), QueryKind::Search);
    }

    #[test]
    fn volume_is_clamped() {
        assert_eq!(clamp_volume_percent(0), 0.0);
        assert_eq!(clamp_volume_percent(100), 1.0);
        assert_eq!(clamp_volume_percent(150), 1.5);
        assert_eq!(clamp_volume_percent(999), 2.0);
    }

    #[test]
    fn duration_formatting() {
        assert_eq!(format_duration(None), "--:--");
        assert_eq!(format_duration(Some(Duration::from_secs(5))), "0:05");
        assert_eq!(format_duration(Some(Duration::from_secs(185))), "3:05");
        assert_eq!(
            format_duration(Some(Duration::from_secs(3725))),
            "1:02:05"
        );
    }

    #[test]
    fn settings_defaults() {
        let s = MusicSettings::default();
        assert!(s.enabled);
        assert_eq!(s.default_volume_percent, 100);
        assert_eq!(s.dj_role_id, None);
        assert!(s.auto_leave_when_empty);
    }
}
