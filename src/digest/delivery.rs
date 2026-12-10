use super::{build, due_date, subscription};
use crate::{config::Config, secrets};
use anyhow::Result;
use chrono::{DateTime, Utc};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::MultiPart,
    transport::smtp::authentication::Credentials,
};
use sqlx::SqlitePool;
use std::time::Duration;

pub trait Mailer: Send + Sync {
    fn send(&self, message: Message) -> impl std::future::Future<Output = Result<()>> + Send;
}
pub struct SmtpMailer(AsyncSmtpTransport<Tokio1Executor>);
impl SmtpMailer {
    pub async fn new(db: &SqlitePool, cfg: &Config) -> Result<Self> {
        cfg.digest.validate(cfg)?;
        let d = &cfg.digest;
        let mut builder = if d.starttls {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&d.smtp_host)?
        } else {
            AsyncSmtpTransport::<Tokio1Executor>::relay(&d.smtp_host)?
        }
        .port(d.smtp_port)
        .timeout(Some(Duration::from_secs(30)));
        if !d.smtp_username.is_empty() {
            let password = if let Some(path) = &d.password_file {
                secrets::read_token_file(std::path::Path::new(path))?
            } else {
                secrets::get(db, &cfg.tenant, "smtp_password").await?
            };
            builder = builder.credentials(Credentials::new(d.smtp_username.clone(), password));
        }
        Ok(Self(builder.build()))
    }
}
impl Mailer for SmtpMailer {
    async fn send(&self, message: Message) -> Result<()> {
        self.0.send(message).await?;
        Ok(())
    }
}
pub async fn tick(
    db: &SqlitePool,
    cfg: &Config,
    mailer: &impl Mailer,
    now: DateTime<Utc>,
) -> Result<()> {
    if !cfg.digest.enabled || cfg.demo {
        return Ok(());
    }
    sqlx::query("UPDATE digest_deliveries SET state='uncertain',finished_at=? WHERE tenant=? AND state='reserved' AND attempted_at<?")
        .bind(now.timestamp()).bind(&cfg.tenant).bind(now.timestamp()-300).execute(db).await?;
    for r in &cfg.digest.recipients {
        let s = subscription(db, &cfg.tenant, r).await?;
        let Some(date) = due_date(&s, now, cfg.digest.delivery_window_minutes)? else {
            continue;
        };
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE tenant=? AND id=?)")
                .bind(&cfg.tenant)
                .bind(&r.user_id)
                .fetch_one(db)
                .await?;
        if !exists {
            continue;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let inserted = sqlx::query("INSERT OR IGNORE INTO digest_deliveries(id,tenant,user_id,local_date,state,attempted_at) VALUES(?,?,?,?,'reserved',?)")
            .bind(&id).bind(&cfg.tenant).bind(&r.user_id).bind(date).bind(now.timestamp()).execute(db).await?.rows_affected();
        if inserted == 0 {
            continue;
        }
        let digest = build(db, cfg, &r.user_id, now.timestamp()).await?;
        // Recheck opt-out immediately before handing any content to the transport.
        let current = subscription(db, &cfg.tenant, r).await?;
        let state = if !current.enabled {
            "cancelled"
        } else if digest.items.is_empty() {
            "empty"
        } else {
            let message = Message::builder()
                .from(cfg.digest.from.parse()?)
                .to(r.email.parse()?)
                .subject("Your daily operational inbox")
                .multipart(MultiPart::alternative_plain_html(
                    digest.text(&cfg.public_origin),
                    digest.html(&cfg.public_origin)?,
                ))?;
            match tokio::time::timeout(Duration::from_secs(60), mailer.send(message)).await {
                Ok(Ok(())) => "sent",
                _ => "uncertain",
            }
        };
        let mut tx = db.begin().await?;
        sqlx::query("UPDATE digest_deliveries SET state=?,finished_at=?,item_count=? WHERE tenant=? AND id=?")
            .bind(state).bind(now.timestamp()).bind(digest.items.len() as i64).bind(&cfg.tenant).bind(&id).execute(&mut *tx).await?;
        if state == "sent" {
            for item in &digest.items {
                if item.reason == "Stale work" {
                    sqlx::query("INSERT INTO digest_stale_notices(tenant,user_id,item,activity,sent_at) VALUES(?,?,?,?,?) ON CONFLICT(tenant,user_id,item) DO UPDATE SET activity=excluded.activity,sent_at=excluded.sent_at")
                        .bind(&cfg.tenant).bind(&r.user_id).bind(&item.id).bind(item.activity).bind(now.timestamp()).execute(&mut *tx).await?;
                }
            }
        }
        tx.commit().await?;
        tracing::info!(delivery_id=%id, state, "Daily digest attempt recorded");
    }
    sqlx::query("DELETE FROM digest_deliveries WHERE tenant=? AND attempted_at<?")
        .bind(&cfg.tenant)
        .bind(now.timestamp() - 90 * 86400)
        .execute(db)
        .await?;
    Ok(())
}
pub async fn run(db: SqlitePool, cfg: Config, mailer: SmtpMailer) {
    let mut interval = tokio::time::interval(Duration::from_secs(60));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        if tick(&db, &cfg, &mailer, Utc::now()).await.is_err() {
            tracing::error!("Daily digest tick failed; reserved attempts will not be retried");
        }
    }
}
