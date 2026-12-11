mod bot;
mod config;
mod db;
mod greeter;
mod http;
mod image;
mod invites;
mod levels;
mod logger;
mod madomagi;
mod moderation;
mod music;
mod ocean;
mod pokemon;
mod proxy;
mod roles;
mod security;
mod settings;
mod verify;
mod web;

use config::Config;
use poise::serenity_prelude as serenity;
use songbird::SerenityInit;
use std::env;

type Error = Box<dyn std::error::Error + Send + Sync>;
type Context<'a> = poise::Context<'a, Data, Error>;

#[derive(Clone)]
struct Data {
    config: Config,
    pokemon_api: pokemon::api::PokemonApi,
    db: sqlx::SqlitePool,
    settings: settings::Settings,
    invite_cache: invites::InviteCache,
    security_state: security::SecurityState,
    http_client: reqwest::Client,
    music_state: music::MusicState,
}

/// メンションを「表示だけ」にして通知を飛ばさない返信を作る。
/// bot の投稿でユーザーを呼び出す必要はない、という運用方針。
pub fn no_ping_reply(content: impl Into<String>) -> poise::CreateReply {
    poise::CreateReply::default()
        .content(content.into())
        .allowed_mentions(serenity::CreateAllowedMentions::new())
}

/// 実行者にだけ見える返信（一時メッセージ）。
pub fn ephemeral_reply(content: impl Into<String>) -> poise::CreateReply {
    poise::CreateReply::default()
        .content(content.into())
        .ephemeral(true)
}

/// イベントハンドラのエラーを記録だけして握りつぶす。
/// `?` で伝播させると、同じイベントの後続ハンドラが実行されなくなるため。
async fn log_handler_error(name: &str, result: Result<(), Error>) {
    if let Err(e) = result {
        tracing::error!("{name} ハンドラでエラー: {e}");
    }
}

