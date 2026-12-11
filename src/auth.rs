use anyhow::{Result, ensure};
use axum::http::HeaderMap;
use rand::RngCore;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use subtle::ConstantTimeEq;
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct User {
    pub id: String,
    pub tenant: String,
    pub name: String,
    pub admin: bool,
    pub csrf: String,
}
pub fn random() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}
pub fn hash(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get("cookie")?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|c| {
            c.trim()
                .split_once('=')
                .filter(|(k, _)| *k == name)
                .map(|(_, v)| v.to_owned())
        })
}
pub async fn current(
    db: &SqlitePool,
    headers: &HeaderMap,
) -> std::result::Result<User, sqlx::Error> {
    let token = cookie(headers, "inbox_session").unwrap_or_default();
    sqlx::query_as("SELECT u.id,u.tenant,u.name,u.admin,s.csrf FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.hash=? AND s.expires>?").bind(hash(&token)).bind(crate::now()).fetch_one(db).await
}
pub async fn create_user(
    db: &SqlitePool,
    tenant: &str,
    name: &str,
    admin: bool,
) -> Result<(String, String)> {
    let token = random();
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO users(id,tenant,name,token_hash,admin) VALUES(?,?,?,?,?)")
        .bind(&id)
        .bind(tenant)
        .bind(name)
        .bind(hash(&token))
        .bind(admin)
        .execute(db)
        .await?;
    Ok((id, token))
}
pub async fn login(db: &SqlitePool, token: &str) -> std::result::Result<String, sqlx::Error> {
    let id: String = sqlx::query_scalar("SELECT id FROM users WHERE token_hash=?")
        .bind(hash(token.trim()))
        .fetch_one(db)
        .await?;
    let session = random();
    sqlx::query("INSERT INTO sessions VALUES(?,?,?,?)")
        .bind(hash(&session))
        .bind(id)
        .bind(random())
        .bind(crate::now() + 43200)
        .execute(db)
        .await?;
    Ok(session)
}
pub fn csrf(user: &User, value: &str) -> Result<()> {
    ensure!(
        bool::from(user.csrf.as_bytes().ct_eq(value.as_bytes())),
        "invalid CSRF token"
    );
    Ok(())
}
pub async fn channel_access(db: &SqlitePool, u: &User, channel: &str) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM channels c WHERE c.tenant=? AND c.id=? AND c.included=1 AND (? OR EXISTS(SELECT 1 FROM grants g WHERE g.tenant=c.tenant AND g.channel=c.id AND g.user_id=?)))").bind(&u.tenant).bind(channel).bind(u.admin).bind(&u.id).fetch_one(db).await?)
}
