use super::Adapter;
use crate::{config::Config, normalization::Message as Normalized, storage};
use anyhow::Result;
use serenity::{all::*, async_trait};
use sqlx::{Row, SqlitePool};
use std::sync::Arc;
#[derive(Clone)]
pub struct DiscordAdapter {
    pub db: SqlitePool,
    pub config: Config,
    pub token: String,
    pub http: Arc<Http>,
}
impl DiscordAdapter {
    pub fn new(db: SqlitePool, config: Config, token: String) -> Self {
        let http = Arc::new(Http::new(&token));
        Self {
            db,
            config,
            token,
            http,
        }
    }
    fn allowed(&self, guild: &str, id: &str) -> bool {
        self.config.discord.servers.iter().any(|x| x == guild)
            && self.config.discord.include.iter().any(|x| x == id)
            && !self.config.discord.exclude.iter().any(|x| x == id)
    }
    async fn register(&self, c: &GuildChannel) -> Result<()> {
        let g = c.guild_id.to_string();
        if !self.config.discord.servers.contains(&g) {
            return Ok(());
        }
        let id = c.id.to_string();
        let guild = c.guild_id.to_partial_guild(&self.http).await?;
        let me = self.http.get_current_user().await?;
        let member = guild.member(&self.http, me.id).await?;
        let permissions = guild.user_permissions_in(c, &member);
        let permitted =
            permissions.contains(Permissions::VIEW_CHANNEL | Permissions::READ_MESSAGE_HISTORY);
        if !permitted {
            sqlx::query("DELETE FROM channels WHERE tenant=? AND id=?")
                .bind(&self.config.tenant)
                .bind(&id)
                .execute(&self.db)
                .await?;
            return Ok(());
        }
        storage::channel(
            &self.db,
            &self.config.tenant,
            &g,
            &guild.name,
            &id,
            &c.name,
            if matches!(
                c.kind,
                ChannelType::PublicThread | ChannelType::PrivateThread | ChannelType::NewsThread
            ) {
                c.parent_id.map(|p| p.to_string())
            } else {
                None
            }
            .as_deref(),
            self.allowed(&g, &id),
        )
        .await
    }
    async fn accept(&self, m: &Message) -> Result<()> {
        let Some(guild) = m.guild_id else {
            return Ok(());
        };
        if !self.allowed(&guild.to_string(), &m.channel_id.to_string()) {
            return Ok(());
        }
        let normalized = Normalized {
            tenant: self.config.tenant.clone(),
            id: m.id.to_string(),
            channel: m.channel_id.to_string(),
            author: m.author.id.to_string(),
            author_name: m.author.name.clone(),
            content: m.content.clone(),
            created: m.timestamp.unix_timestamp(),
            edited: m.edited_timestamp.unwrap_or(m.timestamp).unix_timestamp(),
            reply_to: m
                .message_reference
                .as_ref()
                .and_then(|r| r.message_id)
                .map(|id| id.to_string()),
            thread: None,
            deleted: false,
        };
        let parent: Option<String> =
            sqlx::query_scalar("SELECT parent FROM channels WHERE tenant=? AND id=?")
                .bind(&self.config.tenant)
                .bind(&normalized.channel)
                .fetch_optional(&self.db)
                .await?
                .flatten();
        let mut normalized = normalized;
        if parent.is_some() {
            normalized.thread = Some(normalized.channel.clone());
        }
        storage::ingest(&self.db, &normalized).await?;
        Ok(())
    }
    async fn page(
        &self,
        channel: ChannelId,
        after: Option<MessageId>,
        before: Option<MessageId>,
    ) -> Result<Vec<Message>> {
        let mut builder = GetMessages::new().limit(100);
        if let Some(id) = after {
            builder = builder.after(id);
        }
        if let Some(id) = before {
            builder = builder.before(id);
        }
        Ok(channel.messages(&self.http, builder).await?)
    }
    async fn sync_channel(&self, id: &str) -> Result<()> {
        let channel = ChannelId::new(id.parse()?);
        let row = sqlx::query(
            "SELECT forward,backward,history_done FROM checkpoints WHERE tenant=? AND channel=?",
        )
        .bind(&self.config.tenant)
        .bind(id)
        .fetch_one(&self.db)
        .await?;
        let forward: Option<String> = row.get("forward");
        let backward: Option<String> = row.get("backward");
        let done: bool = row.get("history_done");
        // Snowflake lower bound avoids requesting more history than the configured window.
        let since_ms = ((crate::now() - self.config.discord.backfill_days * 86400) * 1000
            - 1420070400000)
            .max(0) as u64;
        let floor = since_ms << 22;
        let mut cursor = forward
            .as_deref()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(floor);
        for _ in 0..self.config.discord.backfill_pages {
            let mut messages = self
                .page(channel, Some(MessageId::new(cursor.max(1))), None)
                .await?;
            if messages.is_empty() {
                break;
            }
            messages.sort_by_key(|m| m.id);
            for m in &mut messages {
                m.guild_id = Some(GuildId::new(
                    sqlx::query_scalar::<_, String>(
                        "SELECT server FROM channels WHERE tenant=? AND id=?",
                    )
                    .bind(&self.config.tenant)
                    .bind(id)
                    .fetch_one(&self.db)
                    .await?
                    .parse()?,
                ));
                self.accept(m).await?;
                cursor = cursor.max(m.id.get());
            }
            // Advance only after all messages committed; a crash replays safely.
            sqlx::query("UPDATE checkpoints SET forward=? WHERE tenant=? AND channel=?")
                .bind(cursor.to_string())
                .bind(&self.config.tenant)
                .bind(id)
                .execute(&self.db)
                .await?;
            if messages.len() < 100 {
                break;
            }
        }
        if !done {
            let mut before = backward
                .and_then(|s| s.parse::<u64>().ok())
                .map(MessageId::new);
            for _ in 0..self.config.discord.backfill_pages {
                let mut messages = self.page(channel, None, before).await?;
                let finished = messages.is_empty() || messages.iter().any(|m| m.id.get() <= floor);
                messages.sort_by_key(|m| m.id);
                let min = messages.first().map(|m| m.id);
                for m in &mut messages {
                    if m.id.get() > floor {
                        m.guild_id = Some(GuildId::new(
                            sqlx::query_scalar::<_, String>(
                                "SELECT server FROM channels WHERE tenant=? AND id=?",
                            )
                            .bind(&self.config.tenant)
                            .bind(id)
                            .fetch_one(&self.db)
                            .await?
                            .parse()?,
                        ));
                        self.accept(m).await?;
                    }
                }
                sqlx::query(
                    "UPDATE checkpoints SET backward=?,history_done=? WHERE tenant=? AND channel=?",
                )
                .bind(min.map(|x| x.to_string()))
                .bind(finished)
                .bind(&self.config.tenant)
                .bind(id)
                .execute(&self.db)
                .await?;
                if finished {
                    break;
                }
                before = min;
            }
        }
        Ok(())
    }
}
#[async_trait]
impl Adapter for DiscordAdapter {
    async fn discover(&self) -> Result<()> {
        // Configured guild IDs are the authorization boundary. Discover only within them.
        for guild in &self.config.discord.servers {
            let guild = GuildId::new(guild.parse()?);
            let partial = guild.to_partial_guild(&self.http).await?;
            for c in guild.channels(&self.http).await?.values() {
                self.register(c).await?;
            }
            for c in guild.get_active_threads(&self.http).await?.threads {
                self.register(&c).await?;
            }
            sqlx::query("UPDATE servers SET name=? WHERE tenant=? AND id=?")
                .bind(partial.name)
                .bind(&self.config.tenant)
                .bind(guild.to_string())
                .execute(&self.db)
                .await?;
        }
        // Explicit archived/private thread IDs are discoverable only when bot permissions allow.
        for id in &self.config.discord.include {
            if let Ok(Channel::Guild(c)) = ChannelId::new(id.parse()?).to_channel(&self.http).await
            {
                self.register(&c).await?;
            }
        }
        // Revocation is applied before workers can read previously included channels.
        let rows: Vec<String> = sqlx::query_scalar("SELECT id FROM channels WHERE tenant=?")
            .bind(&self.config.tenant)
            .fetch_all(&self.db)
            .await?;
        for id in rows {
            if !self.config.discord.include.contains(&id)
                || self.config.discord.exclude.contains(&id)
            {
                sqlx::query("UPDATE channels SET included=0 WHERE tenant=? AND id=?")
                    .bind(&self.config.tenant)
                    .bind(&id)
                    .execute(&self.db)
                    .await?;
            }
        }
        Ok(())
    }
    async fn catch_up(&self) -> Result<()> {
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM channels WHERE tenant=? AND included=1")
                .bind(&self.config.tenant)
                .fetch_all(&self.db)
                .await?;
        for id in ids {
            let success = self.sync_channel(&id).await.is_ok();
            crate::processing_health::record_sync(&self.db, &self.config.tenant, &id, success)
                .await?;
            if !success {
                tracing::warn!(channel=%id,"Discord catch-up failed; will retry");
            }
        }
        Ok(())
    }
    async fn run(&self) -> Result<()> {
        let intents = GatewayIntents::GUILDS
            | GatewayIntents::GUILD_MESSAGES
            | GatewayIntents::MESSAGE_CONTENT;
        let mut client = Client::builder(&self.token, intents)
            .event_handler(self.clone())
            .await?;
        let sync = self.clone();
        let catchup = tokio::spawn(async move {
            loop {
                if sync.discover().await.is_ok() {
                    let _ = sync.catch_up().await;
                } else {
                    tracing::warn!("Discord discovery failed");
                }
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            }
        });
        let result = client.start().await;
        catchup.abort();
        result?;
        Ok(())
    }
}
#[async_trait]
impl EventHandler for DiscordAdapter {
    async fn message(&self, _ctx: Context, m: Message) {
        if self.accept(&m).await.is_err() {
            tracing::warn!("gateway ingestion failed; REST catch-up will retry");
        }
    }
    async fn message_update(
        &self,
        ctx: Context,
        _old: Option<Message>,
        _new: Option<Message>,
        event: MessageUpdateEvent,
    ) {
        // Fetch complete message: update payloads may omit content/author.
        if let Ok(mut m) = event.channel_id.message(&ctx.http, event.id).await {
            m.guild_id = event.guild_id;
            let _ = self.accept(&m).await;
        }
    }
    async fn message_delete(&self, _ctx: Context, c: ChannelId, id: MessageId, g: Option<GuildId>) {
        if g.is_some_and(|g| self.allowed(&g.to_string(), &c.to_string())) {
            let _ = storage::delete_message(
                &self.db,
                &self.config.tenant,
                &c.to_string(),
                &id.to_string(),
            )
            .await;
        }
    }
    async fn message_delete_bulk(
        &self,
        ctx: Context,
        c: ChannelId,
        ids: Vec<MessageId>,
        g: Option<GuildId>,
    ) {
        for id in ids {
            self.message_delete(ctx.clone(), c, id, g).await;
        }
    }
    async fn thread_create(&self, _ctx: Context, c: GuildChannel) {
        let _ = self.register(&c).await;
    }
    async fn channel_create(&self, _ctx: Context, c: GuildChannel) {
        let _ = self.register(&c).await;
    }
    async fn channel_update(&self, _ctx: Context, _old: Option<GuildChannel>, c: GuildChannel) {
        let _ = self.register(&c).await;
    }
    async fn channel_delete(
        &self,
        _ctx: Context,
        c: GuildChannel,
        _messages: Option<Vec<Message>>,
    ) {
        let _ = sqlx::query("DELETE FROM channels WHERE tenant=? AND id=?")
            .bind(&self.config.tenant)
            .bind(c.id.to_string())
            .execute(&self.db)
            .await;
    }
    async fn thread_delete(
        &self,
        _ctx: Context,
        c: PartialGuildChannel,
        _full: Option<GuildChannel>,
    ) {
        let _ = sqlx::query("DELETE FROM channels WHERE tenant=? AND id=?")
            .bind(&self.config.tenant)
            .bind(c.id.to_string())
            .execute(&self.db)
            .await;
    }
    async fn guild_delete(&self, _ctx: Context, g: UnavailableGuild, _full: Option<Guild>) {
        if !g.unavailable {
            let _ = storage::disconnect(&self.db, &self.config.tenant, &g.id.to_string()).await;
        }
    }
}
