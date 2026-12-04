use super::*;
use crate::domain::{Proposal, Status};
use serde::Deserialize;
// Exact fixture lookup deliberately cannot be instructed by message content.
#[derive(Clone, Deserialize)]
pub struct Scenario {
    pub name: String,
    pub messages: Vec<crate::normalization::Message>,
    pub proposals: Vec<FixtureProposal>,
    pub expected: Vec<Expectation>,
}
#[derive(Clone, Deserialize)]
pub struct FixtureProposal {
    pub trigger: String,
    pub proposal: Proposal,
}
#[derive(Clone, Deserialize)]
pub struct Expectation {
    pub identity: String,
    pub status: Status,
    pub owner: Option<String>,
    pub due: Option<i64>,
}
pub struct Mock {
    pub scenarios: Vec<Scenario>,
}
impl Mock {
    pub fn fixtures() -> Result<Self> {
        Ok(Self {
            scenarios: serde_json::from_str(include_str!("../../fixtures/conversations.json"))?,
        })
    }
}
#[async_trait]
impl Provider for Mock {
    async fn extract(&self, ctx: &Context) -> Result<Output> {
        let mut items = Vec::new();
        for scenario in &self.scenarios {
            for f in &scenario.proposals {
                if let Some(m) = ctx
                    .messages
                    .iter()
                    .find(|m| m.id == f.trigger && !m.deleted)
                {
                    let canonical = scenario.messages.iter().find(|x| x.id == m.id);
                    if canonical.is_none_or(|x| x.content != m.content) {
                        continue;
                    }
                    let mut p = f.proposal.clone();
                    if let Some(item) = ctx.existing.iter().find(|i| i.identity == p.identity) {
                        p.existing_id = Some(item.id.clone());
                    }
                    items.push(p);
                }
            }
        }
        Ok(Output {
            extraction: Extraction { items },
            usage: Usage {
                model: "deterministic-fixture-v1".into(),
                ..Default::default()
            },
        })
    }
}
