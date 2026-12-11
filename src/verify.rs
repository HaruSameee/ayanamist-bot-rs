pub mod captcha;
pub mod command;
mod common;
pub mod handler;
pub mod panel;
#[cfg(test)]
mod panel_art;
pub mod state;

use crate::Data;
use serde::{Deserialize, Serialize};

/// guild_settings 上のモジュール名。
pub const MODULE: &str = "verify";

impl crate::settings::ModuleSettings for VerifySettings {
    const MODULE: &'static str = MODULE;
}

/// 認証機能の設定。Dashboard の guild_settings で管理し、bot 側もこれを読む。
/// 未保存なら config.toml の値をフォールバックとして使う。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VerifySettings {
    pub captcha_default_permission: String,
    pub verify_role_id: u64,
}

impl Default for VerifySettings {
    fn default() -> Self {
        Self {
            captcha_default_permission: "MANAGE_GUILD".to_string(),
            verify_role_id: 0,
        }
    }
}

pub fn settings(data: &Data) -> VerifySettings {
    data.settings
        .get(data.config.guild.guild_id.get(), MODULE)
        .unwrap_or_else(|| VerifySettings {
            captcha_default_permission: data.config.verify.captcha_default_permission.clone(),
            verify_role_id: data.config.verify.verify_role_id.get(),
        })
}
