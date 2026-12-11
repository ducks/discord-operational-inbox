use axum::{
    body::Body,
    http::{Request, StatusCode},
    response::Response,
};
use discord_operational_inbox as app;
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn setup() -> (axum::Router, sqlx::SqlitePool, String) {
    let db = app::storage::connect("sqlite::memory:").await.unwrap();
    let cfg = app::config::Config::default();
    app::storage::tenant(&db, &cfg.tenant, "Test")
        .await
        .unwrap();
    let (_, token) = app::auth::create_user(&db, &cfg.tenant, "Staff", true)
        .await
        .unwrap();
    let router = app::web::router(app::web::App {
        db: db.clone(),
        cfg,
        events: Default::default(),
    });
    (router, db, token)
}
fn login(token: &str, next: &str) -> Request<Body> {
    let url = reqwest::Url::parse_with_params(
        "https://example.test",
        &[("token", token), ("next", next)],
    )
    .unwrap();
    Request::builder()
        .method("POST")
        .uri("/login")
        .header("origin", "http://127.0.0.1:3000")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(url.query().unwrap().to_owned()))
        .unwrap()
}
async fn text(r: Response) -> String {
    String::from_utf8(r.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
}
#[tokio::test]
async fn invalid_tokens_keep_form_without_echoing_credentials() {
    let (r, db, _) = setup().await;
    let response = r
        .oneshot(login("secret-wrong-token", "/digest"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(!response.headers().contains_key("set-cookie"));
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body = text(response).await;
    assert!(body.contains("Access token not recognized"));
    assert!(body.contains("role=\"alert\""));
    assert!(body.contains("name=\"next\" value=\"/digest\""));
    assert!(!body.contains("secret-wrong-token"));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sessions")
            .fetch_one(&db)
            .await
            .unwrap(),
        0
    );
}
#[tokio::test]
async fn pasted_whitespace_is_trimmed_and_success_returns_to_requested_page() {
    let (r, _, token) = setup().await;
    let response = r
        .clone()
        .oneshot(login(&format!(" \n{token}\r\n"), "/digest"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()["location"], "/digest");
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let response = r
        .oneshot(
            Request::builder()
                .uri("/digest")
                .header("cookie", cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(text(response).await.contains("Daily email digest"));
}
#[tokio::test]
async fn database_failures_are_not_reported_as_bad_tokens() {
    let (r, db, token) = setup().await;
    db.close().await;
    let response = r.clone().oneshot(login(&token, "/digest")).await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = text(response).await;
    assert!(body.contains("Sign-in is temporarily unavailable"));
    assert!(!body.contains("Access token not recognized"));
    assert!(!body.contains(&token));
    for path in ["/", "/digest"] {
        let response = r
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("accept", "text/html")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(!response.headers().contains_key("location"));
    }
}
#[tokio::test]
async fn session_write_failures_are_also_unavailable() {
    let (r, db, token) = setup().await;
    sqlx::query("CREATE TRIGGER fail_session BEFORE INSERT ON sessions BEGIN SELECT RAISE(ABORT, 'test write failure'); END").execute(&db).await.unwrap();
    let response = r.oneshot(login(&token, "/digest")).await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = text(response).await;
    assert!(body.contains("Sign-in is temporarily unavailable"));
    assert!(!body.contains("test write failure"));
}
#[tokio::test]
async fn expired_browser_sessions_redirect_but_api_requests_remain_unauthorized() {
    let (r, db, token) = setup().await;
    let session = app::auth::login(&db, &token).await.unwrap();
    sqlx::query("UPDATE sessions SET expires=0")
        .execute(&db)
        .await
        .unwrap();
    for path in ["/digest", "/inbox?view=awaiting"] {
        let response = r
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("accept", "text/html")
                    .header("cookie", format!("inbox_session={session}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        let location = response.headers()["location"].to_str().unwrap();
        let url = reqwest::Url::parse(&format!("https://example.test{location}")).unwrap();
        assert_eq!(url.path(), "/login");
        assert_eq!(
            url.query_pairs().find(|(k, _)| k == "next").unwrap().1,
            path
        );
        let response = r
            .clone()
            .oneshot(
                Request::builder()
                    .uri(location)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
    let response = r
        .clone()
        .oneshot(
            Request::builder()
                .uri("/digest")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = r
        .oneshot(
            Request::builder()
                .uri("/inbox?view=awaiting")
                .header("hx-request", "true")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["hx-redirect"]
            .to_str()
            .unwrap()
            .starts_with("/login?next=")
    );
    assert!(text(response).await.is_empty());
}
#[tokio::test]
async fn redirect_targets_are_validated_on_both_get_and_post() {
    let (r, _, token) = setup().await;
    for target in [
        "https://evil.example",
        "//evil.example",
        "/\\evil.example",
        "/%2f%2fevil.example",
        "/login",
        "/logout",
        "/digest\r\nX: bad",
        "/items/not-a-uuid",
    ] {
        let url =
            reqwest::Url::parse_with_params("https://example.test/login", &[("next", target)])
                .unwrap();
        let response = r
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/login?{}", url.query().unwrap()))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(text(response).await.contains("name=\"next\" value=\"/\""));
        let response = r.clone().oneshot(login(&token, target)).await.unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers()["location"], "/");
    }
    let path = "/items/37e2e60b-89f1-4c22-91e3-4ff0b2d3c1d4";
    let response = r.oneshot(login(&token, path)).await.unwrap();
    assert_eq!(response.headers()["location"], path);
}
