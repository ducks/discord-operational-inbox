use crate::{config::Config, domain::Item, normalization::Message};
use anyhow::{Result, ensure};
use serde::Serialize;
use sqlx::SqlitePool;
#[derive(Debug, Clone, Serialize)]
pub struct Context {
    pub tenant: String,
    pub channel: String,
    pub watermark: i64,
    pub messages: Vec<Message>,
    pub existing: Vec<Item>,
}
pub async fn reconstruct(
    db: &SqlitePool,
    t: &str,
    c: &str,
    cfg: &Config,
) -> Result<Option<Context>> {
    let processed: i64 =
        sqlx::query_scalar("SELECT processed FROM channels WHERE tenant=? AND id=?")
            .bind(t)
            .bind(c)
            .fetch_one(db)
            .await?;
    let revisions:Vec<(i64,String)>=sqlx::query_as("SELECT r.seq,r.message FROM revisions r JOIN messages m ON m.tenant=r.tenant AND m.id=r.message WHERE r.tenant=? AND m.channel=? AND r.seq>? ORDER BY r.seq LIMIT ?").bind(t).bind(c).bind(processed).bind(cfg.max_batch as i64).fetch_all(db).await?;
    if revisions.is_empty() {
        return Ok(None);
    }
    let existing = crate::storage::items(db, t, c).await?;
    let mut bytes = serde_json::to_vec(&existing)?.len();
    ensure!(
        bytes < cfg.context_bytes / 2,
        "active item context exceeds configured budget; increase context_bytes"
    );
    let mut ctx = Context {
        tenant: t.into(),
        channel: c.into(),
        watermark: processed,
        messages: vec![],
        existing,
    };
    for (seq, id) in revisions {
        let m: Message = sqlx::query_as("SELECT * FROM messages WHERE tenant=? AND id=?")
            .bind(t)
            .bind(&id)
            .fetch_one(db)
            .await?;
        if ctx.messages.iter().any(|m| m.id == id) {
            ctx.watermark = seq;
            continue;
        }
        let size = serde_json::to_vec(&m)?.len();
        if bytes + size > cfg.context_bytes {
            ensure!(
                !ctx.messages.is_empty(),
                "single message exceeds context budget"
            );
            break;
        }
        bytes += size;
        ctx.watermark = seq;
        ctx.messages.push(m);
    }
    // Limited context from prior messages; same channel only even for cross-channel references.
    let earliest = ctx.messages.iter().map(|m| m.created).min().unwrap_or(0);
    let prior:Vec<Message>=sqlx::query_as("SELECT * FROM messages WHERE tenant=? AND channel=? AND deleted=0 AND created<=? ORDER BY created DESC LIMIT 12").bind(t).bind(c).bind(earliest).fetch_all(db).await?;
    for m in prior {
        if ctx.messages.iter().any(|x| x.id == m.id) {
            continue;
        }
        let size = serde_json::to_vec(&m)?.len();
        if bytes + size > cfg.context_bytes {
            continue;
        }
        bytes += size;
        ctx.messages.push(m);
    }
    ctx.messages.sort_by_key(|m| (m.created, m.edited));
    Ok(Some(ctx))
}
