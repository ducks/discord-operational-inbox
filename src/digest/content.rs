use crate::config::Config;
use anyhow::Result;
use askama::Template;
use sqlx::SqlitePool;

#[derive(sqlx::FromRow)]
pub struct DigestItem {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub status: String,
    pub activity: i64,
    pub reason: String,
    pub owner: Option<String>,
    pub due: Option<i64>,
    pub basis: String,
}
impl DigestItem {
    pub fn owner_label(&self) -> &str {
        self.owner.as_deref().unwrap_or("Unassigned")
    }
    pub fn due_label(&self) -> String {
        let Some(due) = self
            .due
            .and_then(|v| chrono::DateTime::from_timestamp(v, 0))
        else {
            return "No deadline".into();
        };
        let basis: serde_json::Value = serde_json::from_str(&self.basis).unwrap_or_default();
        let label = match basis["due"].as_str() {
            Some("explicit") => "explicit",
            Some("inferred") => "inferred; verify",
            _ => "check source",
        };
        format!("{} ({label})", due.format("%b %d, %Y %H:%M UTC"))
    }
}
pub struct Digest {
    pub items: Vec<DigestItem>,
    pub truncated: bool,
}
#[derive(Template)]
#[template(path = "digest_email.html")]
struct Email<'a> {
    digest: &'a Digest,
    origin: &'a str,
}
impl Digest {
    pub fn html(&self, origin: &str) -> Result<String> {
        Ok(Email {
            digest: self,
            origin: origin.trim_end_matches('/'),
        }
        .render()?)
    }
    pub fn text(&self, origin: &str) -> String {
        let origin = origin.trim_end_matches('/');
        let mut out = String::from("Your daily operational inbox\n\n");
        for item in &self.items {
            out.push_str(&format!(
                "Owner: {} · Due: {}\n",
                item.owner_label(),
                item.due_label()
            ));
            out.push_str(&format!(
                "{} — {}\n#{} · {}\n{}/items/{}\n\n",
                item.reason,
                item.title,
                item.channel,
                item.status.replace('_', " "),
                origin,
                item.id
            ));
        }
        if self.truncated {
            out.push_str("More work is available in your inbox.\n");
        }
        out.push_str(&format!(
            "Inbox: {origin}/\nEmail preferences: {origin}/digest\n"
        ));
        out
    }
}
/// Recheck membership and grants at generation time; never use a cached admin flag.
pub async fn build(db: &SqlitePool, cfg: &Config, user: &str, now: i64) -> Result<Digest> {
    let mut items: Vec<DigestItem> = sqlx::query_as(
        "SELECT i.id,substr(i.title,1,300) title,substr(c.name,1,100) channel,i.status,i.activity,substr(i.owner,1,100) owner,i.due,i.basis,
        CASE WHEN i.due IS NOT NULL AND i.due<=? THEN 'Overdue'
             WHEN i.due IS NOT NULL AND i.due<=? THEN 'Upcoming deadline'
             WHEN i.status='awaiting_response' THEN 'Awaiting response'
             ELSE 'Stale work' END reason
        FROM items i JOIN channels c ON c.tenant=i.tenant AND c.id=i.channel
        JOIN users u ON u.tenant=i.tenant AND u.id=?
        WHERE i.tenant=? AND c.included=1
        AND (u.admin=1 OR EXISTS(SELECT 1 FROM grants g WHERE g.tenant=i.tenant AND g.user_id=u.id AND g.channel=i.channel))
        AND i.status IN ('open','awaiting_response','in_progress','blocked')
        AND (i.due<=? OR i.status='awaiting_response' OR (i.activity<?
          AND NOT EXISTS(SELECT 1 FROM digest_stale_notices n WHERE n.tenant=i.tenant
           AND n.user_id=u.id AND n.item=i.id AND n.activity=i.activity AND n.sent_at>?)))
        ORDER BY CASE WHEN i.due<=? THEN 0 WHEN i.status='awaiting_response' THEN 1 ELSE 2 END,
        i.due IS NULL,i.due,i.activity,i.id LIMIT ?")
        .bind(now).bind(now + cfg.digest.upcoming_days * 86400)
        .bind(user).bind(&cfg.tenant).bind(now + cfg.digest.upcoming_days * 86400)
        .bind(now - cfg.stale_days * 86400).bind(now - cfg.digest.stale_repeat_days * 86400)
        .bind(now + cfg.digest.upcoming_days * 86400).bind(cfg.digest.max_items as i64 + 1)
        .fetch_all(db).await?;
    let truncated = items.len() > cfg.digest.max_items;
    items.truncate(cfg.digest.max_items);
    Ok(Digest { items, truncated })
}
