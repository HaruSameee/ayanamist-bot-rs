-- ロックダウン前の @everyone 上書き状態を保存し、解除時に正確に復元する。
-- prev_allow_bits / prev_deny_bits は上書き全体のビット集合（i64）。
-- had_overwrite = 0 のチャンネルは、解除時に上書きエントリ自体を取り除く。
CREATE TABLE channel_lock_state (
    guild_id INTEGER NOT NULL,
    channel_id INTEGER NOT NULL,
    had_overwrite INTEGER NOT NULL,
    prev_allow_bits INTEGER NOT NULL,
    prev_deny_bits INTEGER NOT NULL,
    PRIMARY KEY (guild_id, channel_id)
);
