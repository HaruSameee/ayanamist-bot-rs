pub mod command;
pub mod heat;
pub mod join;
pub mod nuke;
pub mod quarantine;

use crate::moderation;
use crate::{Data, Error};
use dashmap::DashMap;
use poise::serenity_prelude as serenity;
use serde::{Deserialize, Serialize};
use serenity::{GuildId, Member, UserId};
use std::collections::VecDeque;
use std::sync::Arc;

/// guild_settings 上のモジュール名。
pub const MODULE: &str = "security";

/// 自動処分の種類（Join Gate / Raid / Lockdown の共通指定）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModAction {
    #[default]
    None,
    Timeout,
    Kick,
    Ban,
    Quarantine,
}

impl ModAction {
    pub fn parse(text: &str) -> Option<Self> {
        match text.to_ascii_lowercase().as_str() {
            "none" | "off" => Some(Self::None),
            "timeout" => Some(Self::Timeout),
            "kick" => Some(Self::Kick),
            "ban" => Some(Self::Ban),
            "quarantine" => Some(Self::Quarantine),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "なし",
            Self::Timeout => "タイムアウト",
            Self::Kick => "キック",
            Self::Ban => "BAN",
            Self::Quarantine => "隔離",
        }
    }
}

/// 1分・1時間あたりの実行回数上限（Anti-Nuke）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RateLimit {
    pub per_minute: i64,
    pub per_hour: i64,
}

impl RateLimit {
    pub const fn new(per_minute: i64, per_hour: i64) -> Self {
        Self {
            per_minute,
            per_hour,
        }
    }
}

impl Default for RateLimit {
    fn default() -> Self {
        Self::new(3, 10)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuarantineSettings {
    pub enabled: bool,
    /// 隔離ロール。None なら未設定（隔離は動作しない）。
    pub role_id: Option<u64>,
    /// 隔離中メンバーのロール変更を監視し、隔離状態を強制し直す。
    pub hold: bool,
}

impl Default for QuarantineSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            role_id: None,
            hold: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HeatSettings {
    pub enabled: bool,
    /// 1秒あたりのヒート減衰量。
    pub decay_per_sec: f64,
    /// このヒートでタイムアウト。
    pub timeout_threshold: f64,
    /// このヒートでキック（0以下で無効）。
    pub kick_threshold: f64,
    /// このヒートでBAN（0以下で無効）。
    pub ban_threshold: f64,
    /// タイムアウト基礎時間（秒）。ストライクごとに倍増し、上限で頭打ち。
    pub timeout_base_secs: u64,
    pub timeout_max_secs: u64,
    /// 同一内容の連投。
    pub repeat_heat: f64,
    /// 通常リンク。
    pub link_heat: f64,
    /// 招待リンク等の宣伝（Wick では最大ヒート）。
    pub ads_heat: f64,
    /// ブラックリスト単語。
    pub word_heat: f64,
    /// メンション過多（この数以上で加算）。
    pub mention_threshold: usize,
    pub mention_heat: f64,
    /// @everyone / @here。
    pub everyone_heat: f64,
    /// 絵文字過多（この数を超えたら加算）。
    pub emoji_threshold: usize,
    pub emoji_heat: f64,
    pub word_blacklist: Vec<String>,
    /// リンクブラックリストのドメイン（一致したら即処分）。
    pub link_blacklist: Vec<String>,
    pub link_blacklist_action: ModAction,
}

impl Default for HeatSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            decay_per_sec: 1.0,
            timeout_threshold: 100.0,
            kick_threshold: 0.0,
            ban_threshold: 0.0,
            timeout_base_secs: 600,
            timeout_max_secs: 86_400,
            repeat_heat: 30.0,
            link_heat: 20.0,
            ads_heat: 100.0,
            word_heat: 40.0,
            mention_threshold: 4,
            mention_heat: 30.0,
            everyone_heat: 60.0,
            emoji_threshold: 10,
            emoji_heat: 20.0,
            word_blacklist: Vec::new(),
            link_blacklist: Vec::new(),
            link_blacklist_action: ModAction::Timeout,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JoinGateSettings {
    pub enabled: bool,
    /// アバター未設定への処分。
    pub no_avatar_action: ModAction,
    /// アカウント作成からこの日数未満を新規アカウントとして処分する（0で無効）。
    pub min_account_age_days: i64,
    pub young_account_action: ModAction,
    /// ユーザー名にブラックリスト単語を含む場合の処分。
    pub username_word_action: ModAction,
    pub username_wordlist: Vec<String>,
    /// Bot アカウントの追加への処分。
    pub bot_action: ModAction,
    /// Gate のタイムアウト時間（秒）。
    pub timeout_secs: u64,
}

impl Default for JoinGateSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            no_avatar_action: ModAction::None,
            min_account_age_days: 0,
            young_account_action: ModAction::None,
            username_word_action: ModAction::None,
            username_wordlist: Vec::new(),
            bot_action: ModAction::None,
            timeout_secs: 86_400,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JoinRaidSettings {
    pub enabled: bool,
    /// この件数の参加がウィンドウ内にあったらレイドモード。
    pub join_threshold: usize,
    pub window_secs: i64,
    /// レイドモードの継続時間（秒）。
    pub duration_secs: i64,
    pub action: ModAction,
}

impl Default for JoinRaidSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            join_threshold: 10,
            window_secs: 600,
            duration_secs: 600,
            action: ModAction::Kick,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AntiNukeSettings {
    pub enabled: bool,
    pub ban: RateLimit,
    pub kick: RateLimit,
    pub channel_create: RateLimit,
    pub channel_delete: RateLimit,
    pub role_create: RateLimit,
    pub role_delete: RateLimit,
    pub webhook_create: RateLimit,
    /// 上限超過時の処分（Wick と同じく隔離が基本）。
    pub action: ModAction,
    /// Anti-Nuke の対象外にするユーザー（オーナーが明示的に指定した信頼リスト）。
    /// スタッフロールは対象外にしない: 乗っ取られたスタッフが最もありがちな
    /// 攻撃経路であり、免除すると検知そのものが無力化するため。
    pub trusted_user_ids: Vec<u64>,
    /// Anti-Nuke の対象外にするロール（信頼リスト）。
    pub trusted_role_ids: Vec<u64>,
}

impl Default for AntiNukeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            ban: RateLimit::new(3, 10),
            kick: RateLimit::new(3, 10),
            channel_create: RateLimit::new(3, 10),
            channel_delete: RateLimit::new(3, 10),
            role_create: RateLimit::new(3, 10),
            role_delete: RateLimit::new(3, 10),
            webhook_create: RateLimit::new(2, 6),
            action: ModAction::Quarantine,
            trusted_user_ids: Vec::new(),
            trusted_role_ids: Vec::new(),
        }
    }
}

