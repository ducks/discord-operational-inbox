use anyhow::{Result, ensure};
use chrono::NaiveTime;
use chrono_tz::Tz;
use lettre::message::Mailbox;
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DigestConfig {
    pub enabled: bool,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub starttls: bool,
    pub smtp_username: String,
    pub password_file: Option<String>,
    pub from: String,
    pub delivery_window_minutes: i64,
    pub upcoming_days: i64,
    pub stale_repeat_days: i64,
    pub max_items: usize,
    pub recipients: Vec<Recipient>,
}
impl Default for DigestConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            smtp_host: String::new(),
            smtp_port: 465,
            starttls: false,
            smtp_username: String::new(),
            password_file: None,
            from: String::new(),
            delivery_window_minutes: 180,
            upcoming_days: 7,
            stale_repeat_days: 7,
            max_items: 50,
            recipients: Vec::new(),
        }
    }
}
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recipient {
    pub user_id: String,
    pub email: String,
    pub local_time: String,
    pub timezone: String,
}
impl Default for Recipient {
    fn default() -> Self {
        Self {
            user_id: String::new(),
            email: String::new(),
            local_time: "08:00".into(),
            timezone: "UTC".into(),
        }
    }
}
pub fn schedule(time: &str, zone: &str) -> Result<(NaiveTime, Tz)> {
    let time_parsed = NaiveTime::parse_from_str(time, "%H:%M")?;
    ensure!(
        time_parsed.format("%H:%M").to_string() == time,
        "use HH:MM local time"
    );
    Ok((time_parsed, zone.parse()?))
}
impl DigestConfig {
    pub fn recipient(&self, id: &str) -> Option<&Recipient> {
        self.recipients.iter().find(|r| r.user_id == id)
    }
    pub fn validate(&self, cfg: &crate::config::Config) -> Result<()> {
        ensure!(
            (1..=720).contains(&self.delivery_window_minutes),
            "digest window must be 1–720 minutes"
        );
        ensure!(
            (1..=90).contains(&self.upcoming_days) && (1..=90).contains(&self.stale_repeat_days),
            "digest day ranges must be 1–90"
        );
        ensure!(
            (1..=100).contains(&self.max_items),
            "digest max_items must be 1–100"
        );
        let mut users = BTreeSet::new();
        let mut destinations = BTreeSet::new();
        for r in &self.recipients {
            ensure!(
                !r.user_id.is_empty() && users.insert(&r.user_id),
                "duplicate/empty digest user ID"
            );
            let address: lettre::Address = r.email.parse()?;
            ensure!(
                destinations.insert(address.to_string().to_lowercase()),
                "duplicate digest destination"
            );
            schedule(&r.local_time, &r.timezone)?;
        }
        if self.enabled {
            ensure!(!cfg.demo, "demo cannot send email");
            ensure!(
                !self.smtp_host.is_empty() && self.smtp_port > 0,
                "digest SMTP host and port required"
            );
            ensure!(
                !self.smtp_host.contains(['/', '@', '\r', '\n']),
                "SMTP host must be a hostname"
            );
            self.from.parse::<Mailbox>()?;
            let origin = reqwest::Url::parse(&cfg.public_origin)?;
            ensure!(
                origin.scheme() == "https"
                    && origin.host_str().is_some()
                    && origin.username().is_empty()
                    && origin.password().is_none()
                    && origin.path() == "/"
                    && origin.query().is_none()
                    && origin.fragment().is_none(),
                "email links require an HTTPS public_origin without credentials or path"
            );
        }
        Ok(())
    }
}
