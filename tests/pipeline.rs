use app::{
    config::Config,
    domain::Status,
    llm::{Provider, mock::Mock},
    notifications::Notifications,
};
use discord_operational_inbox as app;
use sqlx::SqlitePool;
async fn setup() -> (SqlitePool, Config) {
    let db = app::storage::connect("sqlite::memory:").await.unwrap();
    let cfg = Config {
        demo: true,
        tenant: "demo".into(),
        ..Default::default()
    };
    app::demo::seed(&db, &cfg, false).await.unwrap();
    (db, cfg)
}
#[tokio::test]
async fn fixtures_reconcile_without_duplicates() {
    app::demo::evaluate().await.unwrap();
}
#[tokio::test]
async fn repeated_ingestion_is_idempotent() {
    let (db, cfg) = setup().await;
    let before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit")
        .fetch_one(&db)
        .await
        .unwrap();
    app::demo::seed(&db, &cfg, false).await.unwrap();
    let after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(before, after);
}
#[tokio::test]
async fn human_lock_wins_over_resolution() {
    let (db, cfg) = setup().await;
    sqlx::query("UPDATE items SET status='blocked',owner='Human owner',human_locked=1 WHERE identity='rough-cut'").execute(&db).await.unwrap();
    app::demo::seed(&db, &cfg, true).await.unwrap();
    let item = app::storage::items(&db, "demo", "202")
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(item.status, "blocked");
    assert_eq!(item.owner.as_deref(), Some("Human owner"));
}
#[tokio::test]
async fn edited_old_message_is_queued_and_stale_replay_ignored() {
    let (db, cfg) = setup().await;
    let mut m = Mock::fixtures().unwrap().scenarios[0].messages[0].clone();
    let old = m.clone();
    m.content = "Changed request".into();
    m.edited += 10;
    assert!(app::storage::ingest(&db, &m).await.unwrap());
    assert!(!app::storage::ingest(&db, &old).await.unwrap());
    let ctx = app::conversation::reconstruct(&db, "demo", "201", &cfg)
        .await
        .unwrap()
        .unwrap();
    assert!(ctx.messages.iter().any(|m| m.content == "Changed request"));
}
#[tokio::test]
async fn deleted_source_redacts_derivatives_and_cannot_resurrect() {
    let (db, _) = setup().await;
    let m = Mock::fixtures().unwrap().scenarios[0].messages[0].clone();
    app::storage::delete_message(&db, "demo", "201", &m.id)
        .await
        .unwrap();
    assert!(!app::storage::ingest(&db, &m).await.unwrap());
    let item = app::storage::items(&db, "demo", "201")
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(item.review);
    assert!(item.description.is_empty());
    assert_eq!(item.status, "awaiting_response");
    let text: String = sqlx::query_scalar("SELECT after_json FROM audit WHERE item=?")
        .bind(item.id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(!text.contains(&m.content));
}
#[tokio::test]
async fn source_changed_during_llm_call_rejects_entire_transaction() {
    let (db, cfg) = setup().await;
    let s = &Mock::fixtures().unwrap().scenarios[1];
    let m = s.messages[1].clone();
    app::storage::ingest(&db, &m).await.unwrap();
    let ctx = app::conversation::reconstruct(&db, "demo", "202", &cfg)
        .await
        .unwrap()
        .unwrap();
    let out = Mock::fixtures().unwrap().extract(&ctx).await.unwrap();
    app::storage::delete_message(&db, "demo", "202", &m.id)
        .await
        .unwrap();
    assert!(app::reconciliation::apply(&db, &ctx, out).await.is_err());
    let item = app::storage::items(&db, "demo", "202")
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(item.status, "open");
}
#[tokio::test]
async fn schema_and_evidence_reject_injection_and_ambiguous_resolution() {
    let (db, cfg) = setup().await;
    let mut m = Mock::fixtures().unwrap().scenarios[0].messages[0].clone();
    m.edited += 1;
    app::storage::ingest(&db, &m).await.unwrap();
    let ctx = app::conversation::reconstruct(&db, "demo", "201", &cfg)
        .await
        .unwrap()
        .unwrap();
    let mut p = Mock::fixtures().unwrap().scenarios[0].proposals[0]
        .proposal
        .clone();
    p.status = Status::Resolved;
    p.explicit_resolution = false;
    assert!(app::reconciliation::validate(&p, &ctx).is_err());
    p.explicit_resolution = true;
    p.confidence = 0.5;
    assert!(app::reconciliation::validate(&p, &ctx).is_err());
    p.status = Status::Open;
    p.confidence = 0.9;
    p.sources = vec!["another-tenant".into()];
    assert!(app::reconciliation::validate(&p, &ctx).is_err());
    assert!(
        serde_json::from_str::<app::domain::Extraction>(
            r#"{"items":[],"execute":"send a message"}"#
        )
        .is_err()
    );
}
#[tokio::test]
async fn cross_tenant_and_channel_claims_are_denied() {
    let (db, cfg) = setup().await;
    app::storage::tenant(&db, "other", "Other").await.unwrap();
    app::storage::channel(&db, "other", "100", "Other", "201", "private", None, true)
        .await
        .unwrap();
    let mut m = Mock::fixtures().unwrap().scenarios[0].messages[0].clone();
    m.tenant = "other".into();
    app::storage::ingest(&db, &m).await.unwrap();
    let ctx = app::conversation::reconstruct(&db, "other", "201", &cfg)
        .await
        .unwrap()
        .unwrap();
    assert!(ctx.existing.is_empty());
    assert!(ctx.messages.iter().all(|m| m.tenant == "other"));
    let mut p = Mock::fixtures().unwrap().scenarios[0].proposals[0]
        .proposal
        .clone();
    p.existing_id = Some(
        app::storage::items(&db, "demo", "201").await.unwrap()[0]
            .id
            .clone(),
    );
    assert!(app::reconciliation::validate(&p, &ctx).is_err());
    let u = app::auth::User {
        id: "stranger".into(),
        tenant: "other".into(),
        name: "Other".into(),
        admin: false,
        csrf: "".into(),
    };
    assert!(!app::auth::channel_access(&db, &u, "201").await.unwrap());
}
#[tokio::test]
async fn excluded_channels_and_expired_leases() {
    let (db, cfg) = setup().await;
    sqlx::query("UPDATE channels SET included=0 WHERE id='201'")
        .execute(&db)
        .await
        .unwrap();
    let mut m = Mock::fixtures().unwrap().scenarios[0].messages[0].clone();
    m.edited += 10;
    assert!(!app::storage::ingest(&db, &m).await.unwrap());
    app::demo::seed(&db, &cfg, true).await.unwrap();
    sqlx::query("INSERT OR REPLACE INTO jobs(tenant,channel,lease) VALUES('demo','202',?)")
        .bind(app::now() + 300)
        .execute(&db)
        .await
        .unwrap();
    assert!(app::storage::claim_job(&db).await.unwrap().is_none());
    sqlx::query("UPDATE jobs SET lease=0")
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        app::storage::claim_job(&db).await.unwrap().unwrap().1,
        "202"
    );
}
#[tokio::test]
async fn disconnect_cascades_and_retention_removes_snapshots() {
    let (db, _) = setup().await;
    app::storage::disconnect(&db, "demo", "100").await.unwrap();
    for table in [
        "items",
        "messages",
        "audit",
        "runs",
        "jobs",
        "channels",
        "item_sources",
    ] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(n, 0, "{table}");
    }
}
#[tokio::test]
async fn retries_are_durable_and_bounded() {
    let (db, _) = setup().await;
    sqlx::query("INSERT INTO jobs(tenant,channel) VALUES('demo','201')")
        .execute(&db)
        .await
        .unwrap();
    for _ in 0..5 {
        app::storage::fail_job(&db, "demo", "201").await.unwrap();
    }
    let failed: bool =
        sqlx::query_scalar("SELECT failed FROM jobs WHERE tenant='demo' AND channel='201'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(failed);
    assert!(app::storage::claim_job(&db).await.unwrap().is_none());
}
#[test]
fn encrypted_credentials_are_bound_to_tenant_and_tamper_evident() {
    let key = [42u8; 32];
    let sealed = app::secrets::seal(&key, "sensitive", "a:discord").unwrap();
    assert!(!sealed.contains("sensitive"));
    assert_eq!(
        app::secrets::open(&key, &sealed, "a:discord").unwrap(),
        "sensitive"
    );
    assert!(app::secrets::open(&key, &sealed, "b:discord").is_err());
    assert!(app::secrets::open(&[43u8; 32], &sealed, "a:discord").is_err());
}
#[test]
fn unsafe_configurations_fail_closed() {
    let mut c = Config::default();
    c.llm.enabled = true;
    assert!(c.validate().is_err());
    c.llm.enabled = false;
    c.discord.enabled = true;
    assert!(c.validate().is_err());
    c.discord.enabled = false;
    c.demo = true;
    c.bind = "0.0.0.0:3000".into();
    assert!(c.validate().is_err());
}
#[tokio::test]
async fn no_provider_work_is_sent_for_unconfigured_channels() {
    let (db, cfg) = setup().await;
    let changed = app::scheduler::drain(
        &db,
        &cfg,
        &Mock::fixtures().unwrap(),
        &Notifications::default(),
    )
    .await
    .unwrap();
    assert_eq!(changed, 0);
}

#[cfg(unix)]
#[test]
fn local_token_file_accepts_private_file_and_rejects_exposed_or_invalid_content() {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("discord-token");
    std::fs::write(&path, "synthetic-test-token\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        app::secrets::read_token_file(&path).unwrap(),
        "synthetic-test-token"
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(app::secrets::read_token_file(&path).is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    for invalid in ["", "Bot some-token", "\"some-token\""] {
        std::fs::write(&path, invalid).unwrap();
        assert!(app::secrets::read_token_file(&path).is_err());
    }
}

#[tokio::test]
async fn bounded_batches_do_not_include_future_channel_messages() {
    let (db, mut cfg) = setup().await;
    let initial = Mock::fixtures().unwrap().scenarios[0].messages[0].clone();
    for offset in 1..=3 {
        let mut m = initial.clone();
        m.id = format!("future-{offset}");
        m.created += offset * 100;
        m.edited = m.created;
        app::storage::ingest(&db, &m).await.unwrap();
    }
    cfg.max_batch = 1;
    let ctx = app::conversation::reconstruct(&db, "demo", "201", &cfg)
        .await
        .unwrap()
        .unwrap();
    assert!(ctx.messages.iter().any(|m| m.id == "future-1"));
    assert!(ctx.messages.iter().any(|m| m.id == initial.id));
    assert!(
        !ctx.messages
            .iter()
            .any(|m| m.id == "future-2" || m.id == "future-3")
    );
}

#[tokio::test]
async fn change_evidence_is_bound_to_transition_and_deleted_with_source() {
    let (db, cfg) = setup().await;
    app::demo::seed(&db, &cfg, true).await.unwrap();
    let count:i64=sqlx::query_scalar("SELECT COUNT(*) FROM audit_evidence e JOIN audit a ON a.tenant=e.tenant AND a.seq=e.audit_seq WHERE a.actor='model'").fetch_one(&db).await.unwrap();
    assert!(count > 0);
    let invalid:i64=sqlx::query_scalar("SELECT COUNT(*) FROM audit_evidence e JOIN messages m ON m.tenant=e.tenant AND m.id=e.message WHERE instr(m.content,e.quote)=0").fetch_one(&db).await.unwrap();
    assert_eq!(invalid, 0);
    let (message,channel):(String,String)=sqlx::query_as("SELECT e.message,m.channel FROM audit_evidence e JOIN messages m ON m.tenant=e.tenant AND m.id=e.message LIMIT 1").fetch_one(&db).await.unwrap();
    app::storage::delete_message(&db, "demo", &channel, &message)
        .await
        .unwrap();
    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_evidence WHERE message=?")
        .bind(message)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(remaining, 0);
}
