use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use discord_operational_inbox::{self as inbox, config::Config, platform::Adapter};
use std::sync::Arc;
#[derive(Parser)]
struct Cli {
    #[arg(long, default_value = "config/local.toml")]
    config: String,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Serve,
    Demo,
    Eval,
    CheckConfig,
    CreateUser {
        #[arg(long)]
        name: String,
        #[arg(long)]
        admin: bool,
    },
    Grant {
        #[arg(long)]
        user: String,
        #[arg(long)]
        channel: String,
    },
    SetSecret {
        #[arg(long)]
        name: String,
    },
    Disconnect {
        #[arg(long)]
        server: String,
    },
    Discover,
}
#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "discord_operational_inbox=info".into()),
        )
        .init();
    let cli = Cli::parse();
    if matches!(cli.command, Command::Eval) {
        return inbox::demo::evaluate().await;
    }
    let path = if matches!(cli.command, Command::Demo) {
        "config/demo.toml"
    } else {
        &cli.config
    };
    let cfg = Config::load(path)?;
    if matches!(cli.command, Command::CheckConfig) {
        println!("Configuration valid.");
        return Ok(());
    }
    std::fs::create_dir_all("data")?;
    let db = inbox::storage::connect(&cfg.database).await?;
    inbox::storage::tenant(&db, &cfg.tenant, &cfg.tenant_name).await?;
    match cli.command {
        Command::CreateUser { name, admin } => {
            let (id, token) = inbox::auth::create_user(&db, &cfg.tenant, &name, admin).await?;
            println!("User ID: {id}\nAccess token (shown once): {token}");
            return Ok(());
        }
        Command::Grant { user, channel } => {
            sqlx::query("INSERT OR IGNORE INTO grants VALUES(?,?,?)")
                .bind(&cfg.tenant)
                .bind(user)
                .bind(channel)
                .execute(&db)
                .await?;
            return Ok(());
        }
        Command::SetSecret { name } => {
            ensure!(
                matches!(name.as_str(), "discord_token" | "llm_key" | "smtp_password"),
                "supported secret names: discord_token, llm_key, smtp_password"
            );
            use std::io::Read;
            let mut value = String::new();
            std::io::stdin().read_to_string(&mut value)?;
            ensure!(
                !value.trim().is_empty(),
                "secret must be supplied via stdin"
            );
            inbox::secrets::put(&db, &cfg.tenant, &name, value.trim()).await?;
            println!("Credential encrypted and stored.");
            return Ok(());
        }
        Command::Disconnect { server } => {
            ensure!(
                !cfg.discord.enabled || !cfg.discord.servers.contains(&server),
                "remove server from configuration and restart before disconnecting"
            );
            inbox::storage::disconnect(&db, &cfg.tenant, &server).await?;
            return Ok(());
        }
        Command::Discover => {
            ensure!(
                cfg.discord.enabled,
                "enable authorized Discord ingestion first"
            );
            let token =
                inbox::secrets::discord_token(&db, &cfg.tenant, cfg.discord.token_file.as_deref())
                    .await?;
            inbox::platform::discord::DiscordAdapter::new(db.clone(), cfg.clone(), token)
                .discover()
                .await?;
            let rows: Vec<(String, String, bool)> =
                sqlx::query_as("SELECT id,name,included FROM channels WHERE tenant=?")
                    .bind(&cfg.tenant)
                    .fetch_all(&db)
                    .await?;
            for (id, name, included) in rows {
                println!("{id}\t{name}\tincluded={included}");
            }
            return Ok(());
        }
        _ => {}
    }
    // Revoke configuration scopes before either worker or HTTP server starts.
    if !cfg.demo {
        let channels: Vec<(String, String)> =
            sqlx::query_as("SELECT id,server FROM channels WHERE tenant=?")
                .bind(&cfg.tenant)
                .fetch_all(&db)
                .await?;
        for (id, server) in channels {
            let include = cfg.discord.enabled
                && cfg.discord.servers.contains(&server)
                && cfg.discord.include.contains(&id)
                && !cfg.discord.exclude.contains(&id);
            sqlx::query("UPDATE channels SET included=? WHERE tenant=? AND id=?")
                .bind(include)
                .bind(&cfg.tenant)
                .bind(&id)
                .execute(&db)
                .await?;
        }
    }
    let events = inbox::notifications::Notifications::default();
    let provider: Option<Arc<dyn inbox::llm::Provider>> = if cfg.demo {
        sqlx::query("INSERT OR IGNORE INTO users(id,tenant,name,token_hash,admin) VALUES('demo-admin',?,'Demo operator',?,1)").bind(&cfg.tenant).bind(inbox::auth::hash("local-synthetic-demo")).execute(&db).await?;
        inbox::demo::seed(&db, &cfg, false).await?;
        Some(Arc::new(inbox::llm::mock::Mock::fixtures()?))
    } else if cfg.llm.enabled {
        Some(Arc::new(inbox::llm::openai::OpenAi::new(
            cfg.llm.clone(),
            inbox::secrets::llm_key(&db, &cfg.tenant, cfg.llm.key_file.as_deref()).await?,
        )?))
    } else {
        None
    };
    let discord = if cfg.discord.enabled {
        let token =
            inbox::secrets::discord_token(&db, &cfg.tenant, cfg.discord.token_file.as_deref())
                .await?;
        let adapter = inbox::platform::discord::DiscordAdapter::new(db.clone(), cfg.clone(), token);
        Some(tokio::spawn(async move {
            loop {
                if let Err(error) = adapter.run().await {
                    tracing::error!(%error, "Discord client stopped; restarting in 30 seconds");
                }
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            }
        }))
    } else {
        None
    };
    let digest_worker = if cfg.digest.enabled {
        let mailer = inbox::digest::SmtpMailer::new(&db, &cfg).await?;
        Some(tokio::spawn(inbox::digest::run(
            db.clone(),
            cfg.clone(),
            mailer,
        )))
    } else {
        None
    };
    let worker = tokio::spawn(inbox::scheduler::run(
        db.clone(),
        cfg.clone(),
        provider,
        events.clone(),
    ));
    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!(address=%cfg.bind,demo=cfg.demo,"Operational Inbox ready");
    axum::serve(
        listener,
        inbox::web::router(inbox::web::App {
            db: db.clone(),
            cfg,
            events,
        }),
    )
    .with_graceful_shutdown(async {
        #[cfg(unix)]
        {
            let mut terminate =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("install SIGTERM handler");
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = terminate.recv() => {} }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
    })
    .await?;
    worker.abort();
    if let Some(worker) = digest_worker {
        worker.abort();
    }
    if let Some(d) = discord {
        d.abort();
    }
    db.close().await;
    Ok(())
}
