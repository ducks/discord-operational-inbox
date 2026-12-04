use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Message {
    pub tenant: String,
    pub id: String,
    pub channel: String,
    pub author: String,
    pub author_name: String,
    pub content: String,
    pub created: i64,
    pub edited: i64,
    pub reply_to: Option<String>,
    pub thread: Option<String>,
    pub deleted: bool,
}
impl Message {
    pub fn source_url(&self, server: &str) -> String {
        format!(
            "https://discord.com/channels/{server}/{}/{}",
            self.channel, self.id
        )
    }
}
