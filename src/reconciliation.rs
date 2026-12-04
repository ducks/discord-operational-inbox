use crate::{
    conversation::Context,
    domain::*,
    llm::{Output, PROMPT_VERSION},
    now,
};
use anyhow::{Result, ensure};
use sqlx::SqlitePool;
fn quote(ctx: &Context, id: &str, text: &str) -> bool {
    !text.trim().is_empty()
        && ctx
            .messages
            .iter()
            .any(|m| m.id == id && !m.deleted && m.content.contains(text))
}
pub fn validate(p: &Proposal, ctx: &Context) -> Result<()> {
    ensure!(
        !p.title.trim().is_empty()
            && p.title.len() <= 200
            && p.description.len() <= 8000
            && !p.identity.trim().is_empty()
            && p.identity.len() <= 200,
        "invalid item text"
    );
    ensure!(
        p.confidence.is_finite() && (0.0..=1.0).contains(&p.confidence),
        "invalid confidence"
    );
    ensure!(
        !p.sources.is_empty()
            && p.sources.len() <= 40
            && p.sources
                .iter()
                .all(|id| ctx.messages.iter().any(|m| m.id == *id && !m.deleted)),
        "unknown/deleted source"
    );
    ensure!(
        p.sources.iter().any(|id| quote(ctx, id, &p.evidence)),
        "evidence must be a source quote"
    );
    for c in [&p.owner, &p.requester].into_iter().flatten() {
        ensure!(
            c.value.len() <= 200
                && !c.value.is_empty()
                && p.sources.contains(&c.message)
                && quote(ctx, &c.message, &c.quote),
            "unsupported party claim"
        );
        ensure!(
            ctx.messages.iter().any(|m| m.id == c.message
                && (m.author == c.value || m.author_name == c.value || c.quote.contains(&c.value))),
            "party absent from evidence"
        );
    }
    if let Some(d) = &p.due {
        ensure!(
            deadline_supported(d, ctx),
            "deadline does not match a supported date in the evidence"
        );
        ensure!(
            p.sources.contains(&d.message)
                && quote(ctx, &d.message, &d.quote)
                && chrono::DateTime::from_timestamp(d.unix, 0).is_some(),
            "unsupported deadline"
        );
    }
    ensure!(
        !matches!(p.status, Status::Dismissed | Status::Snoozed),
        "human-only state"
    );
    if p.status == Status::Resolved {
        ensure!(
            p.explicit_resolution && p.confidence >= 0.9 && p.basis == Basis::Explicit,
            "ambiguous resolution"
        );
    }
    if let Some(id) = &p.existing_id {
        ensure!(
            ctx.existing
                .iter()
                .any(|i| i.id == *id && i.channel == ctx.channel && i.tenant == ctx.tenant),
            "out-of-scope existing item"
        );
    }
    Ok(())
}
pub async fn apply(db: &SqlitePool, ctx: &Context, output: Output) -> Result<usize> {
    ensure!(
        output.extraction.items.len() <= 100,
        "too many extracted items"
    );
    // Validate the entire response before any mutation.
    for p in &output.extraction.items {
        validate(p, ctx)?;
    }
    let mut tx = db.begin().await?;
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channels WHERE tenant=? AND id=? AND included=1)",
    )
    .bind(&ctx.tenant)
    .bind(&ctx.channel)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(allowed, "channel authorization revoked");
    // A delete/edit during the model request invalidates the snapshot; retry fresh context.
    for m in &ctx.messages {
        let current: Option<(String, i64, bool)> =
            sqlx::query_as("SELECT content,edited,deleted FROM messages WHERE tenant=? AND id=?")
                .bind(&ctx.tenant)
                .bind(&m.id)
                .fetch_optional(&mut *tx)
                .await?;
        ensure!(
            current == Some((m.content.clone(), m.edited, m.deleted)),
            "source changed during extraction"
        );
    }
    let mut changed = 0;
    for p in output.extraction.items {
        let old: Option<Item> = if let Some(id) = &p.existing_id {
            sqlx::query_as("SELECT * FROM items WHERE tenant=? AND channel=? AND id=?")
                .bind(&ctx.tenant)
                .bind(&ctx.channel)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
        } else {
            sqlx::query_as("SELECT * FROM items WHERE tenant=? AND channel=? AND (identity=? OR lower(title)=lower(?)) LIMIT 1").bind(&ctx.tenant).bind(&ctx.channel).bind(&p.identity).bind(&p.title).fetch_optional(&mut *tx).await?
        };
        let activity = ctx
            .messages
            .iter()
            .filter(|m| p.sources.contains(&m.id))
            .map(|m| m.edited.max(m.created))
            .max()
            .unwrap_or(0);
        if let Some(ref old) = old {
            if old.human_locked {
                sqlx::query("INSERT INTO audit(tenant,item,actor,at,after_json,reason,prompt_version) VALUES(?,?,'model',?,'{}','Proposal skipped: human correction takes precedence',?)").bind(&ctx.tenant).bind(&old.id).bind(now()).bind(PROMPT_VERSION).execute(&mut *tx).await?;
                continue;
            }
            if activity < old.activity {
                continue;
            }
        }
        let id = old
            .as_ref()
            .map(|i| i.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let owner = p
            .owner
            .as_ref()
            .map(|c| c.value.clone())
            .or_else(|| old.as_ref().and_then(|i| i.owner.clone()));
        let requester = p
            .requester
            .as_ref()
            .map(|c| c.value.clone())
            .or_else(|| old.as_ref().and_then(|i| i.requester.clone()));
        let due = p
            .due
            .as_ref()
            .map(|d| d.unix)
            .or_else(|| old.as_ref().and_then(|i| i.due));
        if old.as_ref().is_some_and(|i| {
            !i.review
                && activity == i.activity
                && i.title == p.title
                && i.description == p.description
                && i.status == p.status.as_str()
                && i.owner == owner
                && i.requester == requester
                && i.due == due
        }) {
            continue;
        }
        let created = old.as_ref().map(|i| i.created).unwrap_or_else(|| {
            ctx.messages
                .iter()
                .filter(|m| p.sources.contains(&m.id))
                .map(|m| m.created)
                .min()
                .unwrap_or(activity)
        });
        let previous: serde_json::Value = old
            .as_ref()
            .and_then(|i| serde_json::from_str(&i.basis).ok())
            .unwrap_or_default();
        let mut basis = serde_json::json!({"classification":p.basis,"owner":p.owner.as_ref().map(|x|&x.basis),"requester":p.requester.as_ref().map(|x|&x.basis),"due":p.due.as_ref().map(|x|&x.basis)});
        for field in ["owner", "requester", "due"] {
            if basis[field].is_null() {
                basis[field] = previous[field].clone();
            }
        }
        let basis = serde_json::to_string(&basis)?;
        sqlx::query("INSERT INTO items(id,tenant,channel,identity,kind,title,description,owner,requester,due,basis,confidence,status,created,activity) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET title=excluded.title,description=excluded.description,owner=excluded.owner,requester=excluded.requester,due=excluded.due,basis=excluded.basis,confidence=excluded.confidence,status=excluded.status,activity=excluded.activity,review=0,version=items.version+1")
            .bind(&id).bind(&ctx.tenant).bind(&ctx.channel).bind(old.as_ref().map(|i|i.identity.as_str()).unwrap_or(&p.identity)).bind(serde_json::to_value(&p.kind)?.as_str().unwrap_or("action")).bind(&p.title).bind(&p.description).bind(owner).bind(requester).bind(due).bind(basis).bind(p.confidence).bind(p.status.as_str()).bind(created).bind(activity).execute(&mut *tx).await?;
        for source in &p.sources {
            sqlx::query("INSERT OR IGNORE INTO item_sources VALUES(?,?,?)")
                .bind(&ctx.tenant)
                .bind(&id)
                .bind(source)
                .execute(&mut *tx)
                .await?;
        }
        let after: Item = sqlx::query_as("SELECT * FROM items WHERE tenant=? AND id=?")
            .bind(&ctx.tenant)
            .bind(&id)
            .fetch_one(&mut *tx)
            .await?;
        let audit_id = sqlx::query("INSERT INTO audit(tenant,item,actor,at,before_json,after_json,reason,prompt_version) VALUES(?,?,'model',?,?,?,?,?)").bind(&ctx.tenant).bind(&id).bind(now()).bind(old.as_ref().map(serde_json::to_string).transpose()?).bind(serde_json::to_string(&after)?).bind(&p.evidence).bind(PROMPT_VERSION).execute(&mut *tx).await?.last_insert_rowid();
        crate::audit_trail::record(&mut tx, ctx, old.as_ref(), &p, audit_id).await?;
        changed += 1;
    }
    sqlx::query("UPDATE channels SET processed=MAX(processed,?) WHERE tenant=? AND id=?")
        .bind(ctx.watermark)
        .bind(&ctx.tenant)
        .bind(&ctx.channel)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO runs(tenant,channel,at,watermark,model,prompt_version,input_tokens,output_tokens,cost) VALUES(?,?,?,?,?,?,?,?,?)").bind(&ctx.tenant).bind(&ctx.channel).bind(now()).bind(ctx.watermark).bind(output.usage.model).bind(PROMPT_VERSION).bind(output.usage.input).bind(output.usage.output).bind(output.usage.cost).execute(&mut *tx).await?;
    let more:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM revisions r JOIN messages m ON m.tenant=r.tenant AND m.id=r.message WHERE r.tenant=? AND m.channel=? AND r.seq>?)").bind(&ctx.tenant).bind(&ctx.channel).bind(ctx.watermark).fetch_one(&mut *tx).await?;
    if more {
        sqlx::query("UPDATE jobs SET lease=0,attempts=0,available=0 WHERE tenant=? AND channel=?")
            .bind(&ctx.tenant)
            .bind(&ctx.channel)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("DELETE FROM jobs WHERE tenant=? AND channel=?")
            .bind(&ctx.tenant)
            .bind(&ctx.channel)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(changed)
}

// Conservative date guard: unsupported date expressions are left for human review.
fn deadline_supported(d: &Due, ctx: &Context) -> bool {
    let Some(date) = chrono::DateTime::from_timestamp(d.unix, 0) else {
        return false;
    };
    let quote = d.quote.to_lowercase();
    let explicit = [
        date.format("%Y-%m-%d").to_string(),
        date.format("%B %-d, %Y").to_string().to_lowercase(),
        date.format("%b %-d, %Y").to_string().to_lowercase(),
    ];
    if explicit.iter().any(|s| quote.contains(s)) {
        return true;
    }
    if d.basis != Basis::Inferred {
        return false;
    }
    let Some(source) = ctx.messages.iter().find(|m| m.id == d.message) else {
        return false;
    };
    let Some(created) = chrono::DateTime::from_timestamp(source.created, 0) else {
        return false;
    };
    let days = (date.date_naive() - created.date_naive()).num_days();
    (days == 0
        && quote
            .split_whitespace()
            .any(|w| w.trim_matches(|c: char| !c.is_alphabetic()) == "today"))
        || (days == 1
            && quote
                .split_whitespace()
                .any(|w| w.trim_matches(|c: char| !c.is_alphabetic()) == "tomorrow"))
}