impl AntiNukeSettings {
    pub fn limit_for(&self, kind: &str) -> Option<RateLimit> {
        match kind {
            "ban" => Some(self.ban),
            "kick" => Some(self.kick),
            "channel_create" => Some(self.channel_create),
            "channel_delete" => Some(self.channel_delete),
            "role_create" => Some(self.role_create),
            "role_delete" => Some(self.role_delete),
            "webhook_create" => Some(self.webhook_create),
            _ => None,
        }
    }
}

/// セキュリティ機能の設定。Dashboard の guild_settings で管理する。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecuritySettings {
    /// セキュリティログの送信先。None ならモデレーションのログチャンネルを使う。
    pub log_channel_id: Option<u64>,
    /// AutoMod / Anti-Nuke の対象外ロール（スタッフロールは常に含める）。
    pub exempt_role_ids: Vec<u64>,
    pub quarantine: QuarantineSettings,
    pub heat: HeatSettings,
    pub join_gate: JoinGateSettings,
    pub join_raid: JoinRaidSettings,
    pub anti_nuke: AntiNukeSettings,
    /// 参加ロックダウン: 有効な間、新規参加者へこの処分を自動適用する。
    pub join_lockdown: ModAction,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            log_channel_id: None,
            exempt_role_ids: Vec::new(),
            quarantine: QuarantineSettings::default(),
            heat: HeatSettings::default(),
            join_gate: JoinGateSettings::default(),
            join_raid: JoinRaidSettings::default(),
            anti_nuke: AntiNukeSettings::default(),
            join_lockdown: ModAction::None,
        }
    }
}

