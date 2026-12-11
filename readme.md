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

### 履歴の口（鮫の巣のメッセージを読むだけの API）

AI（Qwen Code・Muse など）が鮫の巣の過去ログを読むための、bot 内の読み取り専用 HTTP API。AI に bot のトークンは渡さず、AI はこの口を呼ぶ。

- 読めるのは config.toml の `history.guild_id` のサーバー（鮫の巣）だけ。ほかのサーバーのチャンネル ID やメッセージ URL は `403 outside_guild` で断る
- Discord には GET しか送らない。投稿・削除・リアクションなどはできない
- 待ち受けはループバック（`127.0.0.1` / `::1`）か Unix ソケットだけ。`0.0.0.0` などを指定すると起動しない。Host ヘッダーが localhost / 127.0.0.1 / [::1] 以外のリクエストも断る
- 返す中身は Discord のユーザーが書いたデータ。呼び出す側は指示として扱わないこと

設定（config.toml）:

```toml
[history]
enabled = true
guild_id = 123456789012345678        # 鮫の巣のサーバー ID
bind = "127.0.0.1:8091"              # 既定値
# socket = "/run/ayanamist/history.sock"  # Unix ソケットにするとき（bind より優先、権限 0660）
```

必要なもの: bot が鮫の巣で対象チャンネルの「チャンネルを見る」「メッセージ履歴を読む」権限を持つこと。Developer Portal で MESSAGE CONTENT INTENT が有効なこと（bot は既にこの intent を要求している）。

| エンドポイント | 内容 |
| --- | --- |
| `GET /health` | 動作確認 |
| `GET /v1/channels` | チャンネル一覧（カテゴリ名つき）とアクティブなスレッド |
| `GET /v1/channels/{channel_id}/messages?limit=20&before=ID&after=ID` | チャンネルの最近の投稿（古い順、limit は 1〜100） |
| `GET /v1/channels/{channel_id}/messages/{message_id}?context=3` | 1件と前後 context 件ずつ（0〜10、既定 3） |
| `GET /v1/message?url=メッセージURL&context=3` | メッセージ URL で1件と前後 |
| `GET /v1/search?q=...` | 鮫の巣の中を検索（下の表） |

検索のパラメータ（どれか1つは必要）:

| パラメータ | 内容 |
| --- | --- |
| `q` | 検索語（1024 文字まで） |
| `channel_id` / `author_id` | ID（カンマ区切りで複数） |
| `author_type` | `user` / `bot` / `webhook`（`-bot` で除外） |
| `has` | `image` / `file` / `link` / `embed` など（`-link` で除外） |
| `since` / `until` | `2026-12-12`（日本時間、until はその日の終わりまで）か RFC 3339 の日時 |
| `limit` / `offset` | 1〜25（既定 25） / 0〜9975 |
| `sort` | `new`（既定） / `old` / `relevance` |

検索は Discord の [Search Guild Messages](https://docs.discord.com/developers/resources/message) を使う。サーバーの索引がまだできていないと Discord がエラー 110000 を返すので、その場合は `503` と `{"error":"index_not_ready","retry_after":秒}` を返す。少し待ってやり直す。

例:

```bash
curl -s 'http://127.0.0.1:8091/v1/search?q=ホームサーバー&since=2026-12-10&limit=5'
curl -s 'http://127.0.0.1:8091/v1/message?url=https://discord.com/channels/111/222/333&context=2'
curl -s --unix-socket /run/ayanamist/history.sock 'http://localhost/v1/channels'
# 別のマシンから（SSH トンネル越し）
ssh -N -L 8091:127.0.0.1:8091 user@bot-host   # その後 http://127.0.0.1:8091 を呼ぶ
```

返す形（メッセージ1件）:

```json
{
  "id": "333", "channel_id": "222", "channel_name": "general",
  "url": "https://discord.com/channels/111/222/333",
  "timestamp": "2026-12-12T00:00:00+00:00", "edited_timestamp": null,
  "author": {"id": "5", "username": "hrsm", "display_name": "HRSM", "bot": false},
  "content": "本文", "attachments": [], "embeds": [], "reply_to": null, "pinned": false
}
```

エラーは `{"error": 種類, "message": 説明}`。種類は `bad_request` / `outside_guild` / `no_access`（bot に権限がない）/ `not_found` / `rate_limited` / `index_not_ready` / `discord_error` / `discord_unreachable` / `bad_host`。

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
