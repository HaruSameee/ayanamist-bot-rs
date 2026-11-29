//! /captcha で設置する認証パネルの画像（「深海の入口」）。
//!
//! レベルカードと同じ赤い海。上が水面で、下に行くほど暗い海に沈んでいく。
//! 右端のゲージは水深計の見た目で、目盛りが制限時間の秒数になっている
//! （上が 0 秒、いちばん深いところが制限時間）。秒数は `state::TIME_LIMIT` から入れるので、
//! 制限時間を変えれば画像も勝手に揃う。

use crate::Error;
use crate::ocean::*;
use image::{DynamicImage, ImageFormat};
use std::io::Cursor;

pub const WIDTH: u32 = 960;
pub const HEIGHT: u32 = 540;
pub const FILE_NAME: &str = "verify.png";

/// 水面のゆれの中心の高さ。
const SURFACE_Y: f32 = 46.0;
/// ゲージの縦線の x と上下端。
const GAUGE_X: f32 = 884.0;
const GAUGE_TOP: f32 = 104.0;
const GAUGE_BOTTOM: f32 = 452.0;
/// 文字を並べる左側の領域の中心。
const CONTENT_CX: f32 = 432.0;

/// パネルの本文。
pub fn message(limit_secs: u64) -> String {
    format!("{limit_secs}秒以内に認証してください")
}

/// ゲージの大きい目盛りに付ける秒数（0, 1/4, 1/2, 3/4, 制限時間）。
pub fn gauge_labels(limit_secs: u64) -> Vec<String> {
    (0..=4u64)
        .map(|i| ((limit_secs * i) as f64 / 4.0).round() as u64)
        .map(|s| s.to_string())
        .collect()
}

/// パネルを PNG にして返す。
pub fn render_png(limit_secs: u64) -> Result<Vec<u8>, Error> {
    let img = render(limit_secs)?;
    let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
    let mut buf = Cursor::new(Vec::new());
    rgb.write_to(&mut buf, ImageFormat::Png)?;
    Ok(buf.into_inner())
}

pub fn render(limit_secs: u64) -> Result<image::RgbaImage, Error> {
    let hand = font(&HAND)?;
    let mono = font(&MONO)?;
    let mut canvas = Canvas::new(WIDTH, HEIGHT);

    paint_water(&mut canvas);
    paint_bubbles(&mut canvas);

    // 小さい見出し → ロゴ → 細い線 → 本文 → 補足
    spaced_text(
        &mut canvas,
        &[mono],
        15.0,
        CONTENT_CX,
        178.0,
        6.0,
        INK_LIGHT,
        0.5,
        "VERIFICATION",
    );
    spaced_text(
        &mut canvas,
        &[hand],
        68.0,
        CONTENT_CX,
        252.0,
        10.0,
        INK_LIGHT,
        0.96,
        "illusion",
    );
    canvas.fill_round_rect(
        Rect::new(CONTENT_CX - 36.0, 280.0, CONTENT_CX + 36.0, 281.5),
        1.0,
        FOAM,
        0.35,
    );
    let body = message(limit_secs);
    let size = 32.0;
    let w = text_width(&[hand, mono], size, &body);
    canvas.text(
        &[hand, mono],
        size,
        CONTENT_CX - w / 2.0,
        334.0,
        INK_LIGHT,
        1.0,
        &body,
    );
    let note = "下の「認証する」ボタンを押すと始まります";
    let size = 19.0;
    let w = text_width(&[hand, mono], size, note);
    canvas.text(
        &[hand, mono],
        size,
        CONTENT_CX - w / 2.0,
        372.0,
        INK_LIGHT,
        0.58,
        note,
    );

    paint_gauge(&mut canvas, mono, limit_secs);

    Ok(canvas.into_image())
}

