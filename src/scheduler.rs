use crate::{config::Config, llm::Provider, notifications::Notifications};
use anyhow::Result;
use sqlx::SqlitePool;
use std::sync::Arc;
pub async fn drain(
    db: &SqlitePool,
    cfg: &Config,
    provider: &dyn Provider,
    events: &Notifications,
) -> Result<usize> {
    let mut count = 0;
    while let Some((t, c)) = crate::storage::claim_job(db).await? {
        let result = async {
            if let Some(ctx) = crate::conversation::reconstruct(db, &t, &c, cfg).await? {
                let output = provider.extract(&ctx).await?;
                count += crate::reconciliation::apply(db, &ctx, output).await?;
                events.changed(&t);
            } else {
                sqlx::query("DELETE FROM jobs WHERE tenant=? AND channel=?")
                    .bind(&t)
                    .bind(&c)
                    .execute(db)
                    .await?;
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(error) = result {
            tracing::warn!(tenant=%t,channel=%c,%error,"processing failed; retry scheduled (content omitted)");
            crate::storage::fail_job(db, &t, &c).await?;
        }
    }
    Ok(count)
}
pub async fn run(
    db: SqlitePool,
    cfg: Config,
    provider: Option<Arc<dyn Provider>>,
    events: Notifications,
) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(cfg.interval_seconds));
    loop {
        tick.tick().await;
        if let Some(p) = &provider
            && drain(&db, &cfg, p.as_ref(), &events).await.is_err()
        {
            tracing::error!("queue worker failed");
        }
        if crate::storage::retention(&db, cfg.retention_days)
            .await
            .is_err()
        {
            tracing::error!("retention failed");
        }
        if wake_snoozes(&db, &events).await.is_err() {
            tracing::error!("snooze scheduler failed");
        }
    }
}
async fn wake_snoozes(db: &SqlitePool, events: &Notifications) -> Result<()> {
    let mut tx = db.begin().await?;
    let items: Vec<crate::domain::Item> =
        sqlx::query_as("SELECT * FROM items WHERE status='snoozed' AND snoozed_until<=?")
            .bind(crate::now())
            .fetch_all(&mut *tx)
            .await?;
    for i in items {
        sqlx::query("UPDATE items SET status='open',snoozed_until=NULL,version=version+1 WHERE id=? AND tenant=?").bind(&i.id).bind(&i.tenant).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO audit(tenant,item,actor,at,before_json,after_json,reason,prompt_version) VALUES(?,?,'scheduler',?,?,?, 'Snooze expired; human lock preserved','none')").bind(&i.tenant).bind(&i.id).bind(crate::now()).bind(serde_json::to_string(&i)?).bind("{\"status\":\"open\"}").execute(&mut *tx).await?;
        events.changed(&i.tenant);
    }
    tx.commit().await?;
    Ok(())
}
