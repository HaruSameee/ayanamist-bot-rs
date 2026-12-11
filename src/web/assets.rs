//! 管理画面が使う静的ファイル（フォント）。
//!
//! 外部のフォント配信に頼らないよう、バイナリに埋め込んで bot 自身が配信する。
//! M PLUS Rounded 1c は SIL Open Font License 1.1（`assets/fonts/OFL-MPLUSRounded1c.txt`）。

use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

/// 配信するファイル。名前・中身・Content-Type。
const FONT_FILES: &[(&str, &[u8], &str)] = &[
    (
        "MPLUSRounded1c-Regular.woff2",
        include_bytes!("../../assets/fonts/MPLUSRounded1c-Regular.woff2"),
        "font/woff2",
    ),
    (
        "MPLUSRounded1c-Medium.woff2",
        include_bytes!("../../assets/fonts/MPLUSRounded1c-Medium.woff2"),
        "font/woff2",
    ),
    (
        "MPLUSRounded1c-Bold.woff2",
        include_bytes!("../../assets/fonts/MPLUSRounded1c-Bold.woff2"),
        "font/woff2",
    ),
    (
        "OFL-MPLUSRounded1c.txt",
        include_bytes!("../../assets/fonts/OFL-MPLUSRounded1c.txt"),
        "text/plain; charset=utf-8",
    ),
];

/// `@font-face` の定義。`BASE_CSS` の前に置く。
pub const FONT_FACE_CSS: &str = r#"
@font-face { font-family: "M PLUS Rounded 1c"; font-weight: 400; font-display: swap; src: url("/assets/fonts/MPLUSRounded1c-Regular.woff2") format("woff2"); }
@font-face { font-family: "M PLUS Rounded 1c"; font-weight: 500; font-display: swap; src: url("/assets/fonts/MPLUSRounded1c-Medium.woff2") format("woff2"); }
@font-face { font-family: "M PLUS Rounded 1c"; font-weight: 700; font-display: swap; src: url("/assets/fonts/MPLUSRounded1c-Bold.woff2") format("woff2"); }
"#;

fn find(name: &str) -> Option<(&'static [u8], &'static str)> {
    FONT_FILES
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, body, ty)| (*body, *ty))
}

/// `GET /assets/fonts/{name}`。ログイン前の画面でも使うので認証はしない。
pub async fn font(Path(name): Path<String>) -> Response {
    match find(&name) {
        Some((body, ty)) => (
            [
                (header::CONTENT_TYPE, ty),
                (header::CACHE_CONTROL, "public, max-age=604800"),
            ],
            body,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_font_face_points_to_a_served_file() {
        let urls: Vec<&str> = FONT_FACE_CSS
            .split("url(\"/assets/fonts/")
            .skip(1)
            .map(|s| s.split('"').next().unwrap())
            .collect();
        assert_eq!(urls.len(), 3);
        for name in urls {
            let (body, ty) = find(name).expect(name);
            assert_eq!(ty, "font/woff2");
            assert_eq!(&body[..4], b"wOF2", "{name} は woff2 ではない");
        }
    }

    #[test]
    fn license_is_served_and_unknown_names_are_not() {
        let (body, _) = find("OFL-MPLUSRounded1c.txt").unwrap();
        assert!(
            std::str::from_utf8(body)
                .unwrap()
                .contains("SIL OPEN FONT LICENSE")
        );
        assert!(find("../Cargo.toml").is_none());
        assert!(find("missing.woff2").is_none());
    }
}
