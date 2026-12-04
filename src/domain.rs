use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    AwaitingResponse,
    InProgress,
    Blocked,
    Resolved,
    Dismissed,
    Snoozed,
}
impl Status {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::AwaitingResponse => "awaiting_response",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Resolved => "resolved",
            Self::Dismissed => "dismissed",
            Self::Snoozed => "snoozed",
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Action,
    Question,
    Commitment,
    Request,
    Decision,
    Blocker,
    Deliverable,
    FollowUp,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    Explicit,
    Inferred,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub value: String,
    pub basis: Basis,
    pub quote: String,
    pub message: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Due {
    pub unix: i64,
    pub basis: Basis,
    pub quote: String,
    pub message: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub existing_id: Option<String>,
    pub identity: String,
    pub kind: Kind,
    pub title: String,
    pub description: String,
    pub owner: Option<Claim>,
    pub requester: Option<Claim>,
    pub due: Option<Due>,
    pub basis: Basis,
    pub confidence: f64,
    pub status: Status,
    pub sources: Vec<String>,
    pub evidence: String,
    pub explicit_resolution: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct Extraction {
    pub items: Vec<Proposal>,
}
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Item {
    pub id: String,
    pub tenant: String,
    pub channel: String,
    pub identity: String,
    pub kind: String,
    pub title: String,
    pub description: String,
    pub owner: Option<String>,
    pub requester: Option<String>,
    pub due: Option<i64>,
    pub basis: String,
    pub confidence: f64,
    pub status: String,
    pub created: i64,
    pub activity: i64,
    pub snoozed_until: Option<i64>,
    pub human_locked: bool,
    pub review: bool,
    pub version: i64,
}
impl Item {
    pub fn review_reason(&self, threshold: f64) -> String {
        if self.review {
            return "Source changed or was deleted; recheck the evidence".into();
        }
        if self.human_locked {
            return String::new();
        }
        let basis: serde_json::Value = serde_json::from_str(&self.basis).unwrap_or_default();
        let mut reasons = Vec::new();
        if self.owner.is_none() {
            reasons.push("Responsible party is unknown");
        }
        if self.confidence < threshold {
            reasons.push("Low model confidence");
        }
        if ["classification", "owner", "requester", "due"]
            .iter()
            .any(|field| basis[*field] == "inferred")
        {
            reasons.push("Contains model inference");
        }
        reasons.join(" · ")
    }

    pub fn attention_reason(&self, now: i64) -> String {
        if matches!(self.status.as_str(), "resolved" | "dismissed" | "snoozed") {
            return String::new();
        }
        let mut reasons = Vec::new();
        if self.due.is_some_and(|due| due < now) {
            reasons.push("Deadline has passed");
        }
        if self.status == "blocked" {
            reasons.push("Progress is blocked");
        }
        if self.status == "awaiting_response" {
            reasons.push("Waiting for a response");
        }
        reasons.join(" · ")
    }

    pub fn basis_label(&self, field: &str) -> String {
        if self.human_locked {
            return "Human correction protected".into();
        }
        let basis: serde_json::Value = serde_json::from_str(&self.basis).unwrap_or_default();
        match basis[field].as_str() {
            Some("explicit") => "Explicit in conversation",
            Some("inferred") => "Model inference · verify",
            _ => "Not established",
        }
        .into()
    }

    pub fn owner_label(&self) -> &str {
        self.owner.as_deref().unwrap_or("Unassigned")
    }
    pub fn due_label(&self) -> String {
        self.due
            .and_then(|n| chrono::DateTime::from_timestamp(n, 0))
            .map(|d| d.format("%b %d, %Y %H:%M UTC").to_string())
            .unwrap_or_else(|| "No deadline".into())
    }
    pub fn activity_label(&self) -> String {
        chrono::DateTime::from_timestamp(self.activity, 0)
            .map(|d| d.format("%b %d · %H:%M UTC").to_string())
            .unwrap_or_default()
    }
}
