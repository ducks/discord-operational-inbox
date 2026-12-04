//! Persist the evidence used by a specific transition, rather than an item's cumulative sources.
use crate::{
    conversation::Context,
    domain::{Item, Proposal},
};
use sqlx::SqliteConnection;
pub async fn record(
    db: &mut SqliteConnection,
    ctx: &Context,
    old: Option<&Item>,
    p: &Proposal,
    audit: i64,
) -> Result<(), sqlx::Error> {
    let mut evidence: Vec<(&str, &str, &str)> = ctx
        .messages
        .iter()
        .filter(|m| p.sources.contains(&m.id) && m.content.contains(&p.evidence))
        .map(|m| ("Work update", m.id.as_str(), p.evidence.as_str()))
        .collect();
    if let Some(c) = &p.owner
        && old.and_then(|i| i.owner.as_ref()) != Some(&c.value)
    {
        evidence.push(("Responsible party", &c.message, &c.quote));
    }
    if let Some(c) = &p.requester
        && old.and_then(|i| i.requester.as_ref()) != Some(&c.value)
    {
        evidence.push(("Requesting party", &c.message, &c.quote));
    }
    if let Some(d) = &p.due
        && old.and_then(|i| i.due) != Some(d.unix)
    {
        evidence.push(("Deadline", &d.message, &d.quote));
    }
    for (field, message, quote) in evidence {
        if let Some(m) = ctx.messages.iter().find(|m| m.id == message) {
            sqlx::query("INSERT INTO audit_evidence(tenant,audit_seq,message,field,quote,source_edited) VALUES(?,?,?,?,?,?)")
                .bind(&ctx.tenant).bind(audit).bind(message).bind(field).bind(quote).bind(m.edited).execute(&mut *db).await?;
        }
    }
    Ok(())
}
