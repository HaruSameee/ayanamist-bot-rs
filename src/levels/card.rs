//! レベルカード画像を描く。
//!
//! 見た目は aynm.dev/hrsm の「赤い海」に合わせている: 夜の海なので光の筋は無く、
//! 水面のゆらめき（コースティクス）だけが浅いところに残り、深くなるほど黒に近い赤になる。
//! 生き物はいない（赤い海ではサメも小魚も消える）。色はサイトの CSS トークンと同じ値。

use crate::Error;
use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont, point};
use image::{DynamicImage, ImageFormat, RgbaImage, imageops};
use std::io::Cursor;
use std::sync::LazyLock;

pub const WIDTH: u32 = 1000;
pub const HEIGHT: u32 = 300;

type Rgb = [f32; 3];

const fn hex(v: u32) -> Rgb {
    [
        ((v >> 16) & 0xff) as f32,
        ((v >> 8) & 0xff) as f32,
        (v & 0xff) as f32,
    ]
}

// aynm.dev/hrsm の .ocean[data-sea="red"] のトークン
const SHOAL: Rgb = hex(0xb5404a);
const LAGOON: Rgb = hex(0x8f2535);
const REEF: Rgb = hex(0x721a2b);
const CURRENT: Rgb = hex(0x561124);
const TRENCH: Rgb = hex(0x380a15);
const DUSK: Rgb = hex(0x22060f);
const ABYSS: Rgb = hex(0x12030a);
/// 夜空の下で使っている明るい文字色。
const INK_LIGHT: Rgb = hex(0xf1e6e8);
const FOAM: Rgb = hex(0xf8ecea);
/// 進捗バーの左端。泡の色を赤に寄せたもの。
const BAR_START: Rgb = hex(0xe0808c);

static HAND: LazyLock<Result<FontArc, String>> = LazyLock::new(|| {
    FontArc::try_from_slice(include_bytes!("../../assets/fonts/KleeOne-SemiBold.ttf"))
        .map_err(|e| e.to_string())
});
static MONO: LazyLock<Result<FontArc, String>> = LazyLock::new(|| {
    FontArc::try_from_slice(include_bytes!("../../assets/fonts/DMMono-Medium.ttf"))
        .map_err(|e| e.to_string())
});

fn font(cell: &'static LazyLock<Result<FontArc, String>>) -> Result<&'static FontArc, Error> {
    match &**cell {
        Ok(f) => Ok(f),
        Err(e) => Err(format!("フォントの読み込みに失敗: {e}").into()),
    }
}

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

/// どのフォントにも無い文字（絵文字など）を落とす。豆腐を出さないため。
fn renderable(fonts: &[&FontArc], text: &str) -> String {
    text.chars()
        .filter(|c| c.is_whitespace() || fonts.iter().any(|f| f.glyph_id(*c).0 != 0))
        .collect()
}

/// 文字ごとに、その文字を持つ最初のフォントを選ぶ。
fn pick<'a>(fonts: &[&'a FontArc], c: char) -> Option<(usize, &'a FontArc, GlyphId)> {
    fonts.iter().enumerate().find_map(|(i, f)| {
        let id = f.glyph_id(c);
        (id.0 != 0).then_some((i, *f, id))
    })
}

fn text_width(fonts: &[&FontArc], size: f32, text: &str) -> f32 {
    let mut x = 0.0;
    let mut prev: Option<(usize, GlyphId)> = None;
    for c in text.chars() {
        let Some((i, f, id)) = pick(fonts, c) else {
            continue;
        };
        let scaled = f.as_scaled(PxScale::from(size));
        if let Some((pi, pid)) = prev
            && pi == i
        {
            x += scaled.kern(pid, id);
        }
        x += scaled.h_advance(id);
        prev = Some((i, id));
    }
    x
}

