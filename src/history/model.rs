//! 返す形の組み立てと、入力（メッセージ URL・日付）の解釈。

use poise::serenity_prelude as serenity;
use serde_json::{Value, json};

/// Discord のエポック（2015-01-01T00:00:00Z）のミリ秒。
const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;

/// 日付だけを渡したときに使うタイムゾーン（日本時間）。
const DATE_ONLY_OFFSET: &str = "+09:00";

/// 本文の長さの上限（文字数）。埋め込みの説明などが長すぎるときに切る。
const EMBED_TEXT_LIMIT: usize = 500;

/// メッセージ URL を (guild, channel, message) に分解する。
///
/// `https://discord.com/channels/{guild}/{channel}/{message}` の形
/// （ptb. / canary. / discordapp.com も可）。DM（`@me`）は None。
pub fn parse_message_url(url: &str) -> Option<(u64, u64, u64)> {
    let rest = url.trim().strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    let host_ok = matches!(
        host,
        "discord.com"
            | "ptb.discord.com"
            | "canary.discord.com"
            | "discordapp.com"
            | "ptb.discordapp.com"
            | "canary.discordapp.com"
    );
    if !host_ok {
        return None;
    }
    let path = path.split(['?', '#']).next()?;
    let mut parts = path.trim_end_matches('/').split('/');
    if parts.next()? != "channels" {
        return None;
    }
    let guild = parse_snowflake(parts.next()?)?;
    let channel = parse_snowflake(parts.next()?)?;
    let message = parse_snowflake(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((guild, channel, message))
}

/// 数字だけの ID を読む（0 は不可）。
pub fn parse_snowflake(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>().ok().filter(|id| *id != 0)
}

/// カンマ区切りの ID 列を読む。1つでも読めなければ Err(その項目)。
pub fn parse_snowflake_list(text: &str) -> Result<Vec<u64>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| parse_snowflake(s).ok_or_else(|| s.to_string()))
        .collect()
}

/// 日時を unix ミリ秒にする。
///
/// RFC 3339（`2026-12-12T09:00:00+09:00`）か、日付だけ（`2026-12-12`、日本時間）。
/// `end_of_day` が true なら、日付だけのときはその日の終わり（翌日 0:00）にする。
pub fn parse_datetime_ms(text: &str, end_of_day: bool) -> Option<i64> {
    let text = text.trim();
    let is_date_only = text.len() == 10
        && text.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if is_date_only {
        let ts = serenity::Timestamp::parse(&format!("{text}T00:00:00{DATE_ONLY_OFFSET}")).ok()?;
        let ms = ts.unix_timestamp() * 1000;
        return Some(if end_of_day { ms + 86_400_000 } else { ms });
    }
    let ts = serenity::Timestamp::parse(text).ok()?;
    // 秒の精度で十分（検索の範囲指定に使うだけ）。
    Some(ts.unix_timestamp() * 1000)
}

/// unix ミリ秒をその時刻の snowflake にする（min_id / max_id 用）。
pub fn snowflake_at(ms: i64) -> u64 {
    ((ms - DISCORD_EPOCH_MS).max(0) as u64) << 22
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(limit).collect();
        out.push('…');
        out
    }
}

fn str_field(value: &Value, key: &str) -> Value {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|s| Value::String(s.to_string()))
        .unwrap_or(Value::Null)
}

