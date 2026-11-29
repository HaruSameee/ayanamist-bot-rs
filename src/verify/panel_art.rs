//! 認証パネルの固定画像（assets/verify/panel.png）を描くコード。
//!
//! bot の実行時には使わない（画像はリポジトリに入れたものをそのまま送る）。
//! 絵を直したいときはここを変えて、次で画像を書き出し直す:
//! `cargo test --release write_verify_panel -- --ignored`
//!
//! レベルカードと同じ赤い海。上が水面で、下に行くほど暗い海に沈んでいく。
//! 秒数のように変わりうる文字は画像に入れない（埋め込みの本文に出す）。

use crate::Error;
use crate::ocean::*;
use crate::verify::panel::{HEIGHT, WIDTH};
use image::{DynamicImage, ImageFormat};
use std::io::Cursor;

/// 水面のゆれの中心の高さ。
const SURFACE_Y: f32 = 46.0;
/// 文字を並べる中心。
const CONTENT_CX: f32 = WIDTH as f32 / 2.0;

pub fn render_png() -> Result<Vec<u8>, Error> {
    let hand = font(&HAND)?;
    let mono = font(&MONO)?;
    let mut canvas = Canvas::new(WIDTH, HEIGHT);

    paint_water(&mut canvas);
    paint_bubbles(&mut canvas);

    spaced_text(
        &mut canvas,
        &[mono],
        15.0,
        CONTENT_CX,
        206.0,
        6.0,
        INK_LIGHT,
        0.5,
        "VERIFICATION",
    );
    spaced_text(
        &mut canvas,
        &[hand],
        72.0,
        CONTENT_CX,
        284.0,
        11.0,
        INK_LIGHT,
        0.96,
        "illusion",
    );
    canvas.fill_round_rect(
        Rect::new(CONTENT_CX - 36.0, 314.0, CONTENT_CX + 36.0, 315.5),
        1.0,
        FOAM,
        0.35,
    );
    let note = "下の「認証する」ボタンを押すと始まります";
    let size = 20.0;
    let w = text_width(&[hand, mono], size, note);
    canvas.text(
        &[hand, mono],
        size,
        CONTENT_CX - w / 2.0,
        358.0,
        INK_LIGHT,
        0.62,
        note,
    );

    let rgb = DynamicImage::ImageRgba8(canvas.into_image()).to_rgb8();
    let mut buf = Cursor::new(Vec::new());
    rgb.write_to(&mut buf, ImageFormat::Png)?;
    Ok(buf.into_inner())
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
        (842.0, 488.0, 5.0, 0.22),
        (851.0, 446.0, 3.5, 0.26),
        (839.0, 410.0, 2.5, 0.30),
        (226.0, 150.0, 3.0, 0.30),
        (640.0, 132.0, 2.0, 0.34),
        (676.0, 214.0, 2.5, 0.26),
    ];
    for (x, y, r, a) in BUBBLES {
        canvas.fill_circle(x, y, r, FOAM, a * 0.25);
        stroke_circle(canvas, x, y, r, 1.2, FOAM, a);
        // 左上のハイライト
        canvas.fill_circle(x - r * 0.35, y - r * 0.35, r * 0.28, FOAM, a * 1.4);
    }
}

/// 円の輪郭（内側 `width` ぶん）。
#[allow(clippy::too_many_arguments)]
fn stroke_circle(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    r: f32,
    width: f32,
    color: Rgb,
    alpha: f32,
) {
    let (bx0, by0, bx1, by1) =
        canvas.bounds(cx - r - 1.0, cy - r - 1.0, cx + r + 1.0, cy + r + 1.0);
    for y in by0..=by1 {
        for x in bx0..=bx1 {
            let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0) - (0.5 - (d + width)).clamp(0.0, 1.0);
            if cov > 0.0 {
                canvas.blend(x, y, color, cov * alpha);
            }
        }
    }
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

#[test]
fn panel_text_is_covered_by_fonts() {
    let hand = font(&HAND).unwrap();
    let mono = font(&MONO).unwrap();
    for text in [
        "下の「認証する」ボタンを押すと始まります",
        "illusion",
        "VERIFICATION",
    ] {
        assert_eq!(renderable(&[hand, mono], text), text);
    }
}

/// 固定画像を書き出し直す: `cargo test --release write_verify_panel -- --ignored`
#[test]
#[ignore]
fn write_verify_panel() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/verify/panel.png");
    std::fs::write(path, render_png().unwrap()).unwrap();
}
