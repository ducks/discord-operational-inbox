use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use discord_operational_inbox as app;
use http_body_util::BodyExt;
use tower::ServiceExt;
async fn setup() -> (axum::Router, sqlx::SqlitePool, String) {
    let db = app::storage::connect("sqlite::memory:").await.unwrap();
    let cfg = app::config::Config {
        demo: true,
        tenant: "demo".into(),
        secure_cookies: false,
        ..Default::default()
    };
    app::demo::seed(&db, &cfg, false).await.unwrap();
    let (_, token) = app::auth::create_user(&db, "demo", "Operator", true)
        .await
        .unwrap();
    let session = app::auth::login(&db, &token).await.unwrap();
    let router = app::web::router(app::web::App {
        db: db.clone(),
        cfg,
        events: Default::default(),
    });
    (router, db, session)
}
fn req(path: &str, session: &str) -> Request<Body> {
    Request::builder()
        .uri(path)
        .header("cookie", format!("inbox_session={session}"))
        .body(Body::empty())
        .unwrap()
}
#[tokio::test]
async fn unauthenticated_users_cannot_read_data() {
    let (r, _, _) = setup().await;
    for path in ["/inbox", "/admin", "/events", "/items/nope"] {
        assert_eq!(
            r.clone()
                .oneshot(req(path, "invalid"))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
}
#[tokio::test]
async fn tenant_scope_search_and_html_escaping() {
    let (r, db, s) = setup().await;
    sqlx::query(
        "UPDATE items SET title='<script>alert(1)</script>' WHERE identity='brief-approval'",
    )
    .execute(&db)
    .await
    .unwrap();
    let response = r.clone().oneshot(req("/inbox", &s)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(!body.contains("<script>alert(1)</script>"));
    assert!(body.contains("script"));
    let (_, token) = app::auth::create_user(&db, "demo", "No grants", false)
        .await
        .unwrap();
    let other = app::auth::login(&db, &token).await.unwrap();
    let res = r.oneshot(req("/inbox", &other)).await.unwrap();
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(!body.contains("Deliver the first rough cut"));
    assert!(body.contains("<strong>0</strong><span>Outstanding</span>"));
    assert!(body.contains("<strong>0</strong><span>Blocked</span>"));
}
#[tokio::test]
async fn mutations_require_origin_and_csrf() {
    let (r, db, s) = setup().await;
    let id: String = sqlx::query_scalar("SELECT id FROM items LIMIT 1")
        .fetch_one(&db)
        .await
        .unwrap();
    let path = format!("/items/{id}");
    let request = Request::builder()
        .method("POST")
        .uri(&path)
        .header("cookie", format!("inbox_session={s}"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(
            "csrf=wrong&version=1&status=resolved&owner=&due=&snooze=",
        ))
        .unwrap();
    assert_eq!(
        r.clone().oneshot(request).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let request = Request::builder()
        .method("POST")
        .uri(path)
        .header("cookie", format!("inbox_session={s}"))
        .header("origin", "http://127.0.0.1:3000")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(
            "csrf=wrong&version=1&status=resolved&owner=&due=&snooze=",
        ))
        .unwrap();
    assert_eq!(
        r.oneshot(request).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
}
#[tokio::test]
async fn manual_correction_is_audited_and_stale_version_rejected() {
    let (r, db, s) = setup().await;
    let (id, version): (String, i64) = sqlx::query_as("SELECT id,version FROM items LIMIT 1")
        .fetch_one(&db)
        .await
        .unwrap();
    let csrf: String = sqlx::query_scalar("SELECT csrf FROM sessions WHERE hash=?")
        .bind(app::auth::hash(&s))
        .fetch_one(&db)
        .await
        .unwrap();
    for expected in [StatusCode::SEE_OTHER, StatusCode::CONFLICT] {
        let request = Request::builder()
            .method("POST")
            .uri(format!("/items/{id}"))
            .header("cookie", format!("inbox_session={s}"))
            .header("origin", "http://127.0.0.1:3000")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(format!(
                "csrf={csrf}&version={version}&status=resolved&owner=Human&due=&snooze="
            )))
            .unwrap();
        assert_eq!(r.clone().oneshot(request).await.unwrap().status(), expected);
    }
    let locked: bool = sqlx::query_scalar("SELECT human_locked FROM items WHERE id=?")
        .bind(&id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(locked);
    let reason: String =
        sqlx::query_scalar("SELECT reason FROM audit WHERE item=? ORDER BY seq DESC LIMIT 1")
            .bind(&id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(reason, "Human correction");
}
#[tokio::test]
async fn foreign_tenant_item_ids_return_not_found() {
    let (r, db, _) = setup().await;
    let id: String = sqlx::query_scalar("SELECT id FROM items LIMIT 1")
        .fetch_one(&db)
        .await
        .unwrap();
    app::storage::tenant(&db, "other", "Other").await.unwrap();
    let (_, token) = app::auth::create_user(&db, "other", "Other admin", true)
        .await
        .unwrap();
    let session = app::auth::login(&db, &token).await.unwrap();
    assert_eq!(
        r.oneshot(req(&format!("/items/{id}"), &session))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn attention_view_explains_only_outstanding_authorized_work() {
    let (r, db, s) = setup().await;
    sqlx::query("UPDATE items SET status='open',due=NULL")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE items SET title='Urgent example',status='blocked',due=1 WHERE identity='brief-approval'").execute(&db).await.unwrap();
    let res = r
        .clone()
        .oneshot(req("/inbox?view=attention", &s))
        .await
        .unwrap();
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(body.contains("Urgent example"));
    assert!(body.contains("Deadline has passed · Progress is blocked"));
    assert!(!body.contains("Deliver the first rough cut"));
    for status in ["resolved", "dismissed", "snoozed"] {
        sqlx::query("UPDATE items SET status=? WHERE identity='brief-approval'")
            .bind(status)
            .execute(&db)
            .await
            .unwrap();
        let res = r
            .clone()
            .oneshot(req("/inbox?view=attention", &s))
            .await
            .unwrap();
        let body = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
            .unwrap();
        assert!(!body.contains("Urgent example"));
    }
    sqlx::query(
        "UPDATE items SET status='awaiting_response',due=NULL WHERE identity='brief-approval'",
    )
    .execute(&db)
    .await
    .unwrap();
    let res = r
        .clone()
        .oneshot(req("/inbox?view=attention", &s))
        .await
        .unwrap();
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(body.contains("Waiting for a response"));
    let (_, token) = app::auth::create_user(&db, "demo", "No grants", false)
        .await
        .unwrap();
    let session = app::auth::login(&db, &token).await.unwrap();
    let res = r
        .oneshot(req("/inbox?view=attention", &session))
        .await
        .unwrap();
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(!body.contains("Urgent example"));
}

#[tokio::test]
async fn restructuring_routes_require_csrf_and_render_forms() {
    let (r, db, s) = setup().await;
    let id: String = sqlx::query_scalar("SELECT id FROM items WHERE identity='brief-approval'")
        .fetch_one(&db)
        .await
        .unwrap();
    let response = r
        .clone()
        .oneshot(req(&format!("/items/{id}"), &s))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(body.contains("Split into separate tasks"));
    assert!(body.contains("Merge a duplicate"));
    for (route, fields) in [
        ("merge", "target=other%3A1"),
        (
            "split",
            "title=New&description=New&remaining_title=Old&remaining_description=Old&message=source",
        ),
    ] {
        let request = Request::builder()
            .method("POST")
            .uri(format!("/items/{id}/{route}"))
            .header("cookie", format!("inbox_session={s}"))
            .header("origin", "http://127.0.0.1:3000")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(format!("csrf=invalid&version=1&{fields}")))
            .unwrap();
        assert_eq!(
            r.clone().oneshot(request).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
}

#[tokio::test]
async fn detail_explains_changes_with_direct_evidence_links() {
    let (r, db, s) = setup().await;
    let id: String = sqlx::query_scalar("SELECT id FROM items WHERE identity='brief-approval'")
        .fetch_one(&db)
        .await
        .unwrap();
    let res = r.oneshot(req(&format!("/items/{id}"), &s)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(body.contains("View the message behind this change"));
    assert!(body.contains("Status: Not set → awaiting response"));
    assert!(body.contains("https://discord.com/channels/"));
}

#[tokio::test]
async fn review_acceptance_is_audited_protected_and_versioned() {
    let (r, db, s) = setup().await;
    sqlx::query("UPDATE items SET owner=NULL WHERE identity='brief-approval'")
        .execute(&db)
        .await
        .unwrap();
    let (id, version): (String, i64) =
        sqlx::query_as("SELECT id,version FROM items WHERE identity='brief-approval'")
            .fetch_one(&db)
            .await
            .unwrap();
    let csrf: String = sqlx::query_scalar("SELECT csrf FROM sessions WHERE hash=?")
        .bind(app::auth::hash(&s))
        .fetch_one(&db)
        .await
        .unwrap();
    let res = r
        .clone()
        .oneshot(req("/inbox?view=review", &s))
        .await
        .unwrap();
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(body.contains("Responsible party is unknown"));
    assert!(body.contains(&format!("/items/{id}/accept")));
    for expected in [StatusCode::SEE_OTHER, StatusCode::CONFLICT] {
        let request = Request::builder()
            .method("POST")
            .uri(format!("/items/{id}/accept"))
            .header("cookie", format!("inbox_session={s}"))
            .header("origin", "http://127.0.0.1:3000")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(format!("csrf={csrf}&version={version}")))
            .unwrap();
        assert_eq!(r.clone().oneshot(request).await.unwrap().status(), expected);
    }
    let item: app::domain::Item = sqlx::query_as("SELECT * FROM items WHERE id=?")
        .bind(&id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(item.human_locked && !item.review);
    assert!(item.owner.is_none());
    let res = r
        .clone()
        .oneshot(req("/inbox?view=review", &s))
        .await
        .unwrap();
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(!body.contains(&format!("/items/{id}/accept")));
    // Source changes force another review even after human acceptance.
    sqlx::query("UPDATE items SET review=1 WHERE id=?")
        .bind(&id)
        .execute(&db)
        .await
        .unwrap();
    let res = r.oneshot(req("/inbox?view=review", &s)).await.unwrap();
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(body.contains(&format!("/items/{id}/accept")));
    assert!(body.contains("Source changed or was deleted"));
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE item=? AND reason LIKE 'Human review accepted%'",
    )
    .bind(&id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn review_queue_flags_inference_and_confidence_without_scope_leaks() {
    let (r, db, s) = setup().await;
    sqlx::query("UPDATE items SET owner='Known',confidence=1,basis='{}',review=0,human_locked=0,status='open'").execute(&db).await.unwrap();
    let id: String = sqlx::query_scalar("SELECT id FROM items WHERE identity='brief-approval'")
        .fetch_one(&db)
        .await
        .unwrap();
    for (basis, confidence, expected) in [
        (r#"{"due":"inferred"}"#, 1.0, "Contains model inference"),
        ("{}", 0.5, "Low model confidence"),
    ] {
        sqlx::query("UPDATE items SET basis=?,confidence=? WHERE id=?")
            .bind(basis)
            .bind(confidence)
            .bind(&id)
            .execute(&db)
            .await
            .unwrap();
        let res = r
            .clone()
            .oneshot(req("/inbox?view=review", &s))
            .await
            .unwrap();
        let body = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
            .unwrap();
        assert!(body.contains(expected));
    }
    let (_, token) = app::auth::create_user(&db, "demo", "No access", false)
        .await
        .unwrap();
    let other = app::auth::login(&db, &token).await.unwrap();
    let res = r.oneshot(req("/inbox?view=review", &other)).await.unwrap();
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(!body.contains(&format!("/items/{id}/accept")));
}

#[tokio::test]
async fn processing_health_is_authenticated_and_channel_scoped() {
    let (r, db, s) = setup().await;
    assert_eq!(
        r.clone()
            .oneshot(req("/processing", "invalid"))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    sqlx::query("UPDATE channels SET name='Private health channel' WHERE id='201'")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO jobs(tenant,channel,failed) VALUES('demo','201',1)")
        .execute(&db)
        .await
        .unwrap();
    let res = r.clone().oneshot(req("/processing", &s)).await.unwrap();
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(body.contains("1 channels pending · 1 failed"));
    assert!(body.contains("Private health channel"));
    assert!(body.contains("Discord ingestion disabled"));
    let (_, token) = app::auth::create_user(&db, "demo", "No access", false)
        .await
        .unwrap();
    let other = app::auth::login(&db, &token).await.unwrap();
    let res = r.oneshot(req("/processing", &other)).await.unwrap();
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(!body.contains("Private health channel"));
    assert!(body.contains("0 channels pending · 0 failed"));
}
