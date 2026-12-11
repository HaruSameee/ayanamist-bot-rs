pub mod command;
pub mod handler;

use crate::db::InviteCounts;
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;

/// guild_settings 上のモジュール名。
pub const MODULE: &str = "invites";

impl crate::settings::ModuleSettings for InviteSettings {
    const MODULE: &'static str = MODULE;
}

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
    /// 使用回数の上限。0 は無制限か不明（DB から読んだ直後など）。
    pub max_uses: i64,
}

impl CachedInvite {
    /// あと1回の使用で上限に達する（＝次に使われたら Discord が消す）招待か。
    fn one_use_left(&self) -> bool {
        self.max_uses > 0 && self.uses + 1 >= self.max_uses
    }
}

/// 削除イベントで消えた招待を、参加の判定に使うため残しておく秒数。
/// 上限まで使われた招待は消えるので、削除イベントが参加イベントより
/// 先に届いても、その参加の判定でまだ見つけられるようにする。
const DELETED_GRACE_SECS: i64 = 120;

/// 招待コード一覧のメモリキャッシュ。参加時の差分照合に使う。
#[derive(Clone)]
pub struct InviteCache {
    inner: Arc<DashMap<String, CachedInvite>>,
    /// 削除イベントで消えた招待と、その時刻（unix 秒）。
    deleted: Arc<DashMap<String, (CachedInvite, i64)>>,
    /// 参加帰属の直列化用。同時参加で招待一覧の差分を取り違えないため、
    /// handle_member_add の帰属処理をこのロックで直列化する。
    pub join_lock: Arc<tokio::sync::Mutex<()>>,
}

impl Default for InviteCache {
    fn default() -> Self {
        Self {
            inner: Arc::new(DashMap::new()),
            deleted: Arc::new(DashMap::new()),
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

    /// 削除イベントを受けた招待を、しばらく「削除済み」として残す。
    /// 先に削除済みへ入れてから消すので、その間に判定が走っても見失わない。
    pub fn mark_deleted(&self, code: &str, now: i64) {
        if let Some(invite) = self.get(code) {
            self.deleted.insert(code.to_string(), (invite, now));
        }
        self.inner.remove(code);
    }

    /// 最新の一覧に無い招待をキャッシュから外し、外したコードを返す。
    /// 古い削除済みの記録もここで捨てる。
    pub fn retain_fresh(&self, fresh: &[(String, CachedInvite)], now: i64) -> Vec<String> {
        let fresh_codes: HashSet<&str> = fresh.iter().map(|(code, _)| code.as_str()).collect();
        let vanished: Vec<String> = self
            .inner
            .iter()
            .filter(|entry| !fresh_codes.contains(entry.key().as_str()))
            .map(|entry| entry.key().clone())
            .collect();
        for code in &vanished {
            self.inner.remove(code);
        }
        self.deleted
            .retain(|_, (_, deleted_at)| now - *deleted_at <= DELETED_GRACE_SECS);
        vanished
    }

    /// 判定に使った削除済みの招待を忘れる（次の参加に二重に使わないため）。
    pub fn forget_deleted(&self, code: &str) {
        self.deleted.remove(code);
    }

    pub fn replace_all(&self, entries: impl IntoIterator<Item = (String, CachedInvite)>) {
        self.inner.clear();
        for (code, invite) in entries {
            self.inner.insert(code, invite);
        }
    }

    /// 最新の招待一覧とキャッシュを比べ、使われた招待を推定する。
    /// 候補は次の2種類で、候補がちょうど1つのときだけそれを返す。
    /// - 一覧にあって uses が増えた招待
    /// - 一覧から消えた招待のうち、あと1回で使用上限だったもの
    ///   （上限まで使われた招待は Discord が消すため、uses の差分では見えない）。
    ///   削除イベントで消えた招待も、DELETED_GRACE_SECS 以内なら含める。
    ///
    /// 候補が複数あるときは判定不能（None）とする。以前は増分が最大のものを
    /// 選んでいたため、bot が見逃していた古い招待（キャッシュに無く、uses が
    /// 累計値のまま増分扱いになる）に、本当は別の招待で来た参加者を
    /// 付け替えてしまうことがあった。取り違えるより「不明」の方が害が小さい。
    pub fn detect_used(
        &self,
        fresh: &[(String, CachedInvite)],
        now: i64,
    ) -> Option<(String, CachedInvite)> {
        let fresh_codes: HashSet<&str> = fresh.iter().map(|(code, _)| code.as_str()).collect();
        let mut candidates: Vec<(String, CachedInvite)> = fresh
            .iter()
            .filter(|(code, invite)| {
                let delta = match self.get(code) {
                    Some(cached) => invite.uses - cached.uses,
                    None => invite.uses,
                };
                delta > 0
            })
            .cloned()
            .collect();

        let mut seen_vanished: HashSet<String> = HashSet::new();
        let vanished_in_cache = self
            .inner
            .iter()
            .map(|entry| (entry.key().clone(), *entry.value()))
            .collect::<Vec<_>>();
        let recently_deleted = self
            .deleted
            .iter()
            .filter(|entry| now - entry.value().1 <= DELETED_GRACE_SECS)
            .map(|entry| (entry.key().clone(), entry.value().0))
            .collect::<Vec<_>>();
        for (code, invite) in vanished_in_cache.into_iter().chain(recently_deleted) {
            if fresh_codes.contains(code.as_str()) || !invite.one_use_left() {
                continue;
            }
            if seen_vanished.insert(code.clone()) {
                candidates.push((
                    code,
                    CachedInvite {
                        uses: invite.uses + 1,
                        ..invite
                    },
                ));
            }
        }

        if candidates.len() == 1 {
            candidates.pop()
        } else {
            None
        }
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
                max_uses: 0,
            },
        );
        cache.insert(
            "b".to_string(),
            CachedInvite {
                inviter_id: Some(2),
                uses: 1,
                max_uses: 0,
            },
        );
        let fresh = vec![
            (
                "a".to_string(),
                CachedInvite {
                    inviter_id: Some(1),
                    uses: 3,
                    max_uses: 0,
                },
            ),
            (
                "b".to_string(),
                CachedInvite {
                    inviter_id: Some(2),
                    uses: 2,
                    max_uses: 0,
                },
            ),
        ];
        let (code, invite) = cache.detect_used(&fresh, 0).unwrap();
        assert_eq!(code, "b");
        assert_eq!(invite.inviter_id, Some(2));

        // 増分がなければ判定不能
        let fresh_same = vec![(
            "a".to_string(),
            CachedInvite {
                inviter_id: Some(1),
                uses: 3,
                max_uses: 0,
            },
        )];
        assert!(cache.detect_used(&fresh_same, 0).is_none());

        // キャッシュにない新規招待で uses > 0 なら候補になる
        let fresh_new = vec![(
            "c".to_string(),
            CachedInvite {
                inviter_id: Some(9),
                uses: 1,
                max_uses: 0,
            },
        )];
        assert_eq!(cache.detect_used(&fresh_new, 0).unwrap().0, "c");

        // 候補が複数（キャッシュに無い古い招待と、本当に使われた招待）なら判定不能
        let fresh_ambiguous = vec![
            (
                "a".to_string(),
                CachedInvite {
                    inviter_id: Some(1),
                    uses: 4,
                    max_uses: 0,
                },
            ),
            (
                "old".to_string(),
                CachedInvite {
                    inviter_id: Some(7),
                    uses: 50,
                    max_uses: 0,
                },
            ),
        ];
        assert!(cache.detect_used(&fresh_ambiguous, 0).is_none());
    }

