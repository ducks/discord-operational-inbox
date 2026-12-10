use anyhow::{Result, ensure};
use serde::Deserialize;
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub bind: String,
    pub database: String,
    pub title: String,
    pub workspace_notice: String,
    pub demo: bool,
    pub tenant: String,
    pub tenant_name: String,
    pub public_origin: String,
    pub secure_cookies: bool,
    pub interval_seconds: u64,
    pub retention_days: i64,
    pub stale_days: i64,
    pub review_confidence: f64,
    pub sync_stale_seconds: i64,
    pub max_batch: usize,
    pub context_bytes: usize,
    pub discord: Discord,
    pub llm: Llm,
    pub digest: crate::digest::DigestConfig,
}
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Discord {
    pub enabled: bool,
    pub token_file: Option<String>,
    pub policy_reviewed: bool,
    pub servers: Vec<String>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub backfill_days: i64,
    pub backfill_pages: usize,
}
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Llm {
    pub enabled: bool,
    pub key_file: Option<String>,
    pub provider_require_parameters: bool,
    pub reasoning_effort: Option<String>,
    pub endpoint: String,
    pub model: String,
    pub allow_local_http: bool,
    pub input_per_million: f64,
    pub output_per_million: f64,
    pub output_tokens: u32,
}
impl Default for Llm {
    fn default() -> Self {
        Self {
            enabled: false,
            key_file: None,
            provider_require_parameters: false,
            reasoning_effort: None,
            endpoint: String::new(),
            model: String::new(),
            allow_local_http: false,
            input_per_million: 0.,
            output_per_million: 0.,
            output_tokens: 4096,
        }
    }
}
impl Default for Config {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:3000".into(),
            database: "sqlite://data/inbox.sqlite".into(),
            title: "Operational Inbox".into(),
            workspace_notice: String::new(),
            demo: false,
            tenant: "agency".into(),
            tenant_name: "Workspace".into(),
            public_origin: "http://127.0.0.1:3000".into(),
            secure_cookies: true,
            interval_seconds: 30,
            retention_days: 90,
            stale_days: 7,
            review_confidence: 0.8,
            sync_stale_seconds: 300,
            max_batch: 40,
            context_bytes: 48000,
            discord: Discord::default(),
            llm: Llm::default(),
            digest: Default::default(),
        }
    }
}
impl Config {
    pub fn load(path: &str) -> Result<Self> {
        let c: Self = toml::from_str(&std::fs::read_to_string(path)?)?;
        c.validate()?;
        Ok(c)
    }
    pub fn validate(&self) -> Result<()> {
        self.digest.validate(self)?;
        ensure!(
            self.interval_seconds > 0
                && self.retention_days > 0
                && self.stale_days > 0
                && self.sync_stale_seconds > 0,
            "intervals must be positive"
        );
        ensure!(
            (1..=200).contains(&self.max_batch)
                && self.context_bytes >= 8000
                && self.context_bytes <= 200000,
            "invalid context limits"
        );
        ensure!(!self.tenant.is_empty(), "tenant required");
        ensure!(
            self.review_confidence.is_finite() && (0.0..=1.0).contains(&self.review_confidence),
            "review confidence must be between zero and one"
        );
        ensure!(
            !self.demo || (!self.discord.enabled && !self.llm.enabled),
            "demo cannot access live services"
        );
        if self.demo {
            ensure!(
                self.bind
                    .parse::<std::net::SocketAddr>()?
                    .ip()
                    .is_loopback(),
                "demo must bind loopback"
            );
        }
        if self.discord.enabled {
            ensure!(
                self.discord.policy_reviewed
                    && !self.discord.servers.is_empty()
                    && !self.discord.include.is_empty(),
                "Discord requires policy review and explicit allowlists"
            );
            ensure!(
                self.discord.backfill_days > 0 && self.discord.backfill_pages > 0,
                "configure bounded backfill"
            );
        }
        if self.llm.enabled {
            if let Some(effort) = self.llm.reasoning_effort.as_deref() {
                ensure!(
                    matches!(
                        effort,
                        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
                    ),
                    "invalid reasoning effort"
                );
            }
            ensure!(
                self.discord.policy_reviewed,
                "model processing requires policy/privacy review"
            );
            let url = reqwest::Url::parse(&self.llm.endpoint)?;
            let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
            ensure!(
                url.scheme() == "https"
                    || (local && self.llm.allow_local_http && url.scheme() == "http"),
                "provider needs HTTPS or explicit loopback HTTP"
            );
            ensure!(
                url.username().is_empty() && url.password().is_none() && url.query().is_none(),
                "credentials must not be in endpoint URL"
            );
            ensure!(
                !self.llm.model.is_empty() && self.llm.output_tokens > 0,
                "model and output limit required"
            );
            ensure!(
                self.llm.input_per_million >= 0. && self.llm.output_per_million >= 0.,
                "invalid prices"
            );
        }
        Ok(())
    }
}