/// `max` に収まらなければ末尾を … にして縮める。
fn ellipsize(fonts: &[&FontArc], size: f32, text: &str, max: f32) -> String {
    if text_width(fonts, size, text) <= max {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate: String = chars.iter().collect::<String>().trim_end().to_string() + "…";
        if text_width(fonts, size, &candidate) <= max {
            return candidate;
        }
    }
    "…".to_string()
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// 深さ（0=上端, 1=下端）での海の色。10m あたりからすぐ深い赤に入る。
fn sea_color(t: f32) -> Rgb {
    const STOPS: [(f32, Rgb); 6] = [
        (0.0, SHOAL),
        (0.16, LAGOON),
        (0.38, REEF),
        (0.62, CURRENT),
        (0.86, TRENCH),
        (1.0, DUSK),
    ];
    let t = t.clamp(0.0, 1.0);
    for pair in STOPS.windows(2) {
        let (t0, c0) = pair[0];
        let (t1, c1) = pair[1];
        if t <= t1 {
            return mix(c0, c1, (t - t0) / (t1 - t0));
        }
    }
    DUSK
}

/// 水面のゆらめき（コースティクス）。明るい網目ほど 1 に近い。
/// よく知られた「tileable water caustic」のやり方を静止画用にしたもの。
fn caustic(u: f32, v: f32) -> f32 {
    use std::f32::consts::TAU;
    const TIME: f32 = 11.0;
    const INTENSITY: f32 = 0.005;
    let px = (u * TAU).rem_euclid(TAU) - 250.0;
    let py = (v * TAU).rem_euclid(TAU) - 250.0;
    let (mut ix, mut iy) = (px, py);
    let mut c = 1.0;
    for n in 0..5 {
        let t = TIME * (1.0 - 3.5 / (n as f32 + 1.0));
        let nx = px + (t - ix).cos() + (t + iy).sin();
        let ny = py + (t - iy).sin() + (t + ix).cos();
        ix = nx;
        iy = ny;
        let a = px / ((ix + t).sin() / INTENSITY);
        let b = py / ((iy + t).cos() / INTENSITY);
        c += 1.0 / (a * a + b * b).sqrt();
    }
    c /= 5.0;
    c = 1.17 - c.powf(1.4);
    c.abs().powf(8.0).min(1.0)
}

/// 決まった座標の小さな乱数（バンディングを消すディザ用）。
fn hash(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0xffff) as f32 / 65535.0
}

#[derive(Debug, Clone, Copy)]
struct Rect {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Rect {
    fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self { x0, y0, x1, y1 }
    }
    fn w(&self) -> f32 {
        self.x1 - self.x0
    }
    fn h(&self) -> f32 {
        self.y1 - self.y0
    }
    /// 角丸四角形までの符号付き距離（内側が負）。
    fn sdf(&self, x: f32, y: f32, r: f32) -> f32 {
        let r = r.min(self.w() / 2.0).min(self.h() / 2.0);
        let cx = (self.x0 + self.x1) / 2.0;
        let cy = (self.y0 + self.y1) / 2.0;
        let qx = (x - cx).abs() - (self.w() / 2.0 - r);
        let qy = (y - cy).abs() - (self.h() / 2.0 - r);
        let outside = qx.max(0.0).hypot(qy.max(0.0));
        let inside = qx.max(qy).min(0.0);
        outside + inside - r
    }
}

/// 不透明な背景に重ねていくだけの簡単なキャンバス（f32 で持ってから最後に丸める）。
struct Canvas {
    w: u32,
    h: u32,
    px: Vec<Rgb>,
}

