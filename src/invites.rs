pub mod command;
pub mod handler;

use crate::db::InviteCounts;
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// guild_settings 上のモジュール名。
pub const MODULE: &str = "invites";

/// 招待機能の設定。Dashboard の guild_settings で管理する。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InviteSettings {
    pub enabled: bool,
    /// 参加ログの送信先。None なら greeter のチャンネルにも出さない（参加ログ自体を無効化）。
    pub join_log_channel_id: Option<u64>,
    /// 退出ログの送信先。
    pub leave_log_channel_id: Option<u64>,
    pub join_message: String,
    pub leave_message: String,
    /// フェイク判定: アカウント作成からこの日数未満なら fake。
    pub fake_min_account_age_days: i64,
    /// フェイク判定: カスタムアバター未設定なら fake。
    pub fake_require_avatar: bool,
    /// フェイク判定: 自分が作った招待で自分が参加したら fake。
    pub fake_self_invite: bool,
    /// 招待ランク（到達ロール付与）を使うか。
    pub ranks_enabled: bool,
}

impl Default for InviteSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            join_log_channel_id: None,
            leave_log_channel_id: None,
            join_message: "{memberMention} が参加しました。招待者: {inviterName}（招待 {inviteTotalCount} 件）"
                .to_string(),
            leave_message: "{memberName} が退出しました。招待者: {inviterName}".to_string(),
            fake_min_account_age_days: 7,
            fake_require_avatar: false,
            fake_self_invite: true,
            ranks_enabled: true,
        }
    }
}

/// 招待コード1件分のキャッシュ。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CachedInvite {
    pub inviter_id: Option<u64>,
    pub uses: i64,
}

/// 招待コード一覧のメモリキャッシュ。参加時の差分照合に使う。
#[derive(Clone)]
pub struct InviteCache {
    inner: Arc<DashMap<String, CachedInvite>>,
    /// 参加帰属の直列化用。同時参加で招待一覧の差分を取り違えないため、
    /// handle_member_add の帰属処理をこのロックで直列化する。
    pub join_lock: Arc<tokio::sync::Mutex<()>>,
}

impl Default for InviteCache {
    fn default() -> Self {
        Self {
            inner: Arc::new(DashMap::new()),
            join_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }
}

impl InviteCache {
    pub fn get(&self, code: &str) -> Option<CachedInvite> {
        self.inner.get(code).map(|entry| *entry)
    }

    pub fn insert(&self, code: String, invite: CachedInvite) {
        self.inner.insert(code, invite);
    }

    pub fn remove(&self, code: &str) {
        self.inner.remove(code);
    }

    pub fn replace_all(&self, entries: impl IntoIterator<Item = (String, CachedInvite)>) {
        self.inner.clear();
        for (code, invite) in entries {
            self.inner.insert(code, invite);
        }
    }

