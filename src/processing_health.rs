//! Durable per-channel ingestion observations. These are not gateway connectivity claims.
use crate::auth::User;
use sqlx::SqlitePool;
#[derive(sqlx::FromRow)]
pub struct ChannelHealth {
    pub name: String,
    pub last_success: Option<i64>,
    pub last_received: Option<i64>,
    pub sync_failed: bool,
    pub backfill_done: bool,
    pub pending: bool,
    pub failed: bool,
    pub lease: i64,
    pub attempts: i64,
    pub revisions: i64,
}
impl ChannelHealth {
    pub fn sync_label(&self, now: i64, stale_seconds: i64) -> &'static str {
        if self.sync_failed {
            "Last sync attempt failed"
        } else if self.last_success.is_none() {
            "Not yet checked"
        } else if self.last_success.is_some_and(|t| t < now - stale_seconds) {
            "Sync check overdue"
        } else {
            "Recently checked"
        }
    }
    pub fn success_label(&self) -> String {
        timestamp(self.last_success)
    }
    pub fn received_label(&self) -> String {
        timestamp(self.last_received)
    }
    pub fn processing_label(&self, now: i64) -> &'static str {
        if self.failed {
            "Failed — retry required"
        } else if self.pending && self.lease > now {
            "Processing"
        } else if self.pending && self.attempts > 0 {
            "Waiting to retry"
        } else if self.pending || self.revisions > 0 {
            "Queued"
        } else {
            "No pending analysis"
        }
    }
}
pub fn timestamp(value: Option<i64>) -> String {
    value
        .and_then(|n| chrono::DateTime::from_timestamp(n, 0))
        .map(|d| d.format("%b %d, %Y %H:%M UTC").to_string())
        .unwrap_or_else(|| "Not yet recorded".into())
}
pub async fn record_sync(
    db: &SqlitePool,
    tenant: &str,
    channel: &str,
    success: bool,
) -> Result<(), sqlx::Error> {
    let now = crate::now();
    sqlx::query("INSERT INTO ingestion_health(tenant,channel,last_attempt,last_success,sync_failed) VALUES(?,?,?,?,?) ON CONFLICT(tenant,channel) DO UPDATE SET last_attempt=excluded.last_attempt,last_success=COALESCE(excluded.last_success,ingestion_health.last_success),sync_failed=excluded.sync_failed")
        .bind(tenant).bind(channel).bind(now).bind(if success {Some(now)} else {None}).bind(!success).execute(db).await?;
    Ok(())
}
pub async fn channels(db: &SqlitePool, u: &User) -> Result<Vec<ChannelHealth>, sqlx::Error> {
    sqlx::query_as("SELECT c.name,h.last_success,h.last_received,COALESCE(h.sync_failed,0) AS sync_failed,COALESCE(cp.history_done,0) AS backfill_done,j.channel IS NOT NULL AS pending,COALESCE(j.failed,0) AS failed,COALESCE(j.lease,0) AS lease,COALESCE(j.attempts,0) AS attempts,(SELECT COUNT(*) FROM revisions r JOIN messages m ON m.tenant=r.tenant AND m.id=r.message WHERE r.tenant=c.tenant AND m.channel=c.id AND r.seq>c.processed) AS revisions FROM channels c LEFT JOIN ingestion_health h ON h.tenant=c.tenant AND h.channel=c.id LEFT JOIN checkpoints cp ON cp.tenant=c.tenant AND cp.channel=c.id LEFT JOIN jobs j ON j.tenant=c.tenant AND j.channel=c.id WHERE c.tenant=? AND c.included=1 AND (? OR EXISTS(SELECT 1 FROM grants g WHERE g.tenant=c.tenant AND g.channel=c.id AND g.user_id=?)) ORDER BY c.name")
        .bind(&u.tenant).bind(u.admin).bind(&u.id).fetch_all(db).await
}
