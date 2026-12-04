use anyhow::Result;
use discord_operational_inbox::{self as app, llm::Provider};
#[tokio::main]
async fn main() -> Result<()> {
    let cfg = app::config::Config::load("config/local.toml")?;
    let db = app::storage::connect(&cfg.database).await?;
    let channel = std::env::args().nth(1).expect("channel ID required");
    let ctx = app::conversation::reconstruct(&db, &cfg.tenant, &channel, &cfg)
        .await?
        .expect("pending context required");
    let provider = app::llm::openai::OpenAi::new(
        cfg.llm.clone(),
        app::secrets::llm_key(&db, &cfg.tenant, cfg.llm.key_file.as_deref()).await?,
    )?;
    let out = provider.extract(&ctx).await?;
    let checks: Vec<_> = out.extraction.items.iter().map(|p| {
        serde_json::json!({"identity":p.identity,"validation":app::reconciliation::validate(p,&ctx).err().map(|e|e.to_string())})
    }).collect();
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"context":ctx,"extraction":out.extraction,"checks":checks})
        )?
    );
    Ok(())
}
