-- モデレーションの全処分を記録する台帳。ケース番号は id をそのまま使う。
CREATE TABLE mod_cases (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    guild_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    moderator_id INTEGER NOT NULL,
    action TEXT NOT NULL,
    reason TEXT,
    points INTEGER NOT NULL DEFAULT 0,
    active INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL
);

CREATE INDEX idx_mod_cases_user ON mod_cases (guild_id, user_id, created_at);
CREATE INDEX idx_mod_cases_guild ON mod_cases (guild_id, created_at);

-- メンバーへのスタッフ用メモ。
CREATE TABLE mod_notes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    guild_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    author_id INTEGER NOT NULL,
    body TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX idx_mod_notes_user ON mod_notes (guild_id, user_id, created_at);