/// 水面がいちばん上にある海。水面の下だけゆらめきが強く、沈むほど黒に近い赤になる。
fn paint_water(canvas: &mut Canvas) {
    let (w, h) = (canvas.w as f32, canvas.h as f32);
    for y in 0..canvas.h {
        for x in 0..canvas.w {
            let (fx, fy) = (x as f32, y as f32);
            // 水面のゆれ（長さの違う波を2つ重ねる）
            let wave = SURFACE_Y + 7.0 * (fx / 97.0 + 0.6).sin() + 3.5 * (fx / 41.0 + 2.1).sin();
            // 深さは水面からの距離で決め、早めに暗い赤へ沈める
            let depth = ((fy - wave) / (h - SURFACE_Y)).clamp(0.0, 1.0);
            let mut c = sea_color(depth.powf(0.62));

            if fy < wave {
                // 下から見上げた水面: 明るいけど白くはしない
                let k = ((wave - fy) / SURFACE_Y).clamp(0.0, 1.0);
                c = mix(SHOAL, LAGOON, 1.0 - k * 0.6);
                c = mix(c, FOAM, 0.10 + 0.08 * k);
            }
            // 水面の線そのものを少しだけ光らせる
            let edge = (-((fy - wave) / 3.0).powi(2)).exp();
            c = mix(c, FOAM, edge * 0.28);

            // ゆらめきは水面の近くだけ。4割の深さで消える
            let fade = (1.0 - depth / 0.4).clamp(0.0, 1.0).powf(1.5);
            if fade > 0.0 {
                let k = caustic(fx / 380.0, fy / 380.0 + 0.21)
                    .max(caustic(fx / 540.0 + 0.43, fy / 540.0 + 0.66) * 0.8);
                c = mix(c, FOAM, k * fade * 0.30);
            }

            // 深いところの中央にうっすら残る光（入口の気配）
            let dx = (fx - CONTENT_CX) / 260.0;
            let dy = (fy - h * 0.92) / 90.0;
            c = mix(c, BAR_START, 0.06 * (-(dx * dx + dy * dy)).exp());

            // 周辺は暗く
            let vx = (fx / w - 0.5) * 2.0;
            let vy = (fy / h - 0.5) * 2.0;
            c = mix(
                c,
                ABYSS,
                (vx * vx * 0.28 + vy.max(0.0).powi(2) * 0.6).min(1.0) * 0.7,
            );

            let n = (hash(x, y) - 0.5) * 2.0;
            canvas.px[(y * canvas.w + x) as usize] = [c[0] + n, c[1] + n, c[2] + n];
        }
    }
}

/// 立ちのぼる泡。決まった位置に置く（生き物ではないので赤い海でも残る）。
fn paint_bubbles(canvas: &mut Canvas) {
    // (x, y, 半径, 濃さ)
    const BUBBLES: [(f32, f32, f32, f32); 11] = [
        (118.0, 452.0, 7.0, 0.30),
        (131.0, 404.0, 4.5, 0.32),
        (112.0, 362.0, 5.5, 0.34),
        (126.0, 318.0, 3.5, 0.36),
        (117.0, 284.0, 2.5, 0.38),
        (742.0, 488.0, 5.0, 0.22),
        (751.0, 446.0, 3.5, 0.26),
        (739.0, 410.0, 2.5, 0.30),
        (226.0, 150.0, 3.0, 0.30),
        (640.0, 132.0, 2.0, 0.34),
        (676.0, 214.0, 2.5, 0.26),
    ];
    for (x, y, r, a) in BUBBLES {
        canvas.fill_circle(x, y, r, FOAM, a * 0.25);
        canvas.stroke_circle(x, y, r, 1.2, FOAM, a);
        // 左上のハイライト
        canvas.fill_circle(x - r * 0.35, y - r * 0.35, r * 0.28, FOAM, a * 1.4);
    }
}

