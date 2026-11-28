use crate::Error;
use crate::config::Config;
use crate::db;
use dashmap::DashMap;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::SqlitePool;
use std::sync::Arc;

/// 機能ごとの設定（モジュール単位の JSON）を DB に保持し、メモリにキャッシュする。
///
/// 書き込みは DB へ保存してからキャッシュを更新するので、Dashboard からの変更は
/// bot を再起動しなくても即座に反映される。読み込みはキャッシュのみを見る。
#[derive(Clone)]
pub struct Settings {
    pool: SqlitePool,
    cache: Arc<DashMap<(i64, String), serde_json::Value>>,
}

impl Settings {
    /// DB に保存済みの設定をすべてキャッシュへ読み込む。
    pub async fn load(pool: SqlitePool) -> Result<Self, Error> {
        let cache = DashMap::new();
        for (guild_id, module, settings_json) in db::load_all_settings(&pool).await? {
            let value: serde_json::Value = serde_json::from_str(&settings_json)?;
            cache.insert((guild_id, module), value);
        }
        Ok(Self {
            pool,
            cache: Arc::new(cache),
        })
    }

    /// モジュールの設定を取得する。未設定、または型が合わない場合は None。
    pub fn get<T: DeserializeOwned>(&self, guild_id: u64, module: &str) -> Option<T> {
        let value = self.cache.get(&(guild_id as i64, module.to_string()))?;
        match serde_json::from_value(value.clone()) {
            Ok(parsed) => Some(parsed),
            Err(e) => {
                tracing::warn!("設定 {module} のデコードに失敗: {e}");
                None
            }
        }
    }

    /// モジュールの設定を取得する。未設定なら Default を返す。
    pub fn get_or_default<T: DeserializeOwned + Default>(&self, guild_id: u64, module: &str) -> T {
        self.get(guild_id, module).unwrap_or_default()
    }

    /// 設定を保存し、キャッシュも更新する。
    pub async fn set<T: Serialize>(
        &self,
        guild_id: u64,
        module: &str,
        value: &T,
    ) -> Result<(), Error> {
        let json_value = serde_json::to_value(value)?;
        let json_text = serde_json::to_string(&json_value)?;
        db::upsert_setting(
            &self.pool,
            guild_id as i64,
            module,
            &json_text,
            db::now_unix(),
        )
        .await?;
        self.cache
            .insert((guild_id as i64, module.to_string()), json_value);
        Ok(())
    }

    /// 設定がまだ無い場合だけ初期値を入れる。入れた場合は true。
    pub async fn seed<T: Serialize>(
        &self,
        guild_id: u64,
        module: &str,
        value: &T,
    ) -> Result<bool, Error> {
        let key = (guild_id as i64, module.to_string());
        if self.cache.contains_key(&key) {
            return Ok(false);
        }
        let json_value = serde_json::to_value(value)?;
        let json_text = serde_json::to_string(&json_value)?;
        let inserted = db::insert_setting_if_absent(
            &self.pool,
            guild_id as i64,
            module,
            &json_text,
            db::now_unix(),
        )
        .await?;
        if inserted {
            self.cache.insert(key, json_value);
        }
        Ok(inserted)
    }

    /// config.toml の既存値を、未設定のモジュールの初期値として投入する。
    pub async fn seed_from_config(&self, config: &Config) -> Result<(), Error> {
        let guild_id = config.guild.guild_id.get();
        self.seed(
            guild_id,
            "verify",
            &serde_json::json!({
                "captcha_default_permission": config.verify.captcha_default_permission,
                "verify_role_id": config.verify.verify_role_id.get(),
            }),
        )
        .await?;
        self.seed(
            guild_id,
            "greeter",
            &serde_json::json!({
                "channel_id": config.greeter.channel_id.get(),
            }),
        )
        .await?;
        self.seed(
            guild_id,
            "music",
            &serde_json::json!({
                "enabled": true,
                "default_volume_percent": 100,
                // 音楽を使えるロールは初期値として認証ロールにする（Dashboard で変更可）
                "dj_role_id": config.verify.verify_role_id.get(),
                "auto_leave_when_empty": true,
            }),
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use sqlx::migrate::Migrator;
    use sqlx::sqlite::SqlitePoolOptions;

    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    struct Sample {
        enabled: bool,
        threshold: u32,
    }

    async fn test_settings() -> Settings {
        // インメモリ DB は接続ごとに別データベースになるため、プールは1接続に固定する
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        Migrator::new(std::path::Path::new("./migrations"))
            .await
            .unwrap()
            .run(&pool)
            .await
            .unwrap();
        Settings::load(pool).await.unwrap()
    }

    #[tokio::test]
    async fn set_then_get_roundtrip() {
        let settings = test_settings().await;
        let value = Sample {
            enabled: true,
            threshold: 10,
        };
        settings.set(1, "sample", &value).await.unwrap();
        assert_eq!(settings.get::<Sample>(1, "sample"), Some(value));
    }

    #[tokio::test]
    async fn get_missing_returns_none() {
        let settings = test_settings().await;
        assert_eq!(settings.get::<Sample>(1, "nope"), None);
        assert_eq!(
            settings.get_or_default::<Sample>(1, "nope"),
            Sample {
                enabled: false,
                threshold: 0
            }
        );
    }

    #[tokio::test]
    async fn set_overwrites_previous_value() {
        let settings = test_settings().await;
        settings
            .set(
                1,
                "sample",
                &Sample {
                    enabled: true,
                    threshold: 1,
                },
            )
            .await
            .unwrap();
        settings
            .set(
                1,
                "sample",
                &Sample {
                    enabled: false,
                    threshold: 2,
                },
            )
            .await
            .unwrap();
        let got = settings.get::<Sample>(1, "sample").unwrap();
        assert_eq!(got.threshold, 2);
        assert!(!got.enabled);
    }

    #[tokio::test]
    async fn seed_only_when_absent() {
        let settings = test_settings().await;
        let first = Sample {
            enabled: true,
            threshold: 1,
        };
        let second = Sample {
            enabled: false,
            threshold: 99,
        };
        assert!(settings.seed(1, "sample", &first).await.unwrap());
        assert!(!settings.seed(1, "sample", &second).await.unwrap());
        assert_eq!(settings.get::<Sample>(1, "sample"), Some(first));
    }

    #[tokio::test]
    async fn values_survive_reload() {
        let settings = test_settings().await;
        let value = Sample {
            enabled: true,
            threshold: 42,
        };
        settings.set(7, "sample", &value).await.unwrap();

        let reloaded = Settings::load(settings.pool.clone()).await.unwrap();
        assert_eq!(reloaded.get::<Sample>(7, "sample"), Some(value));
    }

    #[tokio::test]
    async fn guilds_are_isolated() {
        let settings = test_settings().await;
        settings
            .set(
                1,
                "sample",
                &Sample {
                    enabled: true,
                    threshold: 1,
                },
            )
            .await
            .unwrap();
        assert_eq!(settings.get::<Sample>(2, "sample"), None);
    }
}
