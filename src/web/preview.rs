//! 見た目の確認用に、代表的な画面を HTML ファイルへ書き出す（テスト専用）。
//!
//! `PREVIEW_DIR=out cargo test web::preview -- --ignored` で実行し、
//! 出てきた HTML をブラウザで開いて確認する。DB や Discord には触れない。

use super::{layout, plain_page, security_form};
use crate::security::SecuritySettings;

fn pages() -> Vec<(&'static str, String)> {
    let home = r#"<div class="card"><h2>状態</h2>
<p>稼働時間: 3日4時間（起動 <span class="muted">1765400000</span>）</p>
<p>対象ギルド: 123456789012345678</p></div>
<div class="card"><h2>集計</h2>
<p>モデレーションケース: 42 件</p>
<p>XP を持つユーザー: 187 人</p>
<p>隔離中メンバー: 1 人</p></div>"#;
    let mut rows = String::new();
    for (i, (name, total, valid, fake)) in [
        ("hrsm", 31, 28, 3),
        ("ayanami", 12, 12, 0),
        ("guest", 4, 2, 2),
    ]
    .iter()
    .enumerate()
    {
        rows.push_str(&format!(
            "<tr><td>{}</td><td>{name}</td><td>{total}</td><td>{valid}</td><td>{fake}</td><td>0</td><td>1</td></tr>",
            i + 1
        ));
    }
    let invites = format!(
        "<table><tr><th>順位</th><th>ユーザー</th><th>合計</th><th>valid</th><th>fake</th><th>bonus</th><th>退出</th></tr>{rows}</table><p><a href=\"#\">前へ</a> / <a href=\"#\">次へ</a></p>"
    );
    let settings = r#"<p class="ok">保存しました。</p>
<div class="card"><h2>levels</h2><p class="muted">メッセージ XP とレベルロールの設定。</p>
<form method="post"><textarea name="json">{
  "enabled": true,
  "message_xp_min": 15,
  "message_xp_max": 25
}</textarea>
<p><button type="submit">保存</button> <button class="subtle" type="button">無効にする</button></p></form></div>
<p class="error">JSON として不正です: expected value at line 1 column 1</p>"#;
    let security = security_form::render_form(&SecuritySettings::default(), "csrf", "");
    vec![
        ("home", layout("ホーム", "hrsm", home)),
        ("invites", layout("招待ランキング", "hrsm", &invites)),
        ("settings", layout("設定: levels", "hrsm", settings)),
        ("security", layout("設定: security", "hrsm", &security)),
        (
            "login",
            plain_page(
                "ayanamist-bot Dashboard",
                r##"<p>Discord でログインしてください。</p><p><a class="button" href="#">Discord でログイン</a></p>"##,
            ),
        ),
    ]
}

#[test]
#[ignore = "見た目の確認用。PREVIEW_DIR を指定して手動で実行する"]
fn write_preview_pages() {
    let dir = std::env::var("PREVIEW_DIR").expect("PREVIEW_DIR を指定してください");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, html) in pages() {
        std::fs::write(format!("{dir}/{name}.html"), html).unwrap();
    }
}
