//! レベルカード画像を描く。
//!
//! 見た目は aynm.dev/hrsm の「赤い海」に合わせている: 夜の海なので光の筋は無く、
//! 水面のゆらめき（コースティクス）だけが浅いところに残り、深くなるほど黒に近い赤になる。
//! 生き物はいない（赤い海ではサメも小魚も消える）。色はサイトの CSS トークンと同じ値。

use crate::Error;
use crate::ocean::*;
use image::{DynamicImage, ImageFormat, RgbaImage};
use std::io::Cursor;

pub const WIDTH: u32 = 1000;
pub const HEIGHT: u32 = 300;

/// カードに載せる中身。
#[derive(Debug, Clone)]
pub struct CardData {
    pub display_name: String,
    pub username: String,
    /// 正方形のアバター画像。取れなかったら None（頭文字の丸を描く）。
    pub avatar: Option<RgbaImage>,
    pub total_xp: i64,
    pub rank: Option<i64>,
    /// レベルアップ通知のときだけ、上がる前のレベル。
    pub level_up_from: Option<i64>,
}

/// カードを PNG にして返す。
pub fn render_png(data: &CardData) -> Result<Vec<u8>, Error> {
    let img = render(data)?;
    let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
    let mut buf = Cursor::new(Vec::new());
    rgb.write_to(&mut buf, ImageFormat::Png)?;
    Ok(buf.into_inner())
}

/// カードを描く。
pub fn render(data: &CardData) -> Result<RgbaImage, Error> {
    let hand = font(&HAND)?;
    let mono = font(&MONO)?;
    let mut canvas = Canvas::new(WIDTH, HEIGHT);

    canvas.paint_sea();

    // 暗いガラス窓（ブログの窓と同じ考え方）
    let panel = Rect::new(24.0, 24.0, 976.0, 276.0);
    canvas.fill_round_rect(panel, 28.0, ABYSS, 0.24);
    canvas.stroke_round_rect(panel, 28.0, 1.5, FOAM, 0.16);

    // アバター
    let (cx, cy, r) = (162.0, 150.0, 96.0);
    let ring_alpha = if data.level_up_from.is_some() {
        0.85
    } else {
        0.45
    };
    if data.level_up_from.is_some() {
        canvas.glow_circle(cx, cy, r + 4.0, 18.0, BAR_START, 0.35);
    }
    canvas.fill_circle(cx, cy, r + 5.0, FOAM, ring_alpha);
    match &data.avatar {
        Some(avatar) => canvas.draw_avatar(avatar, cx, cy, r),
        None => {
            canvas.fill_circle(cx, cy, r, REEF, 1.0);
            let initial: String = renderable(&[hand, mono], &data.display_name)
                .chars()
                .find(|c| !c.is_whitespace())
                .map(|c| c.to_string())
                .unwrap_or_else(|| "?".to_string());
            let size = 88.0;
            let w = text_width(&[hand, mono], size, &initial);
            canvas.text(
                &[hand, mono],
                size,
                cx - w / 2.0,
                cy + size * 0.36,
                INK_LIGHT,
                0.9,
                &initial,
            );
        }
    }

    let (level, into, needed) = super::level_progress(data.total_xp);
    let x0 = 300.0;
    let x1 = 940.0;

    // 右上: RANK と LEVEL
    let value_size = 52.0;
    let label_size = 19.0;
    let stats_baseline = 98.0;
    let mut right = x1;
    let level_text = level.to_string();
    right = canvas.stat(
        mono,
        right,
        stats_baseline,
        "LEVEL",
        &level_text,
        label_size,
        value_size,
    );
    if let Some(rank) = data.rank {
        right = canvas.stat(
            mono,
            right - 30.0,
            stats_baseline,
            "RANK",
            &format!("#{rank}"),
            label_size,
            value_size,
        );
    }

    // 名前（入りきらなければ … で切る）
    let name_size = 44.0;
    let name_max = (right - 24.0 - x0).max(60.0);
    let name = {
        let shown = renderable(&[hand, mono], &data.display_name);
        if shown.trim().is_empty() {
            data.username.clone()
        } else {
            shown
        }
    };
    let name = ellipsize(&[hand, mono], name_size, &name, name_max);
    canvas.text(
        &[hand, mono],
        name_size,
        x0,
        stats_baseline,
        INK_LIGHT,
        1.0,
        &name,
    );
    let handle = ellipsize(
        &[mono, hand],
        20.0,
        &format!("@{}", data.username),
        name_max,
    );
    canvas.text(
        &[mono, hand],
        20.0,
        x0 + 2.0,
        134.0,
        INK_LIGHT,
        0.55,
        &handle,
    );

    // 進捗バーの上の行
    let line_baseline = 194.0;
    match data.level_up_from {
        Some(from) => {
            let head = "LEVEL UP!";
            canvas.text(&[mono], 26.0, x0, line_baseline, FOAM, 1.0, head);
            let w = text_width(&[mono], 26.0, head);
            canvas.text(
                &[mono, hand],
                24.0,
                x0 + w + 18.0,
                line_baseline,
                BAR_START,
                1.0,
                &format!("{from} → {level}"),
            );
        }
        None => {
            canvas.text(
                &[hand, mono],
                22.0,
                x0,
                line_baseline,
                INK_LIGHT,
                0.8,
                &format!("次のレベルまで あと {} XP", group_digits(needed - into)),
            );
        }
    }
    let xp_text = format!("{} / {} XP", group_digits(into), group_digits(needed));
    let w = text_width(&[mono], 22.0, &xp_text);
    canvas.text(
        &[mono],
        22.0,
        x1 - w,
        line_baseline,
        INK_LIGHT,
        0.85,
        &xp_text,
    );

    // 進捗バー
    let bar = Rect::new(x0, 210.0, x1, 238.0);
    canvas.fill_round_rect(bar, 14.0, ABYSS, 0.55);
    canvas.stroke_round_rect(bar, 14.0, 1.0, FOAM, 0.14);
    let ratio = progress_ratio(into, needed);
    if ratio > 0.0 {
        let width = (bar.w() * ratio).max(bar.h());
        let fill = Rect::new(bar.x0, bar.y0, bar.x0 + width, bar.y1);
        canvas.glow_round_rect(fill, 14.0, 12.0, BAR_START, 0.30);
        canvas.fill_round_rect_with(fill, 14.0, 1.0, |x, _| {
            let t = ((x - bar.x0) / bar.w()).clamp(0.0, 1.0);
            mix(BAR_START, FOAM, t)
        });
    }

    // 総XP
    let total = format!("TOTAL {} XP", group_digits(data.total_xp.max(0)));
    let w = text_width(&[mono], 16.0, &total);
    canvas.text(&[mono], 16.0, x1 - w, 262.0, INK_LIGHT, 0.45, &total);

    Ok(canvas.into_image())
}

