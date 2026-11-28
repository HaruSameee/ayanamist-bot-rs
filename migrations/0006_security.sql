-- 隔離中メンバーの記録。saved_roles は付与されていたロールIDの JSON 配列で、
-- 解除時に復元する。
CREATE TABLE quarantine (
    guild_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    saved_roles TEXT NOT NULL,
    reason TEXT,
    author_id INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (guild_id, user_id)
);
