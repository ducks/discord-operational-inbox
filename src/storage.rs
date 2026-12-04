use crate::{domain::Item, normalization::Message, now};
use anyhow::{Result, ensure};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};
use std::{str::FromStr, time::Duration};

pub async fn connect(url: &str) -> Result<SqlitePool> {
    let opts = SqliteConnectOptions::from_str(url)?
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_secs(10));
    let db = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(opts)
        .await?;
    sqlx::migrate!().run(&db).await?;
    Ok(db)
}
pub async fn tenant(db: &SqlitePool, id: &str, name: &str) -> Result<()> {
    sqlx::query("INSERT INTO tenants VALUES(?,?) ON CONFLICT(id) DO UPDATE SET name=excluded.name")
        .bind(id)
        .bind(name)
        .execute(db)
        .await?;
    Ok(())
}
#[expect(
    clippy::too_many_arguments,
    reason = "Maps a channel record at the storage boundary"
)]
pub async fn channel(
    db: &SqlitePool,
    tenant: &str,
    server: &str,
    server_name: &str,
    id: &str,
    name: &str,
    parent: Option<&str>,
    included: bool,
) -> Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "INSERT INTO servers VALUES(?,?,?) ON CONFLICT(tenant,id) DO UPDATE SET name=excluded.name",
    )
    .bind(tenant)
    .bind(server)
    .bind(server_name)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO channels(tenant,id,server,name,parent,included) VALUES(?,?,?,?,?,?) ON CONFLICT(tenant,id) DO UPDATE SET name=excluded.name,parent=excluded.parent,included=excluded.included").bind(tenant).bind(id).bind(server).bind(name).bind(parent).bind(included).execute(&mut *tx).await?;
    sqlx::query("INSERT OR IGNORE INTO checkpoints(tenant,channel) VALUES(?,?)")
        .bind(tenant)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