/// レベル内の進捗を 0.0〜1.0 にする。
pub fn progress_ratio(into: i64, needed: i64) -> f32 {
    if needed <= 0 {
        return 1.0;
    }
    (into as f32 / needed as f32).clamp(0.0, 1.0)
}

/// 3桁ごとにカンマを入れる。
pub fn group_digits(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ab_glyph::Font;

    fn sample(level_up: bool, avatar: bool) -> CardData {
        let avatar = avatar.then(|| {
            RgbaImage::from_fn(64, 64, |x, y| {
                image::Rgba([(x * 4) as u8, (y * 4) as u8, 180, 255])
            })
        });
        CardData {
            display_name: "春鮫🦈 / HRSM".to_string(),
            username: "hrsm".to_string(),
            avatar,
            total_xp: 1234,
            rank: Some(3),
            level_up_from: level_up.then_some(4),
        }
    }

    #[test]
    fn fonts_load() {
        assert!(font(&HAND).is_ok());
        assert!(font(&MONO).is_ok());
    }

    #[test]
    fn hand_font_covers_japanese() {
        let hand = font(&HAND).unwrap();
        for c in ['春', '鮫', 'あ', 'ア', 'A', '1', '…'] {
            assert_ne!(hand.glyph_id(c).0, 0, "{c} が無い");
        }
    }

    #[test]
    fn renders_png_of_expected_size() {
        for (level_up, avatar) in [(false, true), (true, false)] {
            let png = render_png(&sample(level_up, avatar)).unwrap();
            assert_eq!(&png[1..4], b"PNG");
            let img = image::load_from_memory(&png).unwrap();
            assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
        }
    }

    #[test]
    fn sea_gets_darker_with_depth() {
        let luma = |c: Rgb| c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11;
        let mut last = f32::MAX;
        for i in 0..=10 {
            let l = luma(sea_color(i as f32 / 10.0));
            assert!(l <= last);
            last = l;
        }
    }

    #[test]
    fn emoji_only_name_falls_back_to_username() {
        let hand = font(&HAND).unwrap();
        let mono = font(&MONO).unwrap();
        assert_eq!(renderable(&[hand, mono], "🦈🦈").trim(), "");
        let mut data = sample(false, false);
        data.display_name = "🦈🦈".to_string();
        assert!(render(&data).is_ok());
    }

    #[test]
    fn long_name_is_ellipsized() {
        let hand = font(&HAND).unwrap();
        let long = "とても長い名前".repeat(10);
        let cut = ellipsize(&[hand], 44.0, &long, 300.0);
        assert!(cut.ends_with('…'));
        assert!(text_width(&[hand], 44.0, &cut) <= 300.0);
        assert_eq!(ellipsize(&[hand], 44.0, "短い", 300.0), "短い");
    }

    #[test]
    fn progress_ratio_is_clamped() {
        assert_eq!(progress_ratio(0, 100), 0.0);
        assert_eq!(progress_ratio(50, 100), 0.5);
        assert_eq!(progress_ratio(150, 100), 1.0);
        assert_eq!(progress_ratio(-5, 100), 0.0);
        assert_eq!(progress_ratio(5, 0), 1.0);
    }

    #[test]
    fn digits_are_grouped() {
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1000), "1,000");
        assert_eq!(group_digits(1234567), "1,234,567");
        assert_eq!(group_digits(-1234), "-1,234");
    }

    /// サンプル画像を書き出す: `LEVEL_CARD_SAMPLE_DIR=/path cargo test --release sample -- --ignored`
    #[test]
    #[ignore]
    fn write_samples() {
        let dir = std::env::var("LEVEL_CARD_SAMPLE_DIR").unwrap_or_else(|_| ".".to_string());
        let mut rank = sample(false, true);
        rank.display_name = "春鮫".to_string();
        std::fs::write(format!("{dir}/rank.png"), render_png(&rank).unwrap()).unwrap();
        let mut up = sample(true, false);
        up.display_name = "春鮫".to_string();
        std::fs::write(format!("{dir}/level-up.png"), render_png(&up).unwrap()).unwrap();
    }
}
