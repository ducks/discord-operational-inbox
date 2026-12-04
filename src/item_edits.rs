//! Human-controlled, transactional restructuring of work within one authorized channel.
use crate::{auth::User, domain::Item};
use sqlx::{SqliteConnection, SqlitePool};

#[derive(Debug)]
pub enum EditError {
    Invalid,
    Conflict,
    NotFound,
    Database(sqlx::Error),
}
impl From<sqlx::Error> for EditError {
    fn from(e: sqlx::Error) -> Self {
        Self::Database(e)
    }
}
type Result<T> = std::result::Result<T, EditError>;

async fn load(db: &mut SqliteConnection, u: &User, id: &str, version: i64) -> Result<Item> {
    let item: Item = sqlx::query_as("SELECT i.* FROM items i JOIN channels c ON c.tenant=i.tenant AND c.id=i.channel WHERE i.tenant=? AND i.id=? AND c.included=1 AND (? OR EXISTS(SELECT 1 FROM grants g WHERE g.tenant=c.tenant AND g.channel=c.id AND g.user_id=?))")
        .bind(&u.tenant).bind(id).bind(u.admin).bind(&u.id).fetch_optional(&mut *db).await?.ok_or(EditError::NotFound)?;
    if item.version != version {
        return Err(EditError::Conflict);
    }
    let merged: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM item_links WHERE tenant=? AND source=? AND operation='merge')",
    )
    .bind(&u.tenant)
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    if merged {
        return Err(EditError::Conflict);
    }
    Ok(item)
}
async fn audit(
    db: &mut SqliteConnection,
    u: &User,
    old: Option<&Item>,
    id: &str,
    reason: &str,
) -> Result<()> {
    let after: Item = sqlx::query_as("SELECT * FROM items WHERE tenant=? AND id=?")
        .bind(&u.tenant)
        .bind(id)
        .fetch_one(&mut *db)
        .await?;
    sqlx::query("INSERT INTO audit(tenant,item,actor,at,before_json,after_json,reason,prompt_version) VALUES(?,?,?,?,?,?,?,'none')")
        .bind(&u.tenant).bind(id).bind(&u.name).bind(crate::now()).bind(old.map(|i| serde_json::to_string(i).unwrap())).bind(serde_json::to_string(&after).unwrap()).bind(reason).execute(db).await?;
    Ok(())
}
pub async fn merge(
    db: &SqlitePool,
    u: &User,
    source: &str,
    source_version: i64,
    target: &str,
    target_version: i64,
) -> Result<()> {
    if source == target {
        return Err(EditError::Invalid);
    }
    let mut tx = db.begin().await?;
    let from = load(&mut tx, u, source, source_version).await?;
    let into = load(&mut tx, u, target, target_version).await?;
    // Cross-channel merges would let later grant changes expose another channel's sources.
    if from.channel != into.channel {
        return Err(EditError::Invalid);
    }
    if matches!(into.status.as_str(), "resolved" | "dismissed" | "snoozed") {
        return Err(EditError::Invalid);
    }
    sqlx::query("INSERT OR IGNORE INTO item_sources(tenant,item,message) SELECT tenant,?,message FROM item_sources WHERE tenant=? AND item=?").bind(target).bind(&u.tenant).bind(source).execute(&mut *tx).await?;
    sqlx::query("UPDATE items SET human_locked=1,review=MAX(review,?),activity=MAX(activity,?),version=version+1 WHERE tenant=? AND id=?").bind(from.review).bind(from.activity).bind(&u.tenant).bind(target).execute(&mut *tx).await?;
    sqlx::query("UPDATE items SET status='dismissed',human_locked=1,snoozed_until=NULL,version=version+1 WHERE tenant=? AND id=?").bind(&u.tenant).bind(source).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO item_links(tenant,source,target,operation) VALUES(?,?,?,'merge')")
        .bind(&u.tenant)
        .bind(source)
        .bind(target)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut tx,
        u,
        Some(&from),
        source,
        "Human merge: duplicate dismissed; history retained",
    )
    .await?;
    audit(
        &mut tx,
        u,
        Some(&into),
        target,
        "Human merge: source evidence added; target fields retained",
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
pub struct Split<'a> {
    pub version: i64,
    pub title: &'a str,
    pub description: &'a str,
    pub remaining_title: &'a str,
    pub remaining_description: &'a str,
    pub message: &'a str,
}
pub async fn split(db: &SqlitePool, u: &User, id: &str, f: Split<'_>) -> Result<String> {
    for title in [f.title, f.remaining_title] {
        if title.trim().is_empty() || title.len() > 200 {
            return Err(EditError::Invalid);
        }
    }
    for description in [f.description, f.remaining_description] {
        if description.trim().is_empty() || description.len() > 8000 {
            return Err(EditError::Invalid);
        }
    }
    let mut tx = db.begin().await?;
    let old = load(&mut tx, u, id, f.version).await?;
    if matches!(old.status.as_str(), "resolved" | "dismissed" | "snoozed") {
        return Err(EditError::Invalid);
    }
    let valid: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM item_sources s JOIN messages m ON m.tenant=s.tenant AND m.id=s.message WHERE s.tenant=? AND s.item=? AND s.message=? AND m.channel=? AND m.deleted=0)").bind(&u.tenant).bind(id).bind(f.message).bind(&old.channel).fetch_one(&mut *tx).await?;
    if !valid {
        return Err(EditError::Invalid);
    }
    let new = uuid::Uuid::new_v4().to_string();
    // Ownership and deadlines must be set deliberately for the new task, not copied by inference.
    sqlx::query("INSERT INTO items(id,tenant,channel,identity,kind,title,description,basis,confidence,status,created,activity,human_locked) VALUES(?,?,?,?,'action',?,?,'{}',1,'open',?,?,1)")
        .bind(&new).bind(&u.tenant).bind(&old.channel).bind(format!("human-split-{new}")).bind(f.title.trim()).bind(f.description.trim()).bind(crate::now()).bind(old.activity).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO item_sources(tenant,item,message) VALUES(?,?,?)")
        .bind(&u.tenant)
        .bind(&new)
        .bind(f.message)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE items SET title=?,description=?,human_locked=1,version=version+1 WHERE tenant=? AND id=?").bind(f.remaining_title.trim()).bind(f.remaining_description.trim()).bind(&u.tenant).bind(id).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO item_links(tenant,source,target,operation) VALUES(?,?,?,'split')")
        .bind(&u.tenant)
        .bind(id)
        .bind(&new)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut tx,
        u,
        Some(&old),
        id,
        "Human split: remaining work clarified; original evidence retained",
    )
    .await?;
    audit(
        &mut tx,
        u,
        None,
        &new,
        "Human split: separate task created with selected evidence",
    )
    .await?;
    tx.commit().await?;
    Ok(new)
}
