use crate::Error;
use ab_glyph::{FontArc, PxScale};
use image::{DynamicImage, Rgba, RgbaImage};
use imageproc::drawing::{draw_line_segment_mut, draw_text_mut};
use imageproc::geometric_transformations::{Interpolation, rotate_about_center};
use rand::Rng;
use std::sync::LazyLock;

/// 出題画像の大きさ。スマホでも読めるように、横長すぎない形で文字を大きく描く。
pub const IMAGE_WIDTH: u32 = 420;
pub const IMAGE_HEIGHT: u32 = 300;
/// 1文字ぶんの送り幅とタイルの大きさ。
const CELL_WIDTH: u32 = 124;
const TILE: u32 = 210;
const MAX_ROTATION_DEG: f32 = 18.0;
const OP_ROTATION_DEG: f32 = 5.0;

/// 掛け算の記号。
pub const TIMES: char = '×';
/// 引き算の記号（ハイフンより長くて見分けやすい）。
pub const MINUS: char = '−';

// 赤い海の色（背景は泡の色、文字は深い赤）
const BACKGROUND: Rgba<u8> = Rgba([0xf8, 0xec, 0xea, 255]);
const GLYPH_COLORS: [[u8; 3]; 4] = [
    [0x22, 0x06, 0x0f],
    [0x38, 0x0a, 0x15],
    [0x56, 0x11, 0x24],
    [0x72, 0x1a, 0x2b],
];

static FONT: LazyLock<Result<FontArc, String>> = LazyLock::new(|| {
    FontArc::try_from_slice(include_bytes!("../../assets/fonts/SpaceMono-Bold.ttf"))
        .map_err(|e| e.to_string())
});

fn font() -> Result<&'static FontArc, Error> {
    match &*FONT {
        Ok(f) => Ok(f),
        Err(e) => Err(format!("フォントの読み込みに失敗: {e}").into()),
    }
}

/// 出題。`expr` を画像にして、`answer` を数字で答えてもらう。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub expr: String,
    pub answer: u32,
}

/// 1桁どうしの足し算・引き算（答えは正）・掛け算をランダムに作る。
pub fn generate_problem<R: Rng>(rng: &mut R) -> Problem {
    match rng.gen_range(0..3) {
        0 => {
            let (a, b) = (rng.gen_range(1..=9u32), rng.gen_range(1..=9u32));
            Problem {
                expr: format!("{a}+{b}"),
                answer: a + b,
            }
        }
        1 => {
            let a = rng.gen_range(2..=9u32);
            let b = rng.gen_range(1..a);
            Problem {
                expr: format!("{a}{MINUS}{b}"),
                answer: a - b,
            }
        }
        _ => {
            let (a, b) = (rng.gen_range(2..=9u32), rng.gen_range(2..=9u32));
            Problem {
                expr: format!("{a}{TIMES}{b}"),
                answer: a * b,
            }
        }
    }
}

/// 式の文字列から CAPTCHA 画像を生成する。乱数はすべて `rng` 由来で決定的。
pub fn render_captcha<R: Rng>(rng: &mut R, expr: &str) -> Result<DynamicImage, Error> {
    let font = font()?;
    let chars: Vec<char> = expr.chars().collect();
    let (width, height) = (IMAGE_WIDTH, IMAGE_HEIGHT);
    let mut canvas = RgbaImage::from_pixel(width, height, BACKGROUND);

    // 文字ごとに回転・サイズ・ベースラインを変えて、真ん中に寄せて合成
    let total = CELL_WIDTH as i64 * chars.len() as i64;
    let mut x = (width as i64 - total) / 2 - (TILE as i64 - CELL_WIDTH as i64) / 2;
    for &c in &chars {
        // 記号はほぼ回さない（× を45度回すと + に見えてしまう）。
        // 元の字形が小さいので少し大きめに描く
        let is_op = !c.is_ascii_digit();
        let (max_rot, size) = if is_op {
            (OP_ROTATION_DEG, 1.3)
        } else {
            (MAX_ROTATION_DEG, 1.0)
        };
        let scale = rng.gen_range(138.0f32..162.0f32) * size;
        let angle = rng.gen_range(-max_rot..=max_rot).to_radians();
        let baseline_jitter = rng.gen_range(-14i64..=14i64);
        let [r, g, b] = GLYPH_COLORS[rng.gen_range(0..GLYPH_COLORS.len())];
        let color = Rgba([r, g, b, 255]);

        // タイルは透明背景の RGBA。RGB だと overlay がアルファ合成せず上書きになり、
        // 送り幅（CELL_WIDTH）をはみ出した前の文字のピクセルが消えてしまう
        let tile = render_glyph_tile(font, c, scale, angle, color);
        // 字形はタイルの上寄りに乗るので、そのぶん下げて縦の真ん中に置く
        let y = (height as i64 - TILE as i64) / 2 + 26 + baseline_jitter;
        image::imageops::overlay(&mut canvas, &tile, x, y);
        x += CELL_WIDTH as i64;
    }

    // 文字を横切る太めの線を2〜3本（細い線だと大きい画像では効かない）
    let line_count = rng.gen_range(2..=3);
    for _ in 0..line_count {
        let shade = rng.gen_range(0x60..0xb0u8);
        let color = Rgba([shade, shade / 4, shade / 3, 255]);
        let from = (
            rng.gen_range(0.0..width as f32 * 0.3),
            rng.gen_range(0.0..height as f32),
        );
        let to = (
            rng.gen_range(width as f32 * 0.7..width as f32),
            rng.gen_range(0.0..height as f32),
        );
        for d in -1..=1 {
            let d = d as f32;
            draw_line_segment_mut(&mut canvas, (from.0, from.1 + d), (to.0, to.1 + d), color);
        }
    }

    // ノイズ点
    let noise_count = (width * height) / 50;
    for _ in 0..noise_count {
        let px = rng.gen_range(0..width);
        let py = rng.gen_range(0..height);
        let shade = rng.gen_range(0x40..=0xd0u8);
        canvas.put_pixel(px, py, Rgba([shade, shade / 3, shade / 3, 255]));
    }

    // 画像全体に正弦波の歪み
    let amplitude = rng.gen_range(8.0f32..13.0f32);
    let wavelength = rng.gen_range(130.0f32..200.0f32);
    let mut warped = RgbaImage::from_pixel(width, height, BACKGROUND);
    for y in 0..height {
        for x in 0..width {
            let src_y = (y as f32
                + amplitude * (std::f32::consts::TAU * x as f32 / wavelength).sin())
            .round() as i64;
            if (0..height as i64).contains(&src_y) {
                let p = canvas.get_pixel(x, src_y as u32);
                warped.put_pixel(x, y, *p);
            }
        }
    }

    Ok(DynamicImage::ImageRgba8(warped))
}