impl Canvas {
    fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            px: vec![[0.0; 3]; (w * h) as usize],
        }
    }

    fn blend(&mut self, x: i64, y: i64, color: Rgb, alpha: f32) {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 || alpha <= 0.0 {
            return;
        }
        let a = alpha.min(1.0);
        let p = &mut self.px[(y as u32 * self.w + x as u32) as usize];
        *p = mix(*p, color, a);
    }

    fn paint_sea(&mut self) {
        let (w, h) = (self.w as f32, self.h as f32);
        // ぼんやりした光のにじみ（サイトの bokeh）。生き物ではないので赤い海でも残っている
        const BOKEH: [(f32, f32, f32, f32); 5] = [
            (0.58, 0.18, 70.0, 0.07),
            (0.86, 0.32, 46.0, 0.06),
            (0.36, 0.72, 90.0, 0.04),
            (0.95, 0.80, 60.0, 0.035),
            (0.08, 0.30, 55.0, 0.05),
        ];
        for y in 0..self.h {
            let depth = y as f32 / (h - 1.0);
            let base = sea_color(depth);
            // ゆらめきは浅いところだけ。6割の深さで消える
            let shimmer_fade = (1.0 - depth / 0.6).clamp(0.0, 1.0).powf(1.6);
            for x in 0..self.w {
                let mut c = base;
                if shimmer_fade > 0.0 {
                    // 大きさの違う2枚を重ねて、繰り返しを目立たなくする
                    let (fx, fy) = (x as f32, y as f32);
                    let k = caustic(fx / 430.0, fy / 430.0 + 0.13)
                        .max(caustic(fx / 610.0 + 0.37, fy / 610.0 + 0.71) * 0.8);
                    c = mix(c, FOAM, k * shimmer_fade * 0.24);
                }
                for (bx, by, br, ba) in BOKEH {
                    let dx = x as f32 - bx * w;
                    let dy = y as f32 - by * h;
                    let d2 = (dx * dx + dy * dy) / (br * br);
                    if d2 < 9.0 {
                        c = mix(c, hex(0xffb8bf), ba * (-d2).exp());
                    }
                }
                // 周辺は暗く
                let vx = (x as f32 / w - 0.5) * 2.0;
                let vy = (y as f32 / h - 0.5) * 2.0;
                let vignette = (vx * vx * 0.3 + vy * vy * 0.25).min(1.0);
                c = mix(c, ABYSS, vignette * 0.55);
                // ディザ
                let n = (hash(x, y) - 0.5) * 2.0;
                c = [c[0] + n, c[1] + n, c[2] + n];
                self.px[(y * self.w + x) as usize] = c;
            }
        }
    }

    fn bounds(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> (i64, i64, i64, i64) {
        (
            (x0.floor() as i64).max(0),
            (y0.floor() as i64).max(0),
            (x1.ceil() as i64).min(self.w as i64 - 1),
            (y1.ceil() as i64).min(self.h as i64 - 1),
        )
    }

    fn fill_round_rect(&mut self, rect: Rect, r: f32, color: Rgb, alpha: f32) {
        self.fill_round_rect_with(rect, r, alpha, |_, _| color);
    }

    fn fill_round_rect_with(
        &mut self,
        rect: Rect,
        r: f32,
        alpha: f32,
        color: impl Fn(f32, f32) -> Rgb,
    ) {
        let (bx0, by0, bx1, by1) = self.bounds(rect.x0, rect.y0, rect.x1, rect.y1);
        for y in by0..=by1 {
            for x in bx0..=bx1 {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let cov = (0.5 - rect.sdf(fx, fy, r)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color(fx, fy), cov * alpha);
                }
            }
        }
    }

    fn stroke_round_rect(&mut self, rect: Rect, r: f32, width: f32, color: Rgb, alpha: f32) {
        let (bx0, by0, bx1, by1) =
            self.bounds(rect.x0 - 1.0, rect.y0 - 1.0, rect.x1 + 1.0, rect.y1 + 1.0);
        for y in by0..=by1 {
            for x in bx0..=bx1 {
                let d = rect.sdf(x as f32 + 0.5, y as f32 + 0.5, r);
                // 輪郭の内側 width ぶん
                let cov = (0.5 - d).clamp(0.0, 1.0) - (0.5 - (d + width)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, cov * alpha);
                }
            }
        }
    }

    fn glow_round_rect(&mut self, rect: Rect, r: f32, spread: f32, color: Rgb, alpha: f32) {
        let (bx0, by0, bx1, by1) = self.bounds(
            rect.x0 - spread * 3.0,
            rect.y0 - spread * 3.0,
            rect.x1 + spread * 3.0,
            rect.y1 + spread * 3.0,
        );
        for y in by0..=by1 {
            for x in bx0..=bx1 {
                let d = rect.sdf(x as f32 + 0.5, y as f32 + 0.5, r);
                if d > 0.0 {
                    let k = (-(d / spread).powi(2)).exp();
                    self.blend(x, y, color, k * alpha);
                }
            }
        }
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, color: Rgb, alpha: f32) {
        let (bx0, by0, bx1, by1) =
            self.bounds(cx - r - 1.0, cy - r - 1.0, cx + r + 1.0, cy + r + 1.0);
        for y in by0..=by1 {
            for x in bx0..=bx1 {
                let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) - r;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, cov * alpha);
                }
            }
        }
    }

    fn glow_circle(&mut self, cx: f32, cy: f32, r: f32, spread: f32, color: Rgb, alpha: f32) {
        let reach = r + spread * 3.0;
        let (bx0, by0, bx1, by1) = self.bounds(cx - reach, cy - reach, cx + reach, cy + reach);
        for y in by0..=by1 {
            for x in bx0..=bx1 {
                let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) - r;
                if d > 0.0 {
                    self.blend(x, y, color, alpha * (-(d / spread).powi(2)).exp());
                }
            }
        }
    }

    fn draw_avatar(&mut self, avatar: &RgbaImage, cx: f32, cy: f32, r: f32) {
        let size = (r * 2.0).round() as u32;
        let scaled = imageops::resize(avatar, size, size, imageops::FilterType::Lanczos3);
        let ox = (cx - r).round() as i64;
        let oy = (cy - r).round() as i64;
        for (sx, sy, p) in scaled.enumerate_pixels() {
            let (x, y) = (ox + sx as i64, oy + sy as i64);
            let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            let a = cov * p[3] as f32 / 255.0;
            if a > 0.0 {
                self.blend(x, y, [p[0] as f32, p[1] as f32, p[2] as f32], a);
            }
        }
    }

    /// 文字列を描く。`baseline` は文字のベースラインの y。
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        fonts: &[&FontArc],
        size: f32,
        x: f32,
        baseline: f32,
        color: Rgb,
        alpha: f32,
        text: &str,
    ) {
        let mut pen = x;
        let mut prev: Option<(usize, GlyphId)> = None;
        for c in text.chars() {
            let Some((i, f, id)) = pick(fonts, c) else {
                continue;
            };
            let scale = PxScale::from(size);
            let scaled = f.as_scaled(scale);
            if let Some((pi, pid)) = prev
                && pi == i
            {
                pen += scaled.kern(pid, id);
            }
            let glyph = id.with_scale_and_position(scale, point(pen, baseline));
            if let Some(outline) = f.outline_glyph(glyph) {
                let b = outline.px_bounds();
                outline.draw(|gx, gy, cov| {
                    self.blend(
                        b.min.x as i64 + gx as i64,
                        b.min.y as i64 + gy as i64,
                        color,
                        cov * alpha,
                    );
                });
            }
            pen += scaled.h_advance(id);
            prev = Some((i, id));
        }
    }

    /// 右端 `right` に揃えてラベル＋数値を描き、使った左端を返す。
    #[allow(clippy::too_many_arguments)]
    fn stat(
        &mut self,
        font: &FontArc,
        right: f32,
        baseline: f32,
        label: &str,
        value: &str,
        label_size: f32,
        value_size: f32,
    ) -> f32 {
        let vw = text_width(&[font], value_size, value);
        let lw = text_width(&[font], label_size, label);
        let value_x = right - vw;
        let label_x = value_x - 10.0 - lw;
        self.text(
            &[font],
            value_size,
            value_x,
            baseline,
            INK_LIGHT,
            1.0,
            value,
        );
        self.text(
            &[font],
            label_size,
            label_x,
            baseline,
            INK_LIGHT,
            0.6,
            label,
        );
        label_x
    }

    fn into_image(self) -> RgbaImage {
        let mut img = RgbaImage::new(self.w, self.h);
        for (i, p) in self.px.iter().enumerate() {
            let x = i as u32 % self.w;
            let y = i as u32 / self.w;
            img.put_pixel(
                x,
                y,
                image::Rgba([
                    p[0].round().clamp(0.0, 255.0) as u8,
                    p[1].round().clamp(0.0, 255.0) as u8,
                    p[2].round().clamp(0.0, 255.0) as u8,
                    255,
                ]),
            );
        }
        img
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