/// フレームワーク全体のエラー処理。
///
/// - 起動時の setup 失敗はプロセスを終了する。poise は setup を1回しか
///   呼ばないため、失敗したまま動き続けると全イベントが `user_data` 待ちで
///   止まり、何も処理しない「生きているだけの bot」になる。終了すれば
///   systemd などの監視側が再起動できる。
/// - コマンドのエラーは実行者に一時メッセージで伝える（以前はログだけで、
///   利用者には「アプリケーションが応答しませんでした」としか見えなかった）。
///   内部エラーの文面は利用者に見せず、ログにだけ残す。
/// - それ以外（引数の解釈失敗・権限不足など）は poise 標準の処理に任せる。
async fn on_error(err: poise::FrameworkError<'_, Data, Error>) {
    match err {
        poise::FrameworkError::Setup { error, .. } => {
            tracing::error!("起動処理（setup）に失敗したため終了します: {error}");
            std::process::exit(1);
        }
        poise::FrameworkError::Command { error, ctx, .. } => {
            tracing::error!(
                "コマンド /{} でエラー: {error}",
                ctx.command().qualified_name
            );
            let reply = poise::CreateReply::default()
                .content("処理中にエラーが発生しました。時間をおいて再度お試しください。")
                .ephemeral(true)
                .allowed_mentions(serenity::CreateAllowedMentions::new());
            if let Err(e) = ctx.send(reply).await {
                tracing::warn!("エラー通知の送信に失敗: {e}");
            }
        }
        other => {
            if let Err(e) = poise::builtins::on_error(other).await {
                tracing::warn!("エラー処理中にさらにエラー: {e}");
            }
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    // .env は存在しなくてもよい（環境変数が直接設定されていれば起動できる）
    let _ = dotenvy::dotenv();

    logger::init_tracing_subscriber().map_err(|e| format!("ロガーの初期化に失敗: {e}"))?;

    let config = Config::load().map_err(|e| format!("config.toml の読み込みに失敗: {e}"))?;

    let pool = db::connect(&config.database.path)
        .await
        .map_err(|e| format!("データベースの初期化に失敗: {e}"))?;
    let pool_for_setup = pool.clone();

    let settings = settings::Settings::load(pool.clone()).await?;
    let settings_for_setup = settings.clone();

    let token = env::var("DISCORD_BOT_TOKEN").map_err(
        |_| "環境変数 DISCORD_BOT_TOKEN が設定されていません。.env に記述するか環境変数を設定してください",
    )?;

    let config_for_setup = config.clone();

    let intents = serenity::GatewayIntents::non_privileged()
        | serenity::GatewayIntents::MESSAGE_CONTENT
        | serenity::GatewayIntents::GUILD_MEMBERS
        | serenity::GatewayIntents::GUILD_INVITES
        | serenity::GatewayIntents::GUILD_MODERATION
        | serenity::GatewayIntents::GUILD_VOICE_STATES;

    let commands = {
        let mut commands = vec![
            bot::command::ping(),
            proxy::command::proxy(),
            proxy::command::proxycheck(),
            pokemon::command::dareda(),
            madomagi::command::dj(),
            madomagi::command::sayakais(),
            invites::command::invites(),
            invites::command::leaderboard(),
            invites::command::info(),
            invites::command::ranks(),
            levels::command::rank(),
            levels::command::levels(),
            levels::command::levelroles(),
            music::command::join(),
            music::command::play(),
            music::command::skip(),
            music::command::stop(),
            music::command::leave(),
            music::command::pause(),
            music::command::resume(),
            music::command::queue(),
            music::command::nowplaying(),
            music::command::volume(),
            music::command::loop_cmd(),
            music::command::shuffle(),
        ];

        let captcha_perm = serenity::Permissions::from_name(
            &config
                .verify
                .captcha_default_permission
                .trim()
                .to_ascii_uppercase(),
        )
        .unwrap_or(serenity::Permissions::ADMINISTRATOR);
        let mut captcha_command = verify::command::captcha();

        captcha_command.default_member_permissions = captcha_perm;

        commands.push(captcha_command);

        let moderate = serenity::Permissions::MODERATE_MEMBERS;
        let kick_perm = serenity::Permissions::KICK_MEMBERS;
        let ban_perm = serenity::Permissions::BAN_MEMBERS;
        let channels_perm = serenity::Permissions::MANAGE_CHANNELS;
        let mut add_mod = |mut cmd: poise::Command<Data, Error>, perm: serenity::Permissions| {
            cmd.default_member_permissions = perm;
            commands.push(cmd);
        };
        add_mod(moderation::command::warn(), moderate);
        add_mod(moderation::command::timeout(), moderate);
        add_mod(moderation::command::untimeout(), moderate);
        add_mod(moderation::command::purge(), moderate);
        add_mod(moderation::command::slowmode(), moderate);
        add_mod(moderation::command::cases(), moderate);
        add_mod(moderation::command::caseinfo(), moderate);
        add_mod(moderation::command::caseedit(), moderate);
        add_mod(moderation::command::casetoggle(), moderate);
        add_mod(moderation::command::noteadd(), moderate);
        add_mod(moderation::command::notes(), moderate);
        add_mod(moderation::command::notedel(), moderate);
        add_mod(security::command::quarantine(), moderate);
        add_mod(security::command::unquarantine(), moderate);
        add_mod(security::command::quarantined(), moderate);
        add_mod(security::command::heat(), moderate);
        add_mod(security::command::raidstatus(), moderate);
        add_mod(security::command::lockdown(), channels_perm);
        add_mod(security::command::unlock(), channels_perm);
        add_mod(security::command::lockdownall(), channels_perm);
        add_mod(security::command::unlockall(), channels_perm);
        add_mod(security::command::lockdownjoin(), channels_perm);
        add_mod(levels::command::addxp(), moderate);
        add_mod(levels::command::setxp(), moderate);
        add_mod(levels::command::levelroleadd(), moderate);
        add_mod(levels::command::levelroleremove(), moderate);
        add_mod(levels::command::levelrefresh(), moderate);
        add_mod(invites::command::addinvites(), moderate);
        add_mod(invites::command::removeinvites(), moderate);
        add_mod(invites::command::resetinvites(), moderate);
        add_mod(invites::command::rankadd(), moderate);
        add_mod(invites::command::rankremove(), moderate);
        add_mod(invites::command::rankrefresh(), moderate);
        add_mod(moderation::command::kick(), kick_perm);
        add_mod(moderation::command::ban(), ban_perm);
        add_mod(moderation::command::softban(), ban_perm);
        add_mod(moderation::command::hackban(), ban_perm);
        add_mod(moderation::command::unban(), ban_perm);

        commands
    };

    let options = poise::FrameworkOptions {
        commands,
        on_error: |err: poise::FrameworkError<'_, Data, Error>| Box::pin(on_error(err)),

        event_handler: |ctx, event, _framework: poise::FrameworkContext<'_, Data, _>, data| {
            Box::pin(async move {
                // ハンドラ同士はエラーを伝播させない: 1つの失敗で後続
                // （特にセキュリティ系）が飛ぶのを防ぐ。セキュリティ系を先に実行する。
                if let serenity::FullEvent::Message { new_message } = event {
                    log_handler_error(
                        "heat",
                        security::heat::handle_message(ctx, data, new_message).await,
                    )
                    .await;
                    log_handler_error(
                        "levels",
                        levels::handler::handle_message(ctx, data, new_message).await,
                    )
                    .await;
                }

                if let serenity::FullEvent::VoiceStateUpdate { new, .. } = event
                    && let Err(e) = music::handler::handle_voice_state_update(ctx, data, new).await
                {
                    tracing::error!("music ハンドラでエラー: {e}");
                }

                if let serenity::FullEvent::GuildMemberAddition { new_member } = event {
                    log_handler_error(
                        "join",
                        security::join::handle_member_add(ctx, data, new_member).await,
                    )
                    .await;
                    log_handler_error(
                        "invites",
                        invites::handler::handle_member_add(ctx, data, new_member).await,
                    )
                    .await;
                    log_handler_error(
                        "greeter",
                        greeter::handler::handle_member_add(ctx, data, new_member).await,
                    )
                    .await;
                }

                if let serenity::FullEvent::GuildAuditLogEntryCreate { entry, guild_id } = event {
                    log_handler_error(
                        "anti_nuke",
                        security::nuke::handle_audit_entry(ctx, data, *guild_id, entry).await,
                    )
                    .await;
                }

                if let serenity::FullEvent::GuildMemberUpdate { event, .. } = event
                    && event.guild_id == data.config.guild.guild_id
                {
                    let settings = security::settings(data);
                    log_handler_error(
                        "quarantine_hold",
                        security::quarantine::enforce_hold(
                            ctx,
                            data,
                            &settings,
                            event.guild_id,
                            event.user.id,
                            &event.roles,
                        )
                        .await
                        .map(|_| ()),
                    )
                    .await;
                }

                if let serenity::FullEvent::GuildMemberRemoval { guild_id, user, .. } = event {
                    log_handler_error(
                        "invites_remove",
                        invites::handler::handle_member_remove(ctx, data, *guild_id, user).await,
                    )
                    .await;
                }

                if let serenity::FullEvent::InviteCreate { data: invite } = event {
                    log_handler_error(
                        "invite_create",
                        invites::handler::handle_invite_create(
                            data,
                            invite.guild_id,
                            &invite.code,
                            invite.inviter.as_ref().map(|u| u.id.get()),
                            invite.uses as i64,
                        )
                        .await,
                    )
                    .await;
                }

                if let serenity::FullEvent::InviteDelete { data: invite } = event {
                    log_handler_error(
                        "invite_delete",
                        invites::handler::handle_invite_delete(data, invite.guild_id, &invite.code)
                            .await,
                    )
                    .await;
                }

                if let serenity::FullEvent::InteractionCreate { interaction } = event
                    && let serenity::Interaction::Component(comp) = interaction
                {
                    let custom_id = comp.data.custom_id.as_str();
                    let namespace = custom_id.split(':').next().unwrap_or("");

                    match namespace {
                        "captcha" => {
                            log_handler_error(
                                "captcha_component",
                                verify::handler::handle_component(ctx, data, comp).await,
                            )
                            .await
                        }
                        "proxy" => {
                            log_handler_error(
                                "proxy_component",
                                proxy::handler::handle_component(ctx, data, comp).await,
                            )
                            .await
                        }
                        _ => {
                            tracing::warn!("unknown component: {}", custom_id);
                        }
                    }
                }

                if let serenity::FullEvent::InteractionCreate { interaction } = event
                    && let serenity::Interaction::Modal(modal) = interaction
                {
                    let custom_id = modal.data.custom_id.as_str();
                    let namespace = custom_id.split(':').next().unwrap_or("");

                    match namespace {
                        "captcha" => {
                            log_handler_error(
                                "captcha_modal",
                                verify::handler::handle_modal(ctx, data, modal).await,
                            )
                            .await
                        }
                        _ => {
                            tracing::warn!("unknown modal: {}", custom_id);
                        }
                    }
                }
                Ok(())
            })
        },
        ..Default::default()
    };

    let framework = poise::Framework::builder()
        .options(options)
        .setup(move |ctx, ready, framework| {
            let config = config_for_setup.clone();
            let pool = pool_for_setup.clone();
            let settings = settings_for_setup.clone();
            Box::pin(async move {
                tracing::info!("Logged in as {}", ready.user.name);
                tracing::debug!(
                    "Intents: {}",
                    intents
                        .iter_names()
                        .map(|(s, _)| s)
                        .collect::<Vec<_>>()
                        .join(", ")
                );

                poise::builtins::register_in_guild(
                    ctx,
                    &framework.options().commands,
                    config.guild.guild_id,
                )
                .await?;

                settings.seed_from_config(&config).await?;

                let data = Data {
                    config,
                    pokemon_api: pokemon::api::PokemonApi::default(),
                    db: pool,
                    settings,
                    invite_cache: invites::InviteCache::default(),
                    security_state: security::SecurityState::default(),
                    // 音楽ストリーミング（songbird）用。曲の再生中ずっと読み続けるため
                    // 全体タイムアウトは付けず、接続確立だけに上限を設ける。
                    http_client: reqwest::Client::builder()
                        .connect_timeout(std::time::Duration::from_secs(10))
                        .build()
                        .unwrap_or_else(|_| reqwest::Client::new()),
                    music_state: music::MusicState::default(),
                };
                invites::handler::init_cache(ctx, &data).await;

                tokio::spawn(verify::handler::cleanup_task());

                Ok(data)
            })
        })
        .build();

    // Dashboard（任意）: OAuth の環境変数が揃えば同じプロセスで Web 管理画面を起動する。
    // bot 本体と DB・設定キャッシュを共有するので、設定変更は即時反映される。
    {
        let client_id = env::var("DISCORD_CLIENT_ID").ok();
        let client_secret = env::var("DISCORD_CLIENT_SECRET").ok();
        let public_url = env::var("DASHBOARD_PUBLIC_URL")
            .ok()
            .or_else(|| config.dashboard.public_url.clone());
        let bind = env::var("DASHBOARD_BIND").unwrap_or_else(|_| config.dashboard.bind.clone());
        if config.dashboard.enabled || client_id.is_some() {
            match (client_id, client_secret, public_url) {
                (Some(client_id), Some(client_secret), Some(public_url)) => {
                    // 短い鍵（空文字を含む）ではセッションの署名を推測・偽造されうる。
                    // 32バイト未満は使わず、一時的な鍵に切り替えて知らせる。
                    let session_secret = env::var("DASHBOARD_SESSION_SECRET")
                        .map(String::into_bytes)
                        .ok()
                        .filter(|secret| {
                            let long_enough = secret.len() >= 32;
                            if !long_enough {
                                tracing::error!(
                                    "DASHBOARD_SESSION_SECRET が短すぎます（32バイト以上が必要）。設定値は使いません"
                                );
                            }
                            long_enough
                        })
                        .unwrap_or_else(|| {
                            use rand::RngCore;
                            let mut buf = vec![0u8; 32];
                            rand::thread_rng().fill_bytes(&mut buf);
                            tracing::warn!(
                                "DASHBOARD_SESSION_SECRET 未設定のため一時的な鍵を使います（再起動でログインセッションが切れます）"
                            );
                            buf
                        });
                    let extra_owner_ids = match env::var("DASHBOARD_OWNER_IDS") {
                        Ok(raw) => {
                            let (ids, invalid) = web::auth::parse_owner_ids(&raw);
                            for token in &invalid {
                                tracing::warn!(
                                    "DASHBOARD_OWNER_IDS の項目を解釈できませんでした: {token}"
                                );
                            }
                            ids
                        }
                        Err(_) => Vec::new(),
                    };
                    let state = web::WebState {
                        config: config.clone(),
                        db: pool.clone(),
                        settings: settings.clone(),
                        http: std::sync::Arc::new(serenity::Http::new(&token)),
                        client_id,
                        client_secret,
                        public_url: public_url.trim_end_matches('/').to_string(),
                        session_secret,
                        extra_owner_ids,
                        started_at: db::now_unix(),
                    };
                    tokio::spawn(async move {
                        if let Err(e) = web::serve(state, &bind).await {
                            tracing::error!("Dashboard が停止しました: {e}");
                        }
                    });
                }
                _ => tracing::warn!(
                    "Dashboard が有効ですが DISCORD_CLIENT_ID / DISCORD_CLIENT_SECRET / 公開URL が不足しています"
                ),
            }
        }
    }

    let mut client = serenity::Client::builder(token, intents)
        .register_songbird()
        .framework(framework)
        .await?;

    client.start().await?;
    Ok(())
}