    fn invite(inviter: u64, uses: i64, max_uses: i64) -> CachedInvite {
        CachedInvite {
            inviter_id: Some(inviter),
            uses,
            max_uses,
        }
    }

    #[test]
    fn detect_used_finds_exhausted_invite_that_vanished() {
        // 1回きりの招待 "once" が使われて消え、一覧には "open" だけが残る
        let cache = InviteCache::default();
        cache.insert("once".to_string(), invite(5, 0, 1));
        cache.insert("open".to_string(), invite(6, 10, 0));
        let fresh = vec![("open".to_string(), invite(6, 10, 0))];
        let (code, used) = cache.detect_used(&fresh, 100).unwrap();
        assert_eq!(code, "once");
        assert_eq!(used.inviter_id, Some(5));
        assert_eq!(used.uses, 1);
    }

    #[test]
    fn detect_used_ignores_vanished_invite_with_uses_left() {
        // 上限まで2回以上残っていた招待が消えたのは、使い切りではなく削除や期限切れ
        let cache = InviteCache::default();
        cache.insert("deleted".to_string(), invite(5, 1, 5));
        cache.insert("unlimited".to_string(), invite(7, 3, 0));
        assert!(cache.detect_used(&[], 100).is_none());
    }

    #[test]
    fn detect_used_uses_recently_deleted_invite() {
        // 削除イベントが参加イベントより先に届いた場合
        let cache = InviteCache::default();
        cache.insert("once".to_string(), invite(5, 0, 1));
        cache.mark_deleted("once", 100);
        assert!(cache.get("once").is_none());
        assert_eq!(cache.detect_used(&[], 150).unwrap().0, "once");
        // 猶予を過ぎたら候補にしない
        assert!(
            cache
                .detect_used(&[], 100 + DELETED_GRACE_SECS + 1)
                .is_none()
        );
        // 一度使ったら忘れる
        cache.forget_deleted("once");
        assert!(cache.detect_used(&[], 150).is_none());
    }

    #[test]
    fn detect_used_is_ambiguous_with_exhausted_and_increased() {
        // 使い切りで消えた招待と、uses が増えた招待が同時にあれば判定しない
        let cache = InviteCache::default();
        cache.insert("once".to_string(), invite(5, 0, 1));
        cache.insert("open".to_string(), invite(6, 10, 0));
        let fresh = vec![("open".to_string(), invite(6, 11, 0))];
        assert!(cache.detect_used(&fresh, 100).is_none());
    }

    #[test]
    fn retain_fresh_drops_vanished_and_old_deleted() {
        let cache = InviteCache::default();
        cache.insert("keep".to_string(), invite(1, 0, 0));
        cache.insert("gone".to_string(), invite(2, 0, 0));
        cache.insert("del".to_string(), invite(3, 0, 1));
        cache.mark_deleted("del", 0);
        let fresh = vec![("keep".to_string(), invite(1, 0, 0))];
        let removed = cache.retain_fresh(&fresh, DELETED_GRACE_SECS + 1);
        assert_eq!(removed, vec!["gone".to_string()]);
        assert!(cache.get("keep").is_some());
        assert!(cache.detect_used(&[], 0).is_none());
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
