use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, OsRng, rand_core::RngCore},
};
use anyhow::{Result, anyhow, ensure};
use sqlx::SqlitePool;
use std::{io::Read, path::Path};

/// Read a locally managed credential without logging its content or copying it into SQLite.
pub fn read_token_file(path: &Path) -> Result<String> {
    let file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "credential path must be a regular file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "credential file must be readable only by its owner; use chmod 600"
        );
    }
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, "credential file is too large");
    let value = String::from_utf8(bytes).map_err(|_| anyhow!("credential must be UTF-8 text"))?;
    let value = value.trim();
    ensure!(
        !value.is_empty() && !value.chars().any(char::is_whitespace),
        "credential file must contain only the token"
    );
    ensure!(
        !value.starts_with(['\"', '\'']),
        "paste the token without quotes"
    );
    Ok(value.to_owned())
}

pub async fn discord_token(
    db: &SqlitePool,
    tenant: &str,
    configured: Option<&str>,
) -> Result<String> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    if let Some(path) = configured {
        let path = if let Some(relative) = path.strip_prefix("~/") {
            home.ok_or_else(|| anyhow!("HOME is needed to expand the token path"))?
                .join(relative)
        } else {
            path.into()
        };
        return read_token_file(&path);
    }
    if let Some(home) = home {
        let path = home.join(".config/discord-operational-inbox/discord-token");
        match std::fs::metadata(&path) {
            Ok(_) => return read_token_file(&path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    get(db, tenant, "discord_token").await
}

pub async fn llm_key(db: &SqlitePool, tenant: &str, configured: Option<&str>) -> Result<String> {
    if let Some(path) = configured {
        let path = if let Some(relative) = path.strip_prefix("~/") {
            std::path::PathBuf::from(
                std::env::var_os("HOME")
                    .ok_or_else(|| anyhow!("HOME is needed to expand the key path"))?,
            )
            .join(relative)
        } else {
            path.into()
        };
        return read_token_file(&path);
    }
    get(db, tenant, "llm_key").await
}

pub fn key() -> Result<Vec<u8>> {
    let k = hex::decode(
        std::env::var("INBOX_MASTER_KEY")
            .map_err(|_| anyhow!("INBOX_MASTER_KEY must be 32 random bytes in hex"))?,
    )?;
    ensure!(k.len() == 32, "invalid master key length");
    Ok(k)
}
pub fn seal(key: &[u8], value: &str, context: &str) -> Result<String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| anyhow!("invalid key"))?;
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let encrypted = cipher
        .encrypt(
            (&nonce).into(),
            aes_gcm::aead::Payload {
                msg: value.as_bytes(),
                aad: context.as_bytes(),
            },
        )
        .map_err(|_| anyhow!("encryption failed"))?;
    Ok(hex::encode([nonce.to_vec(), encrypted].concat()))
}
pub fn open(key: &[u8], value: &str, context: &str) -> Result<String> {
    let bytes = hex::decode(value)?;
    ensure!(bytes.len() >= 28, "invalid ciphertext");
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| anyhow!("invalid key"))?;
    let plain = cipher
        .decrypt(
            bytes[..12].into(),
            aes_gcm::aead::Payload {
                msg: &bytes[12..],
                aad: context.as_bytes(),
            },
        )
        .map_err(|_| anyhow!("credential authentication failed"))?;
    Ok(String::from_utf8(plain)?)
}
pub async fn put(db: &SqlitePool, tenant: &str, name: &str, value: &str) -> Result<()> {
    let v = seal(&key()?, value, &format!("{tenant}:{name}"))?;
    sqlx::query("INSERT INTO credentials VALUES(?,?,?) ON CONFLICT(tenant,name) DO UPDATE SET sealed=excluded.sealed").bind(tenant).bind(name).bind(v).execute(db).await?;
    Ok(())
}
pub async fn get(db: &SqlitePool, tenant: &str, name: &str) -> Result<String> {
    let v: String = sqlx::query_scalar("SELECT sealed FROM credentials WHERE tenant=? AND name=?")
        .bind(tenant)
        .bind(name)
        .fetch_one(db)
        .await?;
    open(&key()?, &v, &format!("{tenant}:{name}"))
}