impl SecuritySettings {
    /// Dashboard から保存する前の値の検証。
    ///
    /// ここを通らない値は、動いてから壊れる（ID 0 で serenity の ID 型が
    /// パニックする、しきい値 0 で全発言が処分される、28日を超える
    /// タイムアウトで処分自体が失敗する、など）。
    pub fn validate(&self) -> Result<(), String> {
        const MAX_TIMEOUT: u64 = 28 * 24 * 60 * 60;
        let ids = [
            ("log_channel_id", self.log_channel_id),
            ("quarantine.role_id", self.quarantine.role_id),
        ];
        for (name, id) in ids {
            if id == Some(0) {
                return Err(format!("{name} に 0 は指定できません（未設定なら null）"));
            }
        }
        let lists = [
            ("exempt_role_ids", &self.exempt_role_ids),
            (
                "anti_nuke.trusted_user_ids",
                &self.anti_nuke.trusted_user_ids,
            ),
            (
                "anti_nuke.trusted_role_ids",
                &self.anti_nuke.trusted_role_ids,
            ),
        ];
        for (name, list) in lists {
            if list.contains(&0) {
                return Err(format!("{name} に 0 は指定できません"));
            }
        }

        let h = &self.heat;
        let numbers = [
            ("heat.decay_per_sec", h.decay_per_sec),
            ("heat.timeout_threshold", h.timeout_threshold),
            ("heat.kick_threshold", h.kick_threshold),
            ("heat.ban_threshold", h.ban_threshold),
            ("heat.repeat_heat", h.repeat_heat),
            ("heat.link_heat", h.link_heat),
            ("heat.ads_heat", h.ads_heat),
            ("heat.word_heat", h.word_heat),
            ("heat.mention_heat", h.mention_heat),
            ("heat.everyone_heat", h.everyone_heat),
            ("heat.emoji_heat", h.emoji_heat),
        ];
        for (name, value) in numbers {
            if !value.is_finite() || value < 0.0 {
                return Err(format!("{name} は0以上の数にしてください"));
            }
        }
        if h.timeout_threshold <= 0.0 {
            return Err("heat.timeout_threshold は0より大きくしてください".to_string());
        }
        if h.timeout_base_secs == 0 || h.timeout_base_secs > h.timeout_max_secs {
            return Err(
                "heat.timeout_base_secs は1以上・timeout_max_secs 以下にしてください".to_string(),
            );
        }
        if h.timeout_max_secs > MAX_TIMEOUT {
            return Err("heat.timeout_max_secs は2419200（28日）以下にしてください".to_string());
        }

        let g = &self.join_gate;
        if !(1..=MAX_TIMEOUT).contains(&g.timeout_secs) {
            return Err("join_gate.timeout_secs は1〜2419200（28日）にしてください".to_string());
        }
        if g.min_account_age_days < 0 {
            return Err("join_gate.min_account_age_days は0以上にしてください".to_string());
        }

        let r = &self.join_raid;
        if r.join_threshold == 0 || r.window_secs <= 0 || r.duration_secs < 0 {
            return Err(
                "join_raid は join_threshold と window_secs を1以上、duration_secs を0以上にしてください"
                    .to_string(),
            );
        }

        let n = &self.anti_nuke;
        let limits = [
            ("ban", n.ban),
            ("kick", n.kick),
            ("channel_create", n.channel_create),
            ("channel_delete", n.channel_delete),
            ("role_create", n.role_create),
            ("role_delete", n.role_delete),
            ("webhook_create", n.webhook_create),
        ];
        for (name, limit) in limits {
            if limit.per_minute < 0 || limit.per_hour < 0 {
                return Err(format!("anti_nuke.{name} の上限は0以上にしてください"));
            }
        }
        Ok(())
    }
}

pub fn settings(data: &Data) -> SecuritySettings {
    data.settings
        .get_or_default(data.config.guild.guild_id.get(), MODULE)
}

/// セキュリティログの送信先（未設定ならモデレーションのログ先）。
pub fn log_channel_id(data: &Data) -> Option<u64> {
    let security = settings(data);
    if security.log_channel_id.is_some() {
        return security.log_channel_id;
    }
    let moderation: moderation::ModerationSettings = data
        .settings
        .get_or_default(data.config.guild.guild_id.get(), moderation::MODULE);
    moderation.log_channel_id
}

/// メンバーが AutoMod 等の対象外か（スタッフロール・免除ロールを持つか）。
/// ギルドオーナーの判定は is_owner で別に行う。
/// 注意: Anti-Nuke では使わない（そちらは is_nuke_trusted の信頼リストのみ）。
pub fn is_exempt(data: &Data, settings: &SecuritySettings, roles: &[serenity::RoleId]) -> bool {
    let staff_role = data.config.guild.staff_role_id.get();
    roles
        .iter()
        .any(|role| role.get() == staff_role || settings.exempt_role_ids.contains(&role.get()))
}

/// Anti-Nuke の信頼リストに入っているか。
/// オーナーが Dashboard で明示的に指定したユーザー・ロールだけが対象で、
/// スタッフロールはここに含めない（is_exempt とは別扱い）。
pub fn is_nuke_trusted(settings: &SecuritySettings, member: &Member) -> bool {
    settings
        .anti_nuke
        .trusted_user_ids
        .contains(&member.user.id.get())
        || member
            .roles
            .iter()
            .any(|role| settings.anti_nuke.trusted_role_ids.contains(&role.get()))
}

