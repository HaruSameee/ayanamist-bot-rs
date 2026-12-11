pub mod handler;

use crate::Data;
use serde::{Deserialize, Serialize};

/// guild_settings 上のモジュール名。
pub const MODULE: &str = "greeter";

impl crate::settings::ModuleSettings for GreeterSettings {
    const MODULE: &'static str = MODULE;
}

/// 参加ログ機能の設定。Dashboard の guild_settings で管理し、bot 側もこれを読む。
/// 未保存なら config.toml の値をフォールバックとして使う。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GreeterSettings {
    pub channel_id: u64,
}

pub fn settings(data: &Data) -> GreeterSettings {
    data.settings
        .get(data.config.guild.guild_id.get(), MODULE)
        .unwrap_or_else(|| GreeterSettings {
            channel_id: data.config.greeter.channel_id.get(),
        })
}