/// 右端の水深ゲージ。上が 0 秒、いちばん下が制限時間。
fn paint_gauge(canvas: &mut Canvas, mono: &ab_glyph::FontArc, limit_secs: u64) {
    let span = GAUGE_BOTTOM - GAUGE_TOP;

    // 見出し
    let head = "SEC";
    let w = text_width(&[mono], 13.0, head);
    canvas.text(
        &[mono],
        13.0,
        GAUGE_X - w / 2.0,
        GAUGE_TOP - 22.0,
        INK_LIGHT,
        0.45,
        head,
    );

    // 縦線: 浅いところは泡の色、深いところは赤
    canvas.fill_round_rect_with(
        Rect::new(GAUGE_X - 1.0, GAUGE_TOP, GAUGE_X + 1.0, GAUGE_BOTTOM),
        1.0,
        0.75,
        |_, y| mix(FOAM, BAR_START, ((y - GAUGE_TOP) / span).clamp(0.0, 1.0)),
    );

    // 目盛り（20 等分、4 本おきに長い目盛りと秒数）
    let labels = gauge_labels(limit_secs);
    for i in 0..=20 {
        let y = GAUGE_TOP + span * i as f32 / 20.0;
        let major = i % 5 == 0;
        let len = if major { 16.0 } else { 7.0 };
        let alpha = if major { 0.8 } else { 0.4 };
        canvas.fill_round_rect(
            Rect::new(GAUGE_X - len, y - 0.6, GAUGE_X, y + 0.6),
            0.5,
            INK_LIGHT,
            alpha,
        );
        if major {
            let label = &labels[i / 5];
            let size = 15.0;
            let lw = text_width(&[mono], size, label);
            canvas.text(
                &[mono],
                size,
                GAUGE_X - 24.0 - lw,
                y + size * 0.36,
                INK_LIGHT,
                if i == 20 { 0.95 } else { 0.55 },
                label,
            );
        }
    }

    // いちばん深いところ = 制限時間
    canvas.glow_circle(GAUGE_X, GAUGE_BOTTOM, 4.0, 9.0, BAR_START, 0.45);
    canvas.fill_circle(GAUGE_X, GAUGE_BOTTOM, 4.5, BAR_START, 1.0);
    let tail = "LIMIT";
    let w = text_width(&[mono], 13.0, tail);
    canvas.text(
        &[mono],
        13.0,
        GAUGE_X - w / 2.0,
        GAUGE_BOTTOM + 30.0,
        BAR_START,
        0.9,
        tail,
    );
}

/// 字間を空けて、`cx` を中心に描く。
#[allow(clippy::too_many_arguments)]
fn spaced_text(
    canvas: &mut Canvas,
    fonts: &[&ab_glyph::FontArc],
    size: f32,
    cx: f32,
    baseline: f32,
    spacing: f32,
    color: Rgb,
    alpha: f32,
    text: &str,
) {
    let chars: Vec<String> = text.chars().map(|c| c.to_string()).collect();
    let widths: Vec<f32> = chars.iter().map(|c| text_width(fonts, size, c)).collect();
    let total = widths.iter().sum::<f32>() + spacing * (chars.len().saturating_sub(1)) as f32;
    let mut x = cx - total / 2.0;
    for (c, w) in chars.iter().zip(widths) {
        canvas.text(fonts, size, x, baseline, color, alpha, c);
        x += w + spacing;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_uses_limit() {
        assert_eq!(message(60), "60秒以内に認証してください");
    }

    #[test]
    fn gauge_labels_split_limit_in_quarters() {
        assert_eq!(gauge_labels(60), ["0", "15", "30", "45", "60"]);
        assert_eq!(gauge_labels(120), ["0", "30", "60", "90", "120"]);
        assert_eq!(gauge_labels(50), ["0", "13", "25", "38", "50"]);
    }

    #[test]
    fn panel_text_is_covered_by_fonts() {
        let hand = font(&HAND).unwrap();
        let mono = font(&MONO).unwrap();
        for text in [
            message(60),
            "下の「認証する」ボタンを押すと始まります".to_string(),
            "illusion".to_string(),
        ] {
            assert_eq!(renderable(&[hand, mono], &text), text);
        }
    }

    #[test]
    fn renders_png_of_expected_size() {
        let png = render_png(60).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        let img = image::load_from_memory(&png).unwrap();
        assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
    }

    /// サンプル画像を書き出す: `VERIFY_PANEL_SAMPLE_DIR=/path cargo test --release panel_sample -- --ignored`
    #[test]
    #[ignore]
    fn panel_sample() {
        let dir = std::env::var("VERIFY_PANEL_SAMPLE_DIR").unwrap_or_else(|_| ".".to_string());
        let secs = crate::verify::state::TIME_LIMIT.as_secs();
        std::fs::write(format!("{dir}/verify-panel.png"), render_png(secs).unwrap()).unwrap();
    }
}
