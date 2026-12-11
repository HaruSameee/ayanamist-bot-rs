pub mod command;
pub mod handler;

use crate::Data;
use dashmap::DashMap;
use poise::serenity_prelude as serenity;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// guild_settings 上のモジュール名。
pub const MODULE: &str = "music";

impl crate::settings::ModuleSettings for MusicSettings {
    const MODULE: &'static str = MODULE;
}

/// 添付ファイルのサイズ上限（30MB）。
pub const MAX_ATTACHMENT_BYTES: u64 = 30 * 1024 * 1024;
/// 添付ファイルの長さ上限（5分）。
pub const MAX_ATTACHMENT_DURATION: Duration = Duration::from_secs(5 * 60);
/// キュー全体の上限。
pub const MAX_QUEUE_LEN: usize = 50;
/// 1人あたりのキュー上限。
pub const MAX_PER_USER: usize = 10;
/// YouTube 動画の長さ上限（ライブ配信や長時間動画を弾く）。
pub const MAX_YOUTUBE_DURATION: Duration = Duration::from_secs(2 * 60 * 60);
/// yt-dlp の解決タイムアウト。この時間を超えたらプロセスごと止める。
pub const RESOLVE_TIMEOUT: Duration = Duration::from_secs(20);

/// yt-dlp で事前解決した YouTube 音源。
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSource {
    /// 再生用 URL（期限付き。キュー待ちが数時間を超えると失効しうる）。
    pub stream_url: String,
    pub http_headers: Vec<(String, String)>,
    pub title: Option<String>,
    pub duration: Option<Duration>,
    /// HLS（m3u8）形式か。ライブ配信は長さが取れないため、通常ここへは来ない。
    pub is_hls: bool,
}

/// yt-dlp の `-j` 出力（先頭の JSON 行）を解釈する。
/// songbird 内蔵の YoutubeDl と同じ引数・フィールドを使う。
pub fn parse_ytdl_output(stdout: &[u8]) -> Option<ResolvedSource> {
    let line = stdout.split(|&b| b == b'\n').find(|l| !l.is_empty())?;
    let value: serde_json::Value = serde_json::from_slice(line).ok()?;
    let stream_url = value.get("url")?.as_str()?.to_string();
    let duration = value
        .get("duration")
        .and_then(serde_json::Value::as_f64)
        // 負の値や極端に大きい値で from_secs_f64 はパニックする（ライブ配信などで
        // 想定外の値が返ることがある）。読めない長さは「不明」として扱う。
        .and_then(|secs| Duration::try_from_secs_f64(secs).ok());
    let title = value
        .get("title")
        .and_then(|t| t.as_str())
        .map(str::to_string);
    let http_headers = value
        .get("http_headers")
        .and_then(|h| h.as_object())
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let is_hls = value.get("protocol").and_then(|p| p.as_str()) == Some("m3u8_native");
    Some(ResolvedSource {
        stream_url,
        http_headers,
        title,
        duration,
        is_hls,
    })
}

/// yt-dlp を自前で起動して YouTube の音源（URL / 検索）を解決する。
/// songbird 内蔵の解決は、タイムアウトしてもプロセスを止められず、
/// 再生開始時にもう一度 yt-dlp が動くため、kill_on_drop と
/// タイムアウトを付けた自前の起動に置き換える。解決はこの1回だけ。
pub async fn resolve_youtube(query_arg: &str) -> Option<ResolvedSource> {
    let output = match tokio::time::timeout(
        RESOLVE_TIMEOUT,
        tokio::process::Command::new("yt-dlp")
            .args([
                "-j",
                query_arg,
                "-f",
                "ba[abr>0][vcodec=none]/best",
                "--no-playlist",
            ])
            .kill_on_drop(true)
            .output(),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(e)) => {
            tracing::warn!("yt-dlp を起動できませんでした: {e}");
            return None;
        }
        Err(_) => {
            tracing::warn!("yt-dlp の解決がタイムアウトしました");
            return None;
        }
    };
    if !output.status.success() {
        tracing::warn!(
            "yt-dlp が失敗しました: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        return None;
    }
    parse_ytdl_output(&output.stdout)
}

/// yt-dlp に渡してよい URL か。汎用抽出器で内部ネットワーク等を
/// 叩けないよう、YouTube のドメインだけを通す（SSRF 対策）。
pub fn is_youtube_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or("");
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
    host == "youtu.be" || host == "youtube.com" || host.ends_with(".youtube.com")
}