    /// 最新の招待一覧とキャッシュを比べ、使われた招待を推定する。
    /// uses が増えたものが候補で、候補がちょうど1つのときだけそれを返す。
    ///
    /// 候補が複数あるときは判定不能（None）とする。以前は増分が最大のものを
    /// 選んでいたため、bot が見逃していた古い招待（キャッシュに無く、uses が
    /// 累計値のまま増分扱いになる）に、本当は別の招待で来た参加者を
    /// 付け替えてしまうことがあった。取り違えるより「不明」の方が害が小さい。
    pub fn detect_used(&self, fresh: &[(String, CachedInvite)]) -> Option<(String, CachedInvite)> {
        let mut candidates = fresh.iter().filter(|(code, invite)| {
            let delta = match self.get(code) {
                Some(cached) => invite.uses - cached.uses,
                None => invite.uses,
            };
            delta > 0
        });
        let first = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        Some((first.0.clone(), first.1))
    }
}

/// フェイク招待かどうかを判定する（InviteLogger の無料パラメータ相当）。
pub fn is_fake(
    settings: &InviteSettings,
    account_created_at: i64,
    joined_at: i64,
    has_avatar: bool,
    inviter_id: Option<u64>,
    member_id: u64,
) -> bool {
    if settings.fake_self_invite && inviter_id == Some(member_id) {
        return true;
    }
    if settings.fake_require_avatar && !has_avatar {
        return true;
    }
    if settings.fake_min_account_age_days > 0
        && joined_at - account_created_at < settings.fake_min_account_age_days * 24 * 60 * 60
    {
        return true;
    }
    false
}

/// ログ文面のプレースホルダを置換する。
pub fn render_template(template: &str, vars: &[(&str, String)]) -> String {
    let mut out = template.to_string();
    for (key, value) in vars {
        out = out.replace(&format!("{{{key}}}"), value);
    }
    out
}

/// 参加/退出ログのプレースホルダ一式を作る。
#[allow(clippy::too_many_arguments)]
pub fn log_vars(
    member_name: &str,
    member_id: u64,
    inviter_name: Option<&str>,
    inviter_id: Option<u64>,
    code: Option<&str>,
    counts: &InviteCounts,
    member_count: u64,
    account_created_at: i64,
) -> Vec<(&'static str, String)> {
    vec![
        ("memberName", member_name.to_string()),
        ("memberMention", format!("<@{member_id}>")),
        ("memberId", member_id.to_string()),
        ("inviterName", inviter_name.unwrap_or("不明").to_string()),
        (
            "inviterMention",
            inviter_id.map_or_else(|| "不明".to_string(), |id| format!("<@{id}>")),
        ),
        ("inviteCode", code.unwrap_or("不明").to_string()),
        ("inviteValidCount", counts.valid.to_string()),
        ("inviteFakeCount", counts.fake.to_string()),
        ("inviteBonusCount", counts.bonus.to_string()),
        ("inviteLeaveCount", counts.leaves.to_string()),
        ("inviteTotalCount", counts.total().to_string()),
        ("guildMemberCount", member_count.to_string()),
        ("memberCreatedDate", format!("<t:{account_created_at}:F>")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> InviteSettings {
        InviteSettings::default()
    }

    #[test]
    fn fake_by_account_age() {
        let s = settings();
        let day = 24 * 60 * 60;
        // 作成から3日で参加 → fake（しきい値7日）
        assert!(is_fake(&s, 0, 3 * day, true, Some(1), 2));
        // 作成から30日 → fake ではない
        assert!(!is_fake(&s, 0, 30 * day, true, Some(1), 2));
    }

    #[test]
    fn fake_by_self_invite_and_avatar() {
        let mut s = settings();
        let day = 24 * 60 * 60;
        assert!(is_fake(&s, 0, 30 * day, true, Some(2), 2));
        s.fake_require_avatar = true;
        assert!(is_fake(&s, 0, 30 * day, false, Some(1), 2));
        assert!(!is_fake(&s, 0, 30 * day, true, Some(1), 2));
    }

    #[test]
    fn detect_used_picks_increased_invite() {
        let cache = InviteCache::default();
        cache.insert(
            "a".to_string(),
            CachedInvite {
                inviter_id: Some(1),
                uses: 3,
            },
        );
        cache.insert(
            "b".to_string(),
            CachedInvite {
                inviter_id: Some(2),
                uses: 1,
            },
        );
        let fresh = vec![
            (
                "a".to_string(),
                CachedInvite {
                    inviter_id: Some(1),
                    uses: 3,
                },
            ),
            (
                "b".to_string(),
                CachedInvite {
                    inviter_id: Some(2),
                    uses: 2,
                },
            ),
        ];
        let (code, invite) = cache.detect_used(&fresh).unwrap();
        assert_eq!(code, "b");
        assert_eq!(invite.inviter_id, Some(2));

        // 増分がなければ判定不能
        let fresh_same = vec![(
            "a".to_string(),
            CachedInvite {
                inviter_id: Some(1),
                uses: 3,
            },
        )];
        assert!(cache.detect_used(&fresh_same).is_none());

        // キャッシュにない新規招待で uses > 0 なら候補になる
        let fresh_new = vec![(
            "c".to_string(),
            CachedInvite {
                inviter_id: Some(9),
                uses: 1,
            },
        )];
        assert_eq!(cache.detect_used(&fresh_new).unwrap().0, "c");

        // 候補が複数（キャッシュに無い古い招待と、本当に使われた招待）なら判定不能
        let fresh_ambiguous = vec![
            (
                "a".to_string(),
                CachedInvite {
                    inviter_id: Some(1),
                    uses: 4,
                },
            ),
            (
                "old".to_string(),
                CachedInvite {
                    inviter_id: Some(7),
                    uses: 50,
                },
            ),
        ];
        assert!(cache.detect_used(&fresh_ambiguous).is_none());
    }

    #[test]
    fn render_replaces_placeholders() {
        let out = render_template(
            "{memberName} via {inviterName} ({inviteTotalCount})",
            &[
                ("memberName", "alice".to_string()),
                ("inviterName", "bob".to_string()),
                ("inviteTotalCount", "5".to_string()),
            ],
        );
        assert_eq!(out, "alice via bob (5)");
    }
}
