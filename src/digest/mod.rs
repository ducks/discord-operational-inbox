mod config;
mod content;
mod delivery;
use anyhow::{Result, ensure};
use chrono::{DateTime, Timelike, Utc};
pub use config::{DigestConfig, Recipient, schedule};
pub use content::{Digest, DigestItem, build};
pub use delivery::{Mailer, SmtpMailer, run, tick};
use sqlx::SqlitePool;

#[derive(Clone, sqlx::FromRow)]
pub struct Subscription {
    pub destination: String,
    pub enabled: bool,
    pub local_time: String,
    pub timezone: String,
}
pub async fn subscription(
    db: &SqlitePool,
    tenant: &str,
    recipient: &Recipient,
) -> Result<Subscription> {
    let saved: Option<Subscription> = sqlx::query_as("SELECT destination,enabled,local_time,timezone FROM digest_subscriptions WHERE tenant=? AND user_id=?")
        .bind(tenant).bind(&recipient.user_id).fetch_optional(db).await?;
    Ok(saved
        .filter(|s| s.destination == recipient.email)
        .unwrap_or_else(|| Subscription {
            destination: recipient.email.clone(),
            enabled: false,
            local_time: recipient.local_time.clone(),
            timezone: recipient.timezone.clone(),
        }))
}
pub async fn save_subscription(
    db: &SqlitePool,
    tenant: &str,
    recipient: &Recipient,
    enabled: bool,
    time: &str,
    timezone: &str,
) -> Result<()> {
    schedule(time, timezone)?;
    ensure!(
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM users WHERE tenant=? AND id=?)")
            .bind(tenant)
            .bind(&recipient.user_id)
            .fetch_one(db)
            .await?,
        "unknown digest user"
    );
    sqlx::query("INSERT INTO digest_subscriptions(tenant,user_id,destination,enabled,local_time,timezone) VALUES(?,?,?,?,?,?) ON CONFLICT(tenant,user_id) DO UPDATE SET destination=excluded.destination,enabled=excluded.enabled,local_time=excluded.local_time,timezone=excluded.timezone")
        .bind(tenant).bind(&recipient.user_id).bind(&recipient.email).bind(enabled).bind(time).bind(timezone).execute(db).await?;
    Ok(())
}
/// Uses wall-clock minutes; a missing DST time is eligible after the clock jump.
/// Repeated times map to the same local date and are deduplicated in SQLite.
pub fn due_date(
    subscription: &Subscription,
    now: DateTime<Utc>,
    window: i64,
) -> Result<Option<String>> {
    let (time, zone) = schedule(&subscription.local_time, &subscription.timezone)?;
    let local = now.with_timezone(&zone);
    let elapsed =
        i64::from(local.hour() * 60 + local.minute()) - i64::from(time.hour() * 60 + time.minute());
    Ok((subscription.enabled && elapsed >= 0 && elapsed < window)
        .then(|| local.date_naive().to_string()))
}
#[derive(sqlx::FromRow)]
pub struct DeliveryRecord {
    pub local_date: String,
    pub state: String,
    pub item_count: i64,
}
pub async fn history(db: &SqlitePool, tenant: &str, user: &str) -> Result<Vec<DeliveryRecord>> {
    Ok(sqlx::query_as("SELECT local_date,state,item_count FROM digest_deliveries WHERE tenant=? AND user_id=? ORDER BY attempted_at DESC LIMIT 14")
        .bind(tenant).bind(user).fetch_all(db).await?)
}