/// 音声バイト列の長さを symphonia で測る。対応形式でない・測れない場合は None。
/// パケットの再生時間を合計するため、コンテナが n_frames を持たなくても測れる。
pub fn probe_duration(bytes: Vec<u8>) -> Option<Duration> {
    use symphonia::core::{
        formats::FormatOptions, io::MediaSourceStream, meta::MetadataOptions, probe::Hint,
    };
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .ok()?
        .format;
    let track = format.default_track()?;
    let track_id = track.id;
    let time_base = track.codec_params.time_base?;
    let mut total_ts: u64 = 0;
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() == track_id {
            total_ts = total_ts.saturating_add(packet.dur());
        }
    }
    if total_ts == 0 {
        return None;
    }
    let time = time_base.calc_time(total_ts);
    Some(Duration::from_secs(time.seconds) + Duration::from_secs_f64(time.frac))
}

/// 再生エラー時に、/play を受け付けたチャンネルへ通知するハンドラ。
/// タイトルはユーザー由来の文字列なので、メンション通知は飛ばさない。
pub struct TrackErrorNotifier {
    pub http: std::sync::Arc<serenity::Http>,
    pub channel_id: serenity::ChannelId,
    pub title: String,
}

#[async_trait::async_trait]
impl songbird::EventHandler for TrackErrorNotifier {
    async fn act(&self, _ctx: &songbird::events::EventContext<'_>) -> Option<songbird::Event> {
        let _ = self
            .channel_id
            .send_message(
                &self.http,
                serenity::CreateMessage::new()
                    .content(format!("⚠ 再生に失敗しました: **{}**", self.title))
                    .allowed_mentions(serenity::CreateAllowedMentions::new()),
            )
            .await;
        None
    }
}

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
    data.module_settings()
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
    /// guild_id -> /play の直列化ロック。上限チェックとキュー投入の間に
    /// 別の /play が割り込むと上限をすり抜けられるため、その区間を守る。
    pub play_locks: Arc<DashMap<u64, Arc<tokio::sync::Mutex<()>>>>,
}

impl MusicState {
    /// ギルドの現在音量。未設定なら設定のデフォルトを使う。
    pub fn volume(&self, guild_id: u64, settings: &MusicSettings) -> f32 {
        self.volumes
            .get(&guild_id)
            .map(|v| *v)
            .unwrap_or_else(|| clamp_volume_percent(settings.default_volume_percent))
    }

    /// ギルドの /play 直列化ロックを返す。
    pub fn play_lock(&self, guild_id: u64) -> Arc<tokio::sync::Mutex<()>> {
        self.play_locks
            .entry(guild_id)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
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
        assert_eq!(format_duration(Some(Duration::from_secs(3725))), "1:02:05");
    }

    #[test]
    fn youtube_url_allowlist() {
        assert!(is_youtube_url("https://www.youtube.com/watch?v=abc"));
        assert!(is_youtube_url("https://youtu.be/abc"));
        assert!(is_youtube_url("https://music.youtube.com/watch?v=abc"));
        assert!(is_youtube_url("https://youtube.com/watch?v=abc"));
        assert!(!is_youtube_url("https://127.0.0.1:8080/"));
        assert!(!is_youtube_url("http://169.254.169.254/latest/meta-data/"));
        assert!(!is_youtube_url("https://youtube.com.evil.example/watch"));
        assert!(!is_youtube_url("https://notyoutube.com/watch"));
        assert!(!is_youtube_url("https://example.com/song.mp3"));
    }

    #[test]
    fn probe_measures_wav_duration() {
        // 8000Hz / 16bit / モノラル / 1秒の無音 WAV を組み立てる
        let sample_rate: u32 = 8000;
        let data_len: u32 = sample_rate * 2;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        wav.resize(wav.len() + data_len as usize, 0);
        let duration = probe_duration(wav).expect("WAV の長さを測れるはず");
        assert!((duration.as_secs_f64() - 1.0).abs() < 0.1, "{duration:?}");
        assert!(probe_duration(b"not audio".to_vec()).is_none());
    }

    #[test]
    fn parses_ytdl_json() {
        let json = r#"{"url": "https://example.com/stream", "title": "テスト曲", "duration": 185.5, "protocol": "https", "http_headers": {"User-Agent": "UA", "Accept": "*/*"}}"#;
        let resolved = parse_ytdl_output(json.as_bytes()).expect("解釈できるはず");
        assert_eq!(resolved.stream_url, "https://example.com/stream");
        assert_eq!(resolved.title.as_deref(), Some("テスト曲"));
        assert_eq!(resolved.duration, Some(Duration::from_secs_f64(185.5)));
        assert!(!resolved.is_hls);
        assert_eq!(resolved.http_headers.len(), 2);
        // url が無い・JSON でないものは弾く
        assert!(parse_ytdl_output(br#"{"title": "x"}"#).is_none());
        assert!(parse_ytdl_output(b"not json").is_none());
        assert!(parse_ytdl_output(b"").is_none());
        // 負の長さでもパニックせず「長さ不明」になる
        let negative = parse_ytdl_output(br#"{"url": "https://example.com/s", "duration": -1}"#)
            .expect("url があれば解釈できる");
        assert_eq!(negative.duration, None);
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