/// ユーザーがギルドオーナーかどうか。
pub fn is_owner(ctx: &serenity::Context, guild_id: GuildId, user_id: UserId) -> bool {
    ctx.cache
        .guild(guild_id)
        .is_some_and(|guild| guild.owner_id == user_id)
}

/// 自動処分を実際に適用し、ケース記録とセキュリティログまで行う。
/// 戻り値は記録したケースID。
#[allow(clippy::too_many_arguments)]
pub async fn apply_action(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    member: &Member,
    action: ModAction,
    case_action: &str,
    reason: &str,
    timeout_secs: u64,
) -> Result<Option<i64>, Error> {
    if action == ModAction::None {
        return Ok(None);
    }
    let user_id = member.user.id;
    match action {
        ModAction::Timeout => {
            moderation::action::timeout_member(
                &ctx.http,
                guild_id,
                user_id,
                std::time::Duration::from_secs(timeout_secs.max(10)),
            )
            .await?;
        }
        ModAction::Kick => {
            moderation::action::kick_member(&ctx.http, guild_id, user_id, Some(reason)).await?;
        }
        ModAction::Ban => {
            moderation::action::ban_user(&ctx.http, guild_id, user_id, 0, Some(reason)).await?;
        }
        ModAction::Quarantine => {
            quarantine::quarantine_member(
                ctx,
                data,
                guild_id,
                member,
                moderation::action::BOT_MODERATOR_ID,
                reason,
            )
            .await?;
        }
        ModAction::None => unreachable!(),
    }
    let case = moderation::action::record_case(
        data,
        guild_id,
        user_id,
        moderation::action::BOT_MODERATOR_ID,
        case_action,
        Some(reason),
        0,
    )
    .await?;
    let case_id = case.id;
    if let Some(channel_id) = log_channel_id(data) {
        let embed = serenity::CreateEmbed::new()
            .title(format!("🛡 自動処分 Case #{case_id} — {case_action}"))
            .field("対象", format!("<@{}>", user_id.get()), true)
            .field("処分", action.label(), true)
            .field("理由", reason, false);
        if let Err(e) = serenity::ChannelId::new(channel_id)
            .send_message(ctx, serenity::CreateMessage::new().embed(embed))
            .await
        {
            tracing::warn!("セキュリティログの投稿に失敗: {e}");
        }
    }
    Ok(Some(case_id))
}

/// ヒート状態（メモリ上のみ）。
#[derive(Debug, Clone, Default)]
pub struct HeatState {
    pub heat: f64,
    pub last_at: i64,
    pub strikes: i64,
    pub last_contents: VecDeque<String>,
}

/// セキュリティ機能の実行時状態（メモリ上のみ）。
#[derive(Clone, Default)]
pub struct SecurityState {
    /// (guild_id, user_id) -> ヒート。
    pub heat: Arc<DashMap<(u64, u64), HeatState>>,
    /// guild_id -> 直近の参加時刻列。
    pub joins: Arc<DashMap<u64, VecDeque<i64>>>,
    /// guild_id -> レイドモード終了時刻。
    pub raid_until: Arc<DashMap<u64, i64>>,
    /// (guild_id, executor_id, kind) -> 実行時刻列。
    pub nuke_windows: Arc<DashMap<(u64, u64, String), VecDeque<i64>>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_security_settings_are_valid() {
        assert_eq!(SecuritySettings::default().validate(), Ok(()));
    }

    #[test]
    fn security_validation_rejects_broken_values() {
        let mut s = SecuritySettings::default();
        s.quarantine.role_id = Some(0);
        assert!(s.validate().is_err());

        let mut s = SecuritySettings::default();
        s.heat.timeout_threshold = 0.0;
        assert!(s.validate().is_err());

        let mut s = SecuritySettings::default();
        s.heat.timeout_max_secs = 30 * 24 * 60 * 60;
        assert!(s.validate().is_err());

        let mut s = SecuritySettings::default();
        s.heat.decay_per_sec = f64::NAN;
        assert!(s.validate().is_err());

        let mut s = SecuritySettings::default();
        s.anti_nuke.trusted_role_ids = vec![0];
        assert!(s.validate().is_err());

        let mut s = SecuritySettings::default();
        s.join_raid.join_threshold = 0;
        assert!(s.validate().is_err());
    }
}
