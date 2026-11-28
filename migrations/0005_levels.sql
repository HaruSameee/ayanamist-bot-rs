-- ユーザーのXP。last_message_at は発言XPのクールダウン管理に使う。
CREATE TABLE user_xp (
    guild_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    xp INTEGER NOT NULL DEFAULT 0,
    last_message_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (guild_id, user_id)
);

-- レベル到達で付与するロール。
CREATE TABLE level_roles (
    guild_id INTEGER NOT NULL,
    role_id INTEGER NOT NULL,
    level INTEGER NOT NULL,
    PRIMARY KEY (guild_id, role_id)
);
