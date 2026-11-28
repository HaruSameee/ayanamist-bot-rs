-- 招待コードのキャッシュ。参加時に API から取得した一覧と uses を突き合わせて
-- 招待者を判定するため、最後に見た状態を保持する。
CREATE TABLE invite_cache (
    code TEXT PRIMARY KEY,
    guild_id INTEGER NOT NULL,
    inviter_id INTEGER,
    uses INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);

-- 参加ごとの招待帰属。退出時は left_at を入れる（行は残す）。
CREATE TABLE member_invite (
    member_id INTEGER PRIMARY KEY,
    guild_id INTEGER NOT NULL,
    inviter_id INTEGER,
    code TEXT,
    fake INTEGER NOT NULL DEFAULT 0,
    joined_at INTEGER NOT NULL,
    left_at INTEGER
);

CREATE INDEX idx_member_invite_inviter ON member_invite (guild_id, inviter_id);

-- ボーナス招待の台帳（スタッフによる手動の加減算）。
CREATE TABLE invite_bonus (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    guild_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    amount INTEGER NOT NULL,
    reason TEXT,
    author_id INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX idx_invite_bonus_user ON invite_bonus (guild_id, user_id);

-- 招待ランク（valid 招待数の到達で付与するロール）。
CREATE TABLE invite_ranks (
    guild_id INTEGER NOT NULL,
    role_id INTEGER NOT NULL,
    threshold INTEGER NOT NULL,
    PRIMARY KEY (guild_id, role_id)
);
