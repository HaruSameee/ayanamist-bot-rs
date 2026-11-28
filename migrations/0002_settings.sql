-- 機能ごとの設定をモジュール単位の JSON で保持する。
-- Dashboard から編集し、bot 側はメモリキャッシュ経由で読む。
CREATE TABLE guild_settings (
    guild_id INTEGER NOT NULL,
    module TEXT NOT NULL,
    settings TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (guild_id, module)
);
