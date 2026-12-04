use crate::{conversation::Context, domain::Extraction};
use anyhow::Result;
use async_trait::async_trait;
pub mod mock;
pub mod openai;
pub const PROMPT_VERSION: &str = "operational-v3";
pub const SYSTEM: &str = include_str!("../../config/extraction-prompt.txt");
#[derive(Default, Clone)]
pub struct Usage {
    pub input: i64,
    pub output: i64,
    pub cost: f64,
    pub model: String,
}
pub struct Output {
    pub extraction: Extraction,
    pub usage: Usage,
}
#[async_trait]
pub trait Provider: Send + Sync {
    async fn extract(&self, context: &Context) -> Result<Output>;
}