/// 1文字分のタイルを透明背景で描画して回転させる。
fn render_glyph_tile(
    font: &FontArc,
    c: char,
    scale: f32,
    angle: f32,
    color: Rgba<u8>,
) -> RgbaImage {
    let mut tile = RgbaImage::from_pixel(TILE, TILE, Rgba([0, 0, 0, 0]));
    draw_text_mut(
        &mut tile,
        color,
        (TILE as f32 * 0.2) as i32,
        (TILE as f32 * 0.02) as i32,
        PxScale::from(scale),
        font,
        &c.to_string(),
    );
    rotate_about_center(&tile, angle, Interpolation::Bilinear, Rgba([0, 0, 0, 0]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ab_glyph::Font;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    #[test]
    fn generated_problems_are_small_and_correct() {
        let mut rng = StdRng::seed_from_u64(1);
        let mut seen = [false; 3];
        for _ in 0..500 {
            let p = generate_problem(&mut rng);
            let chars: Vec<char> = p.expr.chars().collect();
            assert_eq!(chars.len(), 3, "{}", p.expr);
            let a = chars[0].to_digit(10).unwrap();
            let b = chars[2].to_digit(10).unwrap();
            let expected = match chars[1] {
                '+' => {
                    seen[0] = true;
                    a + b
                }
                MINUS => {
                    seen[1] = true;
                    a - b
                }
                TIMES => {
                    seen[2] = true;
                    a * b
                }
                op => panic!("unexpected op {op}"),
            };
            assert_eq!(p.answer, expected, "{}", p.expr);
            assert!((1..=81).contains(&p.answer));
        }
        assert_eq!(seen, [true; 3]);
    }

    #[test]
    fn font_has_every_glyph() {
        let f = font().unwrap();
        for c in "0123456789+".chars().chain([MINUS, TIMES]) {
            assert_ne!(f.glyph_id(c).0, 0, "{c} が無い");
        }
    }

    #[test]
    fn render_is_deterministic_for_same_seed() {
        let first = render_captcha(&mut StdRng::seed_from_u64(123), "4×7")
            .unwrap()
            .to_rgb8();
        let second = render_captcha(&mut StdRng::seed_from_u64(123), "4×7")
            .unwrap()
            .to_rgb8();
        assert_eq!(first.as_raw(), second.as_raw());
    }

    #[test]
    fn render_differs_for_different_seeds() {
        let first = render_captcha(&mut StdRng::seed_from_u64(1), "4×7")
            .unwrap()
            .to_rgb8();
        let second = render_captcha(&mut StdRng::seed_from_u64(2), "4×7")
            .unwrap()
            .to_rgb8();
        assert_ne!(first.as_raw(), second.as_raw());
    }

    #[test]
    fn render_has_fixed_size() {
        let img = render_captcha(&mut StdRng::seed_from_u64(5), "8−3").unwrap();
        assert_eq!((img.width(), img.height()), (IMAGE_WIDTH, IMAGE_HEIGHT));
    }

    #[test]
    fn glyph_tile_has_transparent_background() {
        // overlay でのアルファ合成が機能するには、タイルの背景が透明（alpha=0）でなければならない
        let tile = render_glyph_tile(font().unwrap(), '4', 150.0, 0.0, Rgba([0, 0, 0, 255]));
        assert_eq!(tile.get_pixel(0, 0)[3], 0);
    }

    /// サンプル画像を書き出す: `CAPTCHA_SAMPLE_DIR=/path cargo test --release captcha_samples -- --ignored`
    #[test]
    #[ignore]
    fn captcha_samples() {
        let dir = std::env::var("CAPTCHA_SAMPLE_DIR").unwrap_or_else(|_| ".".to_string());
        let exprs = ["6×8".to_string(), "9+4".to_string(), format!("8{MINUS}3")];
        for (seed, expr) in exprs.iter().enumerate() {
            let mut rng = StdRng::seed_from_u64(seed as u64);
            let img = render_captcha(&mut rng, expr).unwrap().to_rgb8();
            img.save(format!("{dir}/captcha-{seed}.png")).unwrap();
        }
    }
}
