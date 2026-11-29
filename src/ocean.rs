//! 「赤い海」の絵を描くための共通部品（レベルカードと認証パネルで使う）。
//!
//! 色は aynm.dev/hrsm の .ocean[data-sea="red"] トークンと同じ値。フォントもサイトと揃えている。

use crate::Error;
use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont, point};
use image::{RgbaImage, imageops};
use std::sync::LazyLock;

pub(crate) type Rgb = [f32; 3];

pub(crate) const fn hex(v: u32) -> Rgb {
    [
        ((v >> 16) & 0xff) as f32,
        ((v >> 8) & 0xff) as f32,
        (v & 0xff) as f32,
    ]
}

// aynm.dev/hrsm の .ocean[data-sea="red"] のトークン
pub(crate) const SHOAL: Rgb = hex(0xb5404a);
pub(crate) const LAGOON: Rgb = hex(0x8f2535);
pub(crate) const REEF: Rgb = hex(0x721a2b);
pub(crate) const CURRENT: Rgb = hex(0x561124);
pub(crate) const TRENCH: Rgb = hex(0x380a15);
pub(crate) const DUSK: Rgb = hex(0x22060f);
pub(crate) const ABYSS: Rgb = hex(0x12030a);
/// 夜空の下で使っている明るい文字色。
pub(crate) const INK_LIGHT: Rgb = hex(0xf1e6e8);
pub(crate) const FOAM: Rgb = hex(0xf8ecea);
/// 進捗バーの左端。泡の色を赤に寄せたもの。
pub(crate) const BAR_START: Rgb = hex(0xe0808c);

pub(crate) static HAND: LazyLock<Result<FontArc, String>> = LazyLock::new(|| {
    FontArc::try_from_slice(include_bytes!("../assets/fonts/KleeOne-SemiBold.ttf"))
        .map_err(|e| e.to_string())
});
pub(crate) static MONO: LazyLock<Result<FontArc, String>> = LazyLock::new(|| {
    FontArc::try_from_slice(include_bytes!("../assets/fonts/DMMono-Medium.ttf"))
        .map_err(|e| e.to_string())
});

pub(crate) fn font(
    cell: &'static LazyLock<Result<FontArc, String>>,
) -> Result<&'static FontArc, Error> {
    match &**cell {
        Ok(f) => Ok(f),
        Err(e) => Err(format!("フォントの読み込みに失敗: {e}").into()),
    }
}

/// どのフォントにも無い文字（絵文字など）を落とす。豆腐を出さないため。
pub(crate) fn renderable(fonts: &[&FontArc], text: &str) -> String {
    text.chars()
        .filter(|c| c.is_whitespace() || fonts.iter().any(|f| f.glyph_id(*c).0 != 0))
        .collect()
}

/// 文字ごとに、その文字を持つ最初のフォントを選ぶ。
pub(crate) fn pick<'a>(fonts: &[&'a FontArc], c: char) -> Option<(usize, &'a FontArc, GlyphId)> {
    fonts.iter().enumerate().find_map(|(i, f)| {
        let id = f.glyph_id(c);
        (id.0 != 0).then_some((i, *f, id))
    })
}

pub(crate) fn text_width(fonts: &[&FontArc], size: f32, text: &str) -> f32 {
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
pub(crate) fn ellipsize(fonts: &[&FontArc], size: f32, text: &str, max: f32) -> String {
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

pub(crate) fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// 深さ（0=上端, 1=下端）での海の色。10m あたりからすぐ深い赤に入る。
pub(crate) fn sea_color(t: f32) -> Rgb {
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
pub(crate) fn caustic(u: f32, v: f32) -> f32 {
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
pub(crate) fn hash(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0xffff) as f32 / 65535.0
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Rect {
    pub(crate) x0: f32,
    pub(crate) y0: f32,
    pub(crate) x1: f32,
    pub(crate) y1: f32,
}

impl Rect {
    pub(crate) fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self { x0, y0, x1, y1 }
    }
    pub(crate) fn w(&self) -> f32 {
        self.x1 - self.x0
    }
    pub(crate) fn h(&self) -> f32 {
        self.y1 - self.y0
    }
    /// 角丸四角形までの符号付き距離（内側が負）。
    pub(crate) fn sdf(&self, x: f32, y: f32, r: f32) -> f32 {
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
pub(crate) struct Canvas {
    pub(crate) w: u32,
    pub(crate) h: u32,
    pub(crate) px: Vec<Rgb>,
}

impl Canvas {
    pub(crate) fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            px: vec![[0.0; 3]; (w * h) as usize],
        }
    }

    pub(crate) fn blend(&mut self, x: i64, y: i64, color: Rgb, alpha: f32) {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 || alpha <= 0.0 {
            return;
        }
        let a = alpha.min(1.0);
        let p = &mut self.px[(y as u32 * self.w + x as u32) as usize];
        *p = mix(*p, color, a);
    }

    pub(crate) fn paint_sea(&mut self) {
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

    pub(crate) fn bounds(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> (i64, i64, i64, i64) {
        (
            (x0.floor() as i64).max(0),
            (y0.floor() as i64).max(0),
            (x1.ceil() as i64).min(self.w as i64 - 1),
            (y1.ceil() as i64).min(self.h as i64 - 1),
        )
    }

    pub(crate) fn fill_round_rect(&mut self, rect: Rect, r: f32, color: Rgb, alpha: f32) {
        self.fill_round_rect_with(rect, r, alpha, |_, _| color);
    }

    pub(crate) fn fill_round_rect_with(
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

    pub(crate) fn stroke_round_rect(
        &mut self,
        rect: Rect,
        r: f32,
        width: f32,
        color: Rgb,
        alpha: f32,
    ) {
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

    pub(crate) fn glow_round_rect(
        &mut self,
        rect: Rect,
        r: f32,
        spread: f32,
        color: Rgb,
        alpha: f32,
    ) {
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

    pub(crate) fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, color: Rgb, alpha: f32) {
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

    /// 円の輪郭（内側 `width` ぶん）。
    pub(crate) fn stroke_circle(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        width: f32,
        color: Rgb,
        alpha: f32,
    ) {
        let (bx0, by0, bx1, by1) =
            self.bounds(cx - r - 1.0, cy - r - 1.0, cx + r + 1.0, cy + r + 1.0);
        for y in by0..=by1 {
            for x in bx0..=bx1 {
                let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) - r;
                let cov = (0.5 - d).clamp(0.0, 1.0) - (0.5 - (d + width)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, cov * alpha);
                }
            }
        }
    }

    pub(crate) fn glow_circle(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        spread: f32,
        color: Rgb,
        alpha: f32,
    ) {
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

    pub(crate) fn draw_avatar(&mut self, avatar: &RgbaImage, cx: f32, cy: f32, r: f32) {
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
    pub(crate) fn text(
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
    pub(crate) fn stat(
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

    pub(crate) fn into_image(self) -> RgbaImage {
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