pub async fn ingest(db: &SqlitePool, m: &Message) -> Result<bool> {
    let mut tx = db.begin().await?;
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channels WHERE tenant=? AND id=? AND included=1)",
    )
    .bind(&m.tenant)
    .bind(&m.channel)
    .fetch_one(&mut *tx)
    .await?;
    if !allowed {
        return Ok(false);
    }
    let old = sqlx::query_as::<_, Message>("SELECT * FROM messages WHERE tenant=? AND id=?")
        .bind(&m.tenant)
        .bind(&m.id)
        .fetch_optional(&mut *tx)
        .await?;
    let edited_existing = old.is_some();
    if let Some(old) = old {
        // Tombstones cannot be resurrected by a delayed REST response.
        if old.deleted
            || old.edited > m.edited
            || (old.edited == m.edited && old.content == m.content && old.deleted == m.deleted)
        {
            return Ok(false);
        }
        ensure!(old.channel == m.channel, "message channel cannot change");
    }
    sqlx::query("INSERT INTO ingestion_health(tenant,channel,last_received) VALUES(?,?,?) ON CONFLICT(tenant,channel) DO UPDATE SET last_received=excluded.last_received").bind(&m.tenant).bind(&m.channel).bind(now()).execute(&mut *tx).await?;
    let content = if m.deleted { "" } else { &m.content };
    sqlx::query("INSERT INTO messages VALUES(?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(tenant,id) DO UPDATE SET content=excluded.content,edited=excluded.edited,deleted=excluded.deleted,reply_to=excluded.reply_to").bind(&m.tenant).bind(&m.id).bind(&m.channel).bind(&m.author).bind(&m.author_name).bind(content).bind(m.created).bind(m.edited).bind(&m.reply_to).bind(&m.thread).bind(m.deleted).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO revisions(tenant,message) VALUES(?,?)")
        .bind(&m.tenant)
        .bind(&m.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO jobs(tenant,channel) VALUES(?,?) ON CONFLICT(tenant,channel) DO UPDATE SET available=0,failed=0,attempts=0").bind(&m.tenant).bind(&m.channel).execute(&mut *tx).await?;
    if edited_existing && !m.deleted {
        sqlx::query("UPDATE items SET review=1,version=version+1 WHERE tenant=? AND id IN (SELECT item FROM item_sources WHERE tenant=? AND message=?)")
            .bind(&m.tenant).bind(&m.tenant).bind(&m.id).execute(&mut *tx).await?;
    }
    if m.deleted {
        let affected=sqlx::query_as::<_,Item>("SELECT * FROM items WHERE tenant=? AND id IN (SELECT item FROM item_sources WHERE tenant=? AND message=?)").bind(&m.tenant).bind(&m.tenant).bind(&m.id).fetch_all(&mut *tx).await?;
        for item in affected {
            // Remove potentially quoted deleted content from all derivative snapshots.
            sqlx::query("DELETE FROM audit WHERE tenant=? AND item=?")
                .bind(&m.tenant)
                .bind(&item.id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE items SET review=1,title='Source deleted — review required',description='',owner=NULL,requester=NULL,due=NULL,version=version+1 WHERE tenant=? AND id=?").bind(&m.tenant).bind(&item.id).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO audit(tenant,item,actor,at,after_json,reason,prompt_version) VALUES(?,?,'system',?,'{}','Source deleted; derived content redacted, status preserved','none')").bind(&m.tenant).bind(&item.id).bind(now()).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(true)
}
pub async fn delete_message(db: &SqlitePool, tenant: &str, channel: &str, id: &str) -> Result<()> {
    let old = sqlx::query_as::<_, Message>("SELECT * FROM messages WHERE tenant=? AND id=?")
        .bind(tenant)
        .bind(id)
        .fetch_optional(db)
        .await?;
    let mut m = old.unwrap_or(Message {
        tenant: tenant.into(),
        id: id.into(),
        channel: channel.into(),
        author: String::new(),
        author_name: String::new(),
        content: String::new(),
        created: now(),
        edited: now(),
        reply_to: None,
        thread: None,
        deleted: false,
    });
    m.deleted = true;
    m.edited = now();
    m.content.clear();
    ingest(db, &m).await?;
    Ok(())
}
pub async fn items(db: &SqlitePool, tenant: &str, channel: &str) -> Result<Vec<Item>> {
    Ok(sqlx::query_as(
        "SELECT * FROM items WHERE tenant=? AND channel=? ORDER BY activity DESC LIMIT 100",
    )
    .bind(tenant)
    .bind(channel)
    .fetch_all(db)
    .await?)
}
pub async fn disconnect(db: &SqlitePool, tenant: &str, server: &str) -> Result<()> {
    sqlx::query("DELETE FROM servers WHERE tenant=? AND id=?")
        .bind(tenant)
        .bind(server)
        .execute(db)
        .await?;
    Ok(())
}
pub async fn retention(db: &SqlitePool, days: i64) -> Result<()> {
    let cutoff = now() - days * 86400;
    let mut tx = db.begin().await?;
    // Delete derived artifacts before sources, including human snapshots containing old quotes.
    sqlx::query("DELETE FROM items WHERE id IN (SELECT s.item FROM item_sources s JOIN messages m ON m.tenant=s.tenant AND m.id=s.message WHERE m.created<?)").bind(cutoff).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM messages WHERE created<?")
        .bind(cutoff)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM runs WHERE at<?")
        .bind(cutoff)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE expires<?")
        .bind(now())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
pub async fn claim_job(db: &SqlitePool) -> Result<Option<(String, String)>> {
    let row=sqlx::query("UPDATE jobs SET lease=? WHERE rowid=(SELECT j.rowid FROM jobs j JOIN channels c ON c.tenant=j.tenant AND c.id=j.channel WHERE c.included=1 AND j.failed=0 AND j.available<=? AND j.lease<? ORDER BY j.available LIMIT 1) RETURNING tenant,channel").bind(now()+180).bind(now()).bind(now()).fetch_optional(db).await?;
    Ok(row.map(|r| (r.get("tenant"), r.get("channel"))))
}
pub async fn fail_job(db: &SqlitePool, t: &str, c: &str) -> Result<()> {
    // Deliberately do not persist provider error bodies or credentials.
    sqlx::query("UPDATE jobs SET attempts=attempts+1,lease=0,available=?+MIN(3600,10*(1 << MIN(attempts,8))),failed=(attempts>=4),error='Processing failed; inspect sanitized service logs or retry' WHERE tenant=? AND channel=?").bind(now()).bind(t).bind(c).execute(db).await?;
    Ok(())
}
