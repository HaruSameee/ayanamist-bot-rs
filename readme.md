# Ayanamistbot-rs

Ayanamistbot-tsのRustによる再実装

## Setup

### clone repo
```bash
git clone https://github.com/HaruSameee/ayanamist-bot-rs.git
cd ayanamist-bot-rs
cp config.toml.example config.toml
cargo run
```

### 環境変数

秘密情報は config.toml ではなく環境変数で渡す。

| 変数 | 必須 | 説明 |
| --- | --- | --- |
| `DISCORD_BOT_TOKEN` | ○ | Bot のトークン |
| `DISCORD_CLIENT_ID` | Dashboard 利用時 | OAuth2 のクライアント ID |
| `DISCORD_CLIENT_SECRET` | Dashboard 利用時 | OAuth2 のクライアントシークレット |
| `DASHBOARD_PUBLIC_URL` | Dashboard 利用時 | 公開 URL（例: `https://bot.example.com`）。OAuth のリダイレクト URI は `{DASHBOARD_PUBLIC_URL}/auth/callback` を Discord Developer Portal に登録する |
| `DASHBOARD_SESSION_SECRET` | 任意（推奨） | セッション Cookie の署名鍵（長くランダムな文字列）。未設定だと一時的な鍵が生成され、再起動で全セッションが切れる |
| `DASHBOARD_BIND` | 任意 | 待受アドレス（デフォルトは config.toml の `dashboard.bind`、標準では `127.0.0.1:8080`） |
| `DASHBOARD_OWNER_IDS` | 任意 | サーバーオーナー以外に Dashboard でオーナー扱いするユーザーID（カンマ区切り）。security 設定の保存などオーナー限定の操作を許可する |

Dashboard は config.toml の `dashboard.enabled = true` か `DISCORD_CLIENT_ID` の設定がある場合に、`DISCORD_CLIENT_ID` / `DISCORD_CLIENT_SECRET` / `DASHBOARD_PUBLIC_URL` の3つが揃うと有効になる。ログインはスタッフ以上、設定の書き換えはサーバーオーナーまたは ADMINISTRATOR 権限を持つメンバーだけが行える。

Dashboard のフォント（M PLUS Rounded 1c）は `assets/fonts/` にあり、ビルド時にバイナリへ埋め込まれて `/assets/fonts/` から配信される。外部のフォント配信には通信しない。ライセンスは SIL Open Font License 1.1（`assets/fonts/OFL-MPLUSRounded1c.txt`）。

### 音楽機能の実行時依存

音楽機能（YouTube 再生）を使う場合、bot の実行環境に以下が必要。

| 依存 | 用途 |
| --- | --- |
| `yt-dlp` | YouTube の URL 解決・検索（PATH の通った場所に置く。bot がタイムアウト付きで直接起動する） |
| `deno` | yt-dlp が YouTube の JavaScript チャレンジ解決に使う。無いと format が欠けて再生できないことがある |
| `libopus` | 音声の Opus エンコード（songbird が利用） |

添付ファイルの再生と長さ判定は symphonia で行うため `ffmpeg` は不要。

## TODO
- ~~poise Command と CreateCommand の二重定義解消~~
- pokemonの実装
- ~~proxyの実装~~
    - ~~proxyコマンドの実装~~
    - ~~proxycheckコマンドの実装~~
- ayanamist.jpとの連携(内容未定)
- ~~joinの実装~~
    - 動作確認
- verifyに表示する画像デザインの改良
