use anyhow::Result;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use chrono::{DateTime, Utc};
use discord_operational_inbox::{self as app, digest::*};
use http_body_util::BodyExt;
use lettre::Message;
use std::sync::Mutex;
use tower::ServiceExt;

#[derive(Default)]
struct Mail {
    messages: Mutex<Vec<String>>,
    fail: bool,
}
impl Mailer for Mail {
    async fn send(&self, message: Message) -> Result<()> {
        self.messages
            .lock()
            .unwrap()
            .push(String::from_utf8(message.formatted()).unwrap());
        anyhow::ensure!(!self.fail, "simulated SMTP failure");
        Ok(())
    }
}
fn now(s: &str) -> DateTime<Utc> {
    s.parse().unwrap()
}
async fn setup() -> (sqlx::SqlitePool, app::config::Config, String) {
    let db = app::storage::connect("sqlite::memory:").await.unwrap();
    let mut cfg = app::config::Config {
        tenant: "demo".into(),
        public_origin: "https://inbox.example".into(),
        ..Default::default()
    };
    cfg.demo = true;
    app::demo::seed(&db, &cfg, false).await.unwrap();
    cfg.demo = false;
    let (id, _) = app::auth::create_user(&db, "demo", "Staff", true)
        .await
        .unwrap();
    cfg.digest.enabled = true;
    cfg.digest.smtp_host = "smtp.example".into();
    cfg.digest.from = "Inbox <inbox@example.com>".into();
    cfg.digest.recipients.push(Recipient {
        user_id: id.clone(),
        email: "staff@example.com".into(),
        ..Default::default()
    });
    // Make fixture work relevant independently of wall clock.
    sqlx::query("UPDATE items SET status='awaiting_response',due=NULL")
        .execute(&db)
        .await
        .unwrap();
    (db, cfg, id)
}
async fn enable(db: &sqlx::SqlitePool, cfg: &app::config::Config) {
    save_subscription(
        db,
        &cfg.tenant,
        &cfg.digest.recipients[0],
        true,
        "08:00",
        "UTC",
    )
    .await
    .unwrap();
}
#[test]
fn schedule_boundaries_and_dst() {
    let mut s = Subscription {
        destination: "x".into(),
        enabled: true,
        local_time: "08:00".into(),
        timezone: "UTC".into(),
    };
    assert!(
        due_date(&s, now("2026-12-09T07:59:00Z"), 180)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        due_date(&s, now("2026-12-09T08:00:00Z"), 180)
            .unwrap()
            .as_deref(),
        Some("2026-12-09")
    );
    assert!(
        due_date(&s, now("2026-12-09T11:00:00Z"), 180)
            .unwrap()
            .is_none()
    );
    assert!(
        due_date(&s, now("2026-12-10T00:00:00Z"), 180)
            .unwrap()
            .is_none()
    );
    s.timezone = "America/Los_Angeles".into();
    s.local_time = "02:30".into();
    assert!(
        due_date(&s, now("2026-03-08T10:00:00Z"), 180)
            .unwrap()
            .is_some()
    );
    s.local_time = "01:30".into();
    assert_eq!(
        due_date(&s, now("2026-11-01T08:30:00Z"), 180).unwrap(),
        due_date(&s, now("2026-11-01T09:30:00Z"), 180).unwrap()
    );
    s.timezone = "Asia/Kolkata".into();
    s.local_time = "08:00".into();
    assert!(
        due_date(&s, now("2026-12-09T02:30:00Z"), 180)
            .unwrap()
            .is_some()
    );
    assert!(schedule("8:00", "UTC").is_err());
    assert!(schedule("08:00", "Not/AZone").is_err());
}
#[tokio::test]
async fn configuration_and_destination_changes() {
    let (db, mut cfg, id) = setup().await;
    cfg.validate().unwrap();
    enable(&db, &cfg).await;
    assert!(
        subscription(&db, "demo", &cfg.digest.recipients[0])
            .await
            .unwrap()
            .enabled
    );
    cfg.digest.recipients[0].email = "new@example.com".into();
    assert!(
        !subscription(&db, "demo", &cfg.digest.recipients[0])
            .await
            .unwrap()
            .enabled
    );
    assert!(
        save_subscription(
            &db,
            "another",
            &cfg.digest.recipients[0],
            true,
            "08:00",
            "UTC"
        )
        .await
        .is_err()
    );
    cfg.demo = true;
    assert!(cfg.validate().is_err());
    cfg.demo = false;
    cfg.public_origin = "http://inbox.example".into();
    assert!(cfg.validate().is_err());
    cfg.public_origin = "https://inbox.example".into();
    cfg.digest.recipients.push(Recipient {
        user_id: id,
        ..cfg.digest.recipients[0].clone()
    });
    assert!(cfg.validate().is_err());
}
#[tokio::test]
async fn permission_scope_and_statuses() {
    let (db, cfg, id) = setup().await;
    let time = now("2026-12-09T08:00:00Z").timestamp();
    let all = build(&db, &cfg, &id, time).await.unwrap();
    assert!(!all.items.is_empty());
    sqlx::query("UPDATE users SET admin=0 WHERE id=?")
        .bind(&id)
        .execute(&db)
        .await
        .unwrap();
    assert!(build(&db, &cfg, &id, time).await.unwrap().items.is_empty());
    sqlx::query("INSERT INTO grants SELECT tenant,?,id FROM channels WHERE tenant='demo'")
        .bind(&id)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(
        build(&db, &cfg, &id, time).await.unwrap().items.len(),
        all.items.len()
    );
    let mut other = cfg.clone();
    other.tenant = "other".into();
    assert!(
        build(&db, &other, &id, time)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    sqlx::query("UPDATE channels SET included=0")
        .execute(&db)
        .await
        .unwrap();
    assert!(build(&db, &cfg, &id, time).await.unwrap().items.is_empty());
    sqlx::query("UPDATE channels SET included=1")
        .execute(&db)
        .await
        .unwrap();
    for status in ["resolved", "dismissed", "snoozed"] {
        sqlx::query("UPDATE items SET status=?")
            .bind(status)
            .execute(&db)
            .await
            .unwrap();
        assert!(build(&db, &cfg, &id, time).await.unwrap().items.is_empty());
    }
}
#[tokio::test]
async fn opt_in_disabled_empty_and_daily_deduplication() {
    let (db, mut cfg, id) = setup().await;
    let mail = Mail::default();
    let time = now("2026-12-09T08:00:00Z");
    tick(&db, &cfg, &mail, time).await.unwrap();
    assert!(mail.messages.lock().unwrap().is_empty());
    enable(&db, &cfg).await;
    cfg.digest.enabled = false;
    tick(&db, &cfg, &mail, time).await.unwrap();
    assert!(mail.messages.lock().unwrap().is_empty());
    cfg.digest.enabled = true;
    let (a, b) = tokio::join!(tick(&db, &cfg, &mail, time), tick(&db, &cfg, &mail, time));
    a.unwrap();
    b.unwrap();
    assert_eq!(mail.messages.lock().unwrap().len(), 1);
    assert_eq!(history(&db, "demo", &id).await.unwrap()[0].state, "sent");
    tick(&db, &cfg, &mail, now("2026-12-10T08:00:00Z"))
        .await
        .unwrap();
    assert_eq!(mail.messages.lock().unwrap().len(), 2);
    sqlx::query("DELETE FROM grants")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET admin=0")
        .execute(&db)
        .await
        .unwrap();
    tick(&db, &cfg, &mail, now("2026-12-11T08:00:00Z"))
        .await
        .unwrap();
    assert_eq!(history(&db, "demo", &id).await.unwrap()[0].state, "empty");
    assert_eq!(mail.messages.lock().unwrap().len(), 2);
}
#[tokio::test]
async fn uncertain_attempts_are_not_retried() {
    let (db, cfg, id) = setup().await;
    enable(&db, &cfg).await;
    let mail = Mail {
        fail: true,
        ..Default::default()
    };
    let time = now("2026-12-09T08:00:00Z");
    tick(&db, &cfg, &mail, time).await.unwrap();
    tick(&db, &cfg, &mail, time).await.unwrap();
    assert_eq!(mail.messages.lock().unwrap().len(), 1);
    assert_eq!(
        history(&db, "demo", &id).await.unwrap()[0].state,
        "uncertain"
    );
    sqlx::query("UPDATE digest_deliveries SET state='reserved'")
        .execute(&db)
        .await
        .unwrap();
    tick(&db, &cfg, &mail, time + chrono::Duration::minutes(6))
        .await
        .unwrap();
    assert_eq!(
        history(&db, "demo", &id).await.unwrap()[0].state,
        "uncertain"
    );
    assert_eq!(mail.messages.lock().unwrap().len(), 1);
}
#[tokio::test]
async fn stale_cooldown_truncation_and_html_escaping() {
    let (db, mut cfg, id) = setup().await;
    enable(&db, &cfg).await;
    let time = now("2026-12-09T08:00:00Z");
    let mail = Mail::default();
    sqlx::query("UPDATE items SET status='open',activity=?,title='<script>bad</script>'")
        .bind(time.timestamp() - 10 * 86400)
        .execute(&db)
        .await
        .unwrap();
    let digest = build(&db, &cfg, &id, time.timestamp()).await.unwrap();
    assert!(!digest.items.is_empty());
    assert!(
        !digest
            .html(&cfg.public_origin)
            .unwrap()
            .contains("<script>")
    );
    assert!(digest.html(&cfg.public_origin).unwrap().contains("script"));
    cfg.digest.max_items = 1;
    assert!(
        build(&db, &cfg, &id, time.timestamp())
            .await
            .unwrap()
            .truncated
    );
    cfg.digest.max_items = 100;
    tick(&db, &cfg, &mail, time).await.unwrap();
    assert!(
        build(&db, &cfg, &id, time.timestamp() + 86400)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        !build(&db, &cfg, &id, time.timestamp() + 8 * 86400)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    sqlx::query("UPDATE items SET activity=activity+1")
        .execute(&db)
        .await
        .unwrap();
    assert!(
        !build(&db, &cfg, &id, time.timestamp() + 86400)
            .await
            .unwrap()
            .items
            .is_empty()
    );
}
#[tokio::test]
async fn digest_routes_require_auth_origin_and_csrf() {
    let (db, mut cfg, _) = setup().await;
    let (id, token) = app::auth::create_user(&db, "demo", "Viewer", true)
        .await
        .unwrap();
    cfg.digest.recipients[0].user_id = id.clone();
    let session = app::auth::login(&db, &token).await.unwrap();
    let csrf: String = sqlx::query_scalar("SELECT csrf FROM sessions WHERE user_id=?")
        .bind(&id)
        .fetch_one(&db)
        .await
        .unwrap();
    let router = app::web::router(app::web::App {
        db: db.clone(),
        cfg: cfg.clone(),
        events: Default::default(),
    });
    let request = |method: &str, cookie: &str, origin: &str, body: String| {
        Request::builder()
            .method(method)
            .uri("/digest")
            .header("cookie", format!("inbox_session={cookie}"))
            .header("origin", origin)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    assert_eq!(
        router
            .clone()
            .oneshot(request("GET", "bad", "", String::new()))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let response = router
        .clone()
        .oneshot(request("GET", &session, "", String::new()))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let html = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("staff@example.com"));
    let body = format!("csrf={csrf}&enabled=on&local_time=08%3A00&timezone=America%2FLos_Angeles");
    assert_eq!(
        router
            .clone()
            .oneshot(request(
                "POST",
                &session,
                "https://evil.example",
                body.clone()
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert!(
        !router
            .clone()
            .oneshot(request(
                "POST",
                &session,
                &cfg.public_origin,
                body.replace(&csrf, "bad")
            ))
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert_eq!(
        router
            .clone()
            .oneshot(request("POST", &session, &cfg.public_origin, body))
            .await
            .unwrap()
            .status(),
        StatusCode::SEE_OTHER
    );
    assert!(
        subscription(&db, "demo", &cfg.digest.recipients[0])
            .await
            .unwrap()
            .enabled
    );
    assert!(
        router
            .oneshot(request(
                "POST",
                &session,
                &cfg.public_origin,
                format!("csrf={csrf}&local_time=25%3A00&timezone=UTC")
            ))
            .await
            .unwrap()
            .status()
            .is_client_error()
    );
}

#[tokio::test]
async fn deadlines_are_bounded_and_inference_is_visible() {
    let (db, cfg, id) = setup().await;
    let time = now("2026-12-09T08:00:00Z").timestamp();
    sqlx::query("UPDATE items SET status='open',activity=?,due=NULL")
        .bind(time)
        .execute(&db)
        .await
        .unwrap();
    assert!(build(&db, &cfg, &id, time).await.unwrap().items.is_empty());
    sqlx::query("UPDATE items SET due=?,basis=?")
        .bind(time + 8 * 86400)
        .bind(r#"{"due":"inferred"}"#)
        .execute(&db)
        .await
        .unwrap();
    assert!(build(&db, &cfg, &id, time).await.unwrap().items.is_empty());
    sqlx::query("UPDATE items SET due=?")
        .bind(time + 86400)
        .execute(&db)
        .await
        .unwrap();
    let digest = build(&db, &cfg, &id, time).await.unwrap();
    assert!(!digest.items.is_empty());
    assert!(digest.items.iter().all(|i| i.reason == "Upcoming deadline"));
    assert!(
        digest
            .html(&cfg.public_origin)
            .unwrap()
            .contains("inferred; verify")
    );
    sqlx::query("UPDATE items SET due=?")
        .bind(time - 1)
        .execute(&db)
        .await
        .unwrap();
    assert!(
        build(&db, &cfg, &id, time)
            .await
            .unwrap()
            .items
            .iter()
            .all(|i| i.reason == "Overdue")
    );
}
