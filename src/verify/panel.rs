//! /captcha で設置する認証パネル（「深海の入口」）。
//!
//! 画像は固定（assets/verify/panel.png）。描いたコードは `panel_art`（テスト時だけ入る）。
//! 制限時間の秒数は画像に入れず、埋め込みの本文に `state::TIME_LIMIT` から出す。
//! こうしておけば制限時間を変えても画像とずれない。

/// 画像の大きさ（描くときとテストでだけ使う）。
#[cfg(test)]
pub const WIDTH: u32 = 960;
#[cfg(test)]
pub const HEIGHT: u32 = 540;
pub const FILE_NAME: &str = "verify.png";
pub const PNG: &[u8] = include_bytes!("../../assets/verify/panel.png");

/// パネルの本文。
pub fn message(limit_secs: u64) -> String {
    format!("{limit_secs}秒以内に認証してください")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_uses_limit() {
        assert_eq!(message(60), "60秒以内に認証してください");
    }

    #[test]
    fn bundled_png_has_expected_size() {
        let img = image::load_from_memory(PNG).unwrap();
        assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
    }
}
