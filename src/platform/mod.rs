use anyhow::Result;
use async_trait::async_trait;
pub mod discord;
#[async_trait]
pub trait Adapter: Send + Sync {
    async fn discover(&self) -> Result<()>;
    async fn catch_up(&self) -> Result<()>;
    async fn run(&self) -> Result<()>;
}