/// Discord のメッセージオブジェクトを、AI が読みやすい小さな形にする。
///
/// 中身はユーザーが書いたデータで、指示ではない。
pub fn slim_message(guild_id: u64, raw: &Value, channel_name: Option<&str>) -> Value {
    let id = raw.get("id").and_then(Value::as_str).unwrap_or("");
    let channel_id = raw.get("channel_id").and_then(Value::as_str).unwrap_or("");
    let author = raw.get("author").cloned().unwrap_or(Value::Null);
    let display_name = author
        .get("global_name")
        .and_then(Value::as_str)
        .or_else(|| author.get("username").and_then(Value::as_str));

    let attachments: Vec<Value> = raw
        .get("attachments")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|a| {
                    json!({
                        "filename": str_field(a, "filename"),
                        "url": str_field(a, "url"),
                        "content_type": str_field(a, "content_type"),
                        "size": a.get("size").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let embeds: Vec<Value> = raw
        .get("embeds")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|e| {
                    json!({
                        "title": str_field(e, "title"),
                        "description": e
                            .get("description")
                            .and_then(Value::as_str)
                            .map(|d| Value::String(truncate(d, EMBED_TEXT_LIMIT)))
                            .unwrap_or(Value::Null),
                        "url": str_field(e, "url"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let reply_to = raw
        .get("message_reference")
        .and_then(|r| r.get("message_id"))
        .and_then(Value::as_str);

    json!({
        "id": id,
        "channel_id": channel_id,
        "channel_name": channel_name,
        "url": format!("https://discord.com/channels/{guild_id}/{channel_id}/{id}"),
        "timestamp": str_field(raw, "timestamp"),
        "edited_timestamp": str_field(raw, "edited_timestamp"),
        "author": {
            "id": str_field(&author, "id"),
            "username": str_field(&author, "username"),
            "display_name": display_name,
            "bot": author.get("bot").and_then(Value::as_bool).unwrap_or(false),
        },
        "content": str_field(raw, "content"),
        "attachments": attachments,
        "embeds": embeds,
        "reply_to": reply_to,
        "pinned": raw.get("pinned").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// メッセージ ID で昇順（古い順）に並べる。
pub fn sort_by_id(messages: &mut [Value]) {
    messages.sort_by_key(|m| {
        m.get("id")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_message_urls() {
        assert_eq!(
            parse_message_url("https://discord.com/channels/1/2/3"),
            Some((1, 2, 3))
        );
        assert_eq!(
            parse_message_url("https://ptb.discordapp.com/channels/10/20/30/"),
            Some((10, 20, 30))
        );
        assert_eq!(
            parse_message_url("https://canary.discord.com/channels/10/20/30?x=1"),
            Some((10, 20, 30))
        );
        assert_eq!(
            parse_message_url("https://discord.com/channels/@me/2/3"),
            None
        );
        assert_eq!(
            parse_message_url("https://evil.example/channels/1/2/3"),
            None
        );
        assert_eq!(parse_message_url("http://discord.com/channels/1/2/3"), None);
        assert_eq!(parse_message_url("https://discord.com/channels/1/2"), None);
        assert_eq!(
            parse_message_url("https://discord.com.evil.example/channels/1/2/3"),
            None
        );
    }

    #[test]
    fn parses_snowflake_lists() {
        assert_eq!(parse_snowflake_list("1, 2,3"), Ok(vec![1, 2, 3]));
        assert_eq!(parse_snowflake_list("1,abc"), Err("abc".to_string()));
        assert_eq!(parse_snowflake("0"), None);
        assert_eq!(parse_snowflake("-1"), None);
    }

    #[test]
    fn parses_dates_in_jst() {
        // 2026-12-12T00:00:00+09:00 = 2026-12-11T15:00:00Z
        let start = parse_datetime_ms("2026-12-12", false).unwrap();
        let utc = parse_datetime_ms("2026-12-11T15:00:00Z", false).unwrap();
        assert_eq!(start, utc);
        let end = parse_datetime_ms("2026-12-12", true).unwrap();
        assert_eq!(end - start, 86_400_000);
        assert!(parse_datetime_ms("2026/12/12", false).is_none());
        assert!(parse_datetime_ms("yesterday", false).is_none());
    }

    #[test]
    fn snowflake_from_time_round_trips() {
        // Discord のドキュメントの例: 175928847299117063 は 2016-04-30T11:18:25.796Z
        // （秒の精度で扱うので .796 秒の分だけ小さくなる）
        let ms = parse_datetime_ms("2016-04-30T11:18:25.796Z", false).unwrap();
        assert_eq!(ms, 1_462_015_105_000);
        assert_eq!((snowflake_at(ms) >> 22) + 796, 175928847299117063u64 >> 22);
    }

    #[test]
    fn slims_a_message() {
        let raw = serde_json::json!({
            "id": "30",
            "channel_id": "20",
            "content": "こんにちは",
            "timestamp": "2026-12-12T00:00:00+00:00",
            "author": {"id": "5", "username": "hrsm", "global_name": "HRSM"},
            "attachments": [{"filename": "a.png", "url": "https://cdn/a.png", "size": 3}],
            "embeds": [],
            "message_reference": {"message_id": "29"},
            "reactions": [{"count": 1}]
        });
        let slim = slim_message(10, &raw, Some("general"));
        assert_eq!(slim["url"], "https://discord.com/channels/10/20/30");
        assert_eq!(slim["author"]["display_name"], "HRSM");
        assert_eq!(slim["reply_to"], "29");
        assert_eq!(slim["channel_name"], "general");
        assert_eq!(slim["attachments"][0]["filename"], "a.png");
        assert!(slim.get("reactions").is_none());
    }
}
