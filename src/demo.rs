use crate::{config::Config, llm::mock::Mock, notifications::Notifications};
use anyhow::{Result, ensure};
use sqlx::SqlitePool;
pub async fn seed(db: &SqlitePool, cfg: &Config, followups: bool) -> Result<()> {
    ensure!(cfg.demo, "synthetic replay only available in demo mode");
    crate::storage::tenant(db, &cfg.tenant, &cfg.tenant_name).await?;
    for scenario in Mock::fixtures()?.scenarios {
        let first = &scenario.messages[0];
        crate::storage::channel(
            db,
            &cfg.tenant,
            "100",
            "Creator Operations",
            &first.channel,
            &scenario.name.replace('_', "-"),
            first.thread.as_deref().map(|_| "200"),
            true,
        )
        .await?;
        for (index, mut m) in scenario.messages.into_iter().enumerate() {
            if (followups && index > 0) || (!followups && index == 0) {
                m.tenant = cfg.tenant.clone();
                crate::storage::ingest(db, &m).await?;
            }
        }
    }
    crate::scheduler::drain(db, cfg, &Mock::fixtures()?, &Notifications::default()).await?;
    Ok(())
}
pub async fn evaluate() -> Result<()> {
    let db = crate::storage::connect("sqlite::memory:").await?;
    let cfg = Config {
        demo: true,
        tenant: "demo".into(),
        ..Default::default()
    };
    seed(&db, &cfg, false).await?;
    seed(&db, &cfg, true).await?;
    let scenarios = Mock::fixtures()?.scenarios;
    let mut correct = 0;
    let mut total = 0;
    let mut expected_count = 0;
    for s in scenarios {
        let items = crate::storage::items(&db, "demo", &s.messages[0].channel).await?;
        expected_count += s.expected.len();
        for e in s.expected {
            total += 1;
            if items.iter().any(|i| {
                i.identity == e.identity
                    && i.status == e.status.as_str()
                    && i.owner == e.owner
                    && i.due == e.due
            }) {
                correct += 1;
            } else {
                eprintln!("FAIL: {}", s.name);
            }
        }
        ensure!(
            items.len()
                == s.proposals
                    .iter()
                    .map(|p| &p.proposal.identity)
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
            "duplicate/extra items in {}",
            s.name
        );
    }
    let actual: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM items")
        .fetch_one(&db)
        .await?;
    println!(
        "Deterministic fixture evaluation: {correct}/{total} lifecycle expectations; {actual}/{expected_count} unique items; duplicate rate 0. This tests the pipeline, not real-model extraction quality."
    );
    ensure!(correct == total, "evaluation failed");
    Ok(())
}
