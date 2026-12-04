use discord_operational_inbox as app;
#[tokio::test]
async fn durable_sync_observations_distinguish_failure_and_scope() {
    let db = app::storage::connect("sqlite::memory:").await.unwrap();
    let cfg = app::config::Config {
        demo: true,
        tenant: "demo".into(),
        ..Default::default()
    };
    app::demo::seed(&db, &cfg, false).await.unwrap();
    let mut u = app::auth::User {
        id: "reviewer".into(),
        tenant: "demo".into(),
        name: "Reviewer".into(),
        admin: true,
        csrf: String::new(),
    };
    app::processing_health::record_sync(&db, "demo", "201", true)
        .await
        .unwrap();
    let success: Option<i64> =
        sqlx::query_scalar("SELECT last_success FROM ingestion_health WHERE channel='201'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(success.is_some());
    app::processing_health::record_sync(&db, "demo", "201", false)
        .await
        .unwrap();
    let rows = app::processing_health::channels(&db, &u).await.unwrap();
    assert!(
        rows.iter()
            .any(|c| c.sync_failed && c.last_success == success && c.last_received.is_some())
    );
    assert!(
        rows.iter()
            .any(|c| c.sync_label(app::now(), 300) == "Last sync attempt failed")
    );
    u.admin = false;
    assert!(
        app::processing_health::channels(&db, &u)
            .await
            .unwrap()
            .is_empty()
    );
    u.admin = true;
    u.tenant = "other".into();
    assert!(
        app::processing_health::channels(&db, &u)
            .await
            .unwrap()
            .is_empty()
    );
}
#[test]
fn queued_processing_retry_and_stale_states_are_distinct() {
    let mut c = app::processing_health::ChannelHealth {
        name: "test".into(),
        last_success: None,
        last_received: None,
        sync_failed: false,
        backfill_done: false,
        pending: false,
        failed: false,
        lease: 0,
        attempts: 0,
        revisions: 0,
    };
    assert_eq!(c.sync_label(1000, 300), "Not yet checked");
    c.last_success = Some(100);
    assert_eq!(c.sync_label(1000, 300), "Sync check overdue");
    assert_eq!(c.processing_label(1000), "No pending analysis");
    c.pending = true;
    assert_eq!(c.processing_label(1000), "Queued");
    c.lease = 1100;
    assert_eq!(c.processing_label(1000), "Processing");
    c.lease = 0;
    c.attempts = 1;
    assert_eq!(c.processing_label(1000), "Waiting to retry");
    c.failed = true;
    assert_eq!(c.processing_label(1000), "Failed — retry required");
}
