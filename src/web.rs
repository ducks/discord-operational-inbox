use crate::{
    auth::{self, User},
    config::Config,
    domain::Item,
    notifications::Notifications,
};
use askama::Template;
use axum::{
    Router,
    extract::{Form, Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{
        Html, IntoResponse, Redirect, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use futures::StreamExt;
use serde::Deserialize;
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};
use std::{convert::Infallible, sync::Arc};
#[derive(Clone)]
pub struct App {
    pub db: SqlitePool,
    pub cfg: Config,
    pub events: Notifications,
}
type WebResult<T> = Result<T, WebError>;
pub struct WebError(StatusCode);
impl From<anyhow::Error> for WebError {
    fn from(_: anyhow::Error) -> Self {
        Self(StatusCode::BAD_REQUEST)
    }
}
impl From<sqlx::Error> for WebError {
    fn from(_: sqlx::Error) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR)
    }
}
impl From<askama::Error> for WebError {
    fn from(_: askama::Error) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR)
    }
}
impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        (
            self.0,
            "Request could not be completed. Refresh and try again.",
        )
            .into_response()
    }
}
async fn user(app: &App, h: &HeaderMap) -> WebResult<User> {
    auth::current(&app.db, h)
        .await
        .map_err(|error| match error {
            sqlx::Error::RowNotFound => WebError(StatusCode::UNAUTHORIZED),
            other => {
                log_auth_failure(&other);
                WebError(StatusCode::SERVICE_UNAVAILABLE)
            }
        })
}
pub fn router(app: App) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/inbox", get(inbox))
        .route("/login", get(login_page).post(login))
        .route("/logout", post(logout))
        .route("/items/{id}", get(detail).post(update))
        .route("/items/{id}/accept", post(accept_review))
        .route("/items/{id}/merge", post(merge_item))
        .route("/items/{id}/split", post(split_item))
        .route("/demo/followups", post(followups))
        .route("/events", get(events))
        .route("/admin", get(admin))
        .route("/admin/retry", post(retry))
        .route("/admin/disconnect", post(disconnect))
        .route("/healthz", get(health))
        .route("/processing", get(processing))
        .route("/digest", get(digest_page).post(digest_save))
        .route(
            "/static/app.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("../static/app.css"),
                )
            }),
        )
        .route(
            "/static/htmx.min.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../static/htmx.min.js"),
                )
            }),
        )
        .route(
            "/static/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../static/app.js"),
                )
            }),
        )
        .layer(axum::extract::DefaultBodyLimit::max(32768))
        .layer(middleware::from_fn_with_state(
            Arc::new(app.clone()),
            security,
        ))
        .with_state(Arc::new(app))
}
async fn security(State(a): State<Arc<App>>, req: Request, next: Next) -> Response {
    if req.method() != axum::http::Method::GET
        && req.method() != axum::http::Method::HEAD
        && req.headers().get("origin").and_then(|x| x.to_str().ok())
            != Some(a.cfg.public_origin.as_str())
    {
        return (StatusCode::FORBIDDEN, "Invalid request origin").into_response();
    }
    let is_get = req.method() == axum::http::Method::GET;
    let path = req.uri().path().to_owned();
    let destination = safe_return_to(
        req.uri()
            .path_and_query()
            .map(|v| v.as_str())
            .unwrap_or("/"),
    );
    let htmx = req.headers().get("hx-request").is_some_and(|v| v == "true");
    let html = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|part| part.trim().starts_with("text/html"))
        });
    let mut r = next.run(req).await;
    if r.status() == StatusCode::UNAUTHORIZED && path != "/login" && path != "/events" {
        let query = reqwest::Url::parse_with_params(
            "https://local.invalid/login",
            &[("next", destination.as_str())],
        )
        .expect("fixed login URL");
        let location = format!("/login?{}", query.query().unwrap_or(""));
        if is_get && htmx {
            r = (
                [(header::HeaderName::from_static("hx-redirect"), location)],
                "",
            )
                .into_response();
        } else if is_get && html {
            r = Redirect::to(&location).into_response();
        }
    }
    let h = r.headers_mut();
    h.insert("content-security-policy","default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'".parse().unwrap());
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    h.insert("referrer-policy", "same-origin".parse().unwrap());
    h.insert("cache-control", "no-store".parse().unwrap());
    r
}
#[derive(Template)]
#[template(path = "login.html")]
struct LoginTemplate {
    title: String,
    demo: bool,
    next: String,
    error: &'static str,
}
/// Allow only canonical application page paths; never redirect to external origins.
fn safe_return_to(value: &str) -> String {
    let path = value.split('?').next().unwrap_or("/");
    let allowed = matches!(path, "/" | "/inbox" | "/digest" | "/admin" | "/processing")
        || path
            .strip_prefix("/items/")
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
    if allowed
        && value.len() <= 2048
        && !value.contains(['\\', '#'])
        && !value.chars().any(char::is_control)
    {
        value.to_owned()
    } else {
        "/".into()
    }
}
fn log_auth_failure(error: &sqlx::Error) {
    // Log classification/code only: database messages can contain data or SQL.
    let (kind, code) = match error {
        sqlx::Error::Database(e) => ("database", e.code().map(|v| v.into_owned())),
        sqlx::Error::PoolClosed => ("pool_closed", None),
        sqlx::Error::PoolTimedOut => ("pool_timeout", None),
        sqlx::Error::Io(_) => ("io", None),
        _ => ("other", None),
    };
    tracing::error!(kind, code, "Authentication storage unavailable");
}
#[derive(Deserialize, Default)]
struct LoginQuery {
    #[serde(default)]
    next: String,
}
async fn login_page(
    State(a): State<Arc<App>>,
    Query(q): Query<LoginQuery>,
) -> WebResult<Html<String>> {
    Ok(Html(
        LoginTemplate {
            title: a.cfg.title.clone(),
            demo: a.cfg.demo,
            next: safe_return_to(&q.next),
            error: "",
        }
        .render()?,
    ))
}
#[derive(Deserialize)]
struct LoginForm {
    token: String,
    #[serde(default)]
    next: String,
}
fn session_cookie(a: &App, token: &str) -> String {
    format!(
        "inbox_session={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=43200{}",
        if a.cfg.secure_cookies { "; Secure" } else { "" }
    )
}
async fn login(State(a): State<Arc<App>>, Form(f): Form<LoginForm>) -> WebResult<Response> {
    // Random high-entropy tokens avoid password guessing; constant time delay bounds brute force.
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    let destination = safe_return_to(&f.next);
    let session = match auth::login(&a.db, &f.token).await {
        Ok(session) => session,
        Err(error) => {
            let (status, message) = match error {
                sqlx::Error::RowNotFound => (
                    StatusCode::UNAUTHORIZED,
                    "Access token not recognized. Check it and try again.",
                ),
                other => {
                    log_auth_failure(&other);
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        "Sign-in is temporarily unavailable. Please try again shortly.",
                    )
                }
            };
            return Ok((
                status,
                Html(
                    LoginTemplate {
                        title: a.cfg.title.clone(),
                        demo: a.cfg.demo,
                        next: destination,
                        error: message,
                    }
                    .render()?,
                ),
            )
                .into_response());
        }
    };
    Ok((
        [(header::SET_COOKIE, session_cookie(&a, &session))],
        Redirect::to(&destination),
    )
        .into_response())
}
#[derive(Deserialize)]
struct CsrfForm {
    csrf: String,
}
async fn logout(
    State(a): State<Arc<App>>,
    h: HeaderMap,
    Form(f): Form<CsrfForm>,
) -> WebResult<Response> {
    let u = user(&a, &h).await?;
    auth::csrf(&u, &f.csrf)?;
    if let Some(s) = auth::cookie(&h, "inbox_session") {
        sqlx::query("DELETE FROM sessions WHERE hash=?")
            .bind(auth::hash(&s))
            .execute(&a.db)
            .await?;
    }
    Ok((
        [(
            header::SET_COOKIE,
            "inbox_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
        )],
        Redirect::to("/login"),
    )
        .into_response())
}
#[derive(Deserialize, Default, Clone)]
#[serde(default)]
pub struct Filters {
    pub view: String,
    pub q: String,
    pub status: String,
    pub channel: String,
    pub server: String,
    pub person: String,
    pub after: String,
    pub before: String,
    pub page: i64,
}
#[derive(sqlx::FromRow)]
struct ChannelOption {
    id: String,
    name: String,
}
#[derive(sqlx::FromRow)]
struct Triage {
    outstanding: i64,
    blocked: i64,
    awaiting: i64,
    upcoming: i64,
}
impl InboxTemplate {
    fn channel_label(&self, id: &str) -> &str {
        self.channels
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.as_str())
            .unwrap_or("Unknown channel")
    }
}
#[derive(Template)]
#[template(path = "index.html")]
struct IndexTemplate {
    title: String,
    workspace: String,
    notice: String,
    user: User,
    demo: bool,
}
#[derive(Template)]
#[template(path = "inbox.html")]
struct InboxTemplate {
    full: bool,
    items: Vec<Item>,
    triage: Triage,
    f: Filters,
    channels: Vec<ChannelOption>,
    servers: Vec<ChannelOption>,
    heading: String,
    summary: String,
    total: i64,
    next: i64,
    previous: i64,
    now: i64,
    csrf: String,
    review_confidence: f64,
}
async fn index(State(a): State<Arc<App>>, h: HeaderMap) -> WebResult<Response> {
    let u = match user(&a, &h).await {
        Ok(u) => u,
        Err(WebError(StatusCode::UNAUTHORIZED)) => {
            return Ok(Redirect::to("/login").into_response());
        }
        Err(error) => return Err(error),
    };
    Ok(Html(
        IndexTemplate {
            title: a.cfg.title.clone(),
            workspace: a.cfg.tenant_name.clone(),
            notice: a.cfg.workspace_notice.clone(),
            user: u,
            demo: a.cfg.demo,
        }
        .render()?,
    )
    .into_response())
}
fn scope<'a>(q: &mut QueryBuilder<'a, Sqlite>, u: &'a User) {
    q.push(" i.tenant=").push_bind(&u.tenant).push(" AND EXISTS(SELECT 1 FROM channels c WHERE c.tenant=i.tenant AND c.id=i.channel AND c.included=1 AND (").push_bind(u.admin).push(" OR EXISTS(SELECT 1 FROM grants g WHERE g.tenant=c.tenant AND g.channel=c.id AND g.user_id=").push_bind(&u.id).push(")))");
}
async fn inbox(
    State(a): State<Arc<App>>,
    h: HeaderMap,
    Query(mut f): Query<Filters>,
) -> WebResult<Html<String>> {
    let u = user(&a, &h).await?;
    f.page = f.page.clamp(0, 10000);
    let mut counts = QueryBuilder::new(
        "SELECT COUNT(*) AS outstanding, COALESCE(SUM(i.status='blocked'),0) AS blocked, COALESCE(SUM(i.status='awaiting_response'),0) AS awaiting, COALESCE(SUM(i.due IS NOT NULL AND i.due<=",
    );
    counts
        .push_bind(crate::now() + 7 * 86400)
        .push("),0) AS upcoming FROM items i WHERE");
    scope(&mut counts, &u);
    counts.push(" AND i.status NOT IN ('resolved','dismissed','snoozed')");
    let triage = counts.build_query_as::<Triage>().fetch_one(&a.db).await?;
    let mut q = QueryBuilder::new("SELECT i.* FROM items i WHERE");
    scope(&mut q, &u);
    let heading = match f.view.as_str() {
        "review" => "Review uncertain items",
        "attention" => "Needs your attention",
        "followups" => "Outstanding follow-ups",
        "awaiting" => "Awaiting response",
        "deadlines" => "Upcoming deadlines",
        "stale" => "Stale conversations",
        "resolved" => "Recently resolved",
        "daily" => "Daily summary",
        "weekly" => "Weekly summary",
        _ => "Operational inbox",
    };
    match f.view.as_str() {
        "review" => {
            q.push(" AND i.status NOT IN ('dismissed','snoozed') AND (i.review=1 OR (i.status<>'resolved' AND i.human_locked=0 AND (i.owner IS NULL OR i.confidence<").push_bind(a.cfg.review_confidence).push(" OR EXISTS(SELECT 1 FROM json_each(CASE WHEN json_valid(i.basis) THEN i.basis ELSE '{}' END) WHERE key IN ('classification','owner','requester','due') AND value='inferred'))))");
        }
        "attention" => {
            q.push(" AND i.status NOT IN ('resolved','dismissed','snoozed') AND (i.status IN ('blocked','awaiting_response') OR i.due<").push_bind(crate::now()).push(")");
        }
        "awaiting" => {
            q.push(" AND i.status='awaiting_response'");
        }
        "followups" => {
            q.push(" AND i.status NOT IN ('resolved','dismissed','snoozed') AND i.kind IN ('follow_up','request','question','commitment')");
        }
        "deadlines" => {
            q.push(
                " AND i.due IS NOT NULL AND i.status NOT IN ('resolved','dismissed') AND i.due<=",
            )
            .push_bind(crate::now() + 7 * 86400);
        }
        "stale" => {
            q.push(" AND i.status NOT IN ('resolved','dismissed','snoozed') AND i.activity<")
                .push_bind(crate::now() - a.cfg.stale_days * 86400);
        }
        "resolved" => {
            q.push(" AND i.status='resolved'");
        }
        "daily" | "weekly" => {
            q.push(" AND EXISTS(SELECT 1 FROM audit au WHERE au.tenant=i.tenant AND au.item=i.id AND au.at>=").push_bind(crate::now()-if f.view=="daily"{86400}else{7*86400}).push(")");
        }
        _ => {
            if f.status.is_empty() {
                q.push(" AND i.status NOT IN ('resolved','dismissed','snoozed')");
            }
        }
    }
    for (col, val) in [
        ("i.status", &f.status),
        ("i.channel", &f.channel),
        ("i.owner", &f.person),
    ] {
        if !val.is_empty() {
            q.push(" AND ").push(col).push("=").push_bind(val);
        }
    }
    if !f.server.is_empty() {
        q.push(" AND i.channel IN (SELECT id FROM channels WHERE tenant=i.tenant AND server=")
            .push_bind(&f.server)
            .push(")");
    }
    if !f.q.trim().is_empty() {
        let phrase = format!("\"{}\"", f.q.replace('"', "\"\""));
        q.push(" AND i.rowid IN (SELECT rowid FROM items_fts WHERE items_fts MATCH ")
            .push_bind(phrase)
            .push(")");
    }
    for (value, op) in [(&f.after, ">="), (&f.before, "<=")] {
        if !value.is_empty() {
            let dt = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .map_err(|_| WebError(StatusCode::BAD_REQUEST))?;
            q.push(" AND i.created").push(op).push_bind(
                dt.and_hms_opt(
                    if op == "<=" { 23 } else { 0 },
                    if op == "<=" { 59 } else { 0 },
                    if op == "<=" { 59 } else { 0 },
                )
                .unwrap()
                .and_utc()
                .timestamp(),
            );
        }
    }
    q.push(" ORDER BY CASE WHEN i.status='blocked' THEN 0 ELSE 1 END, i.due IS NULL,i.due,i.activity DESC LIMIT 51 OFFSET ").push_bind(f.page*50);
    let mut items = q.build_query_as::<Item>().fetch_all(&a.db).await?;
    let more = items.len() > 50;
    items.truncate(50);
    let channels=sqlx::query_as("SELECT c.id,CASE WHEN p.id IS NOT NULL THEN p.name || ' / ' || c.name ELSE c.name END AS name FROM channels c LEFT JOIN channels p ON p.tenant=c.tenant AND p.id=c.parent AND p.included=1 WHERE c.tenant=? AND c.included=1 AND (? OR EXISTS(SELECT 1 FROM grants g WHERE g.tenant=c.tenant AND g.channel=c.id AND g.user_id=?)) ORDER BY c.name").bind(&u.tenant).bind(u.admin).bind(&u.id).fetch_all(&a.db).await?;
    let servers=sqlx::query_as("SELECT DISTINCT s.id,s.name FROM servers s JOIN channels c ON c.tenant=s.tenant AND c.server=s.id WHERE s.tenant=? AND c.included=1 AND (? OR EXISTS(SELECT 1 FROM grants g WHERE g.tenant=c.tenant AND g.channel=c.id AND g.user_id=?))").bind(&u.tenant).bind(u.admin).bind(&u.id).fetch_all(&a.db).await?;
    let summary=if f.view=="daily"||f.view=="weekly"{"Items changed during this period. This summary is derived from the audit trail; no additional model processing."}else{"Persistent work, grounded in conversation. Review evidence before acting."}.to_string();
    Ok(Html(
        InboxTemplate {
            full: !h.contains_key("HX-Request"),
            total: items.len() as i64,
            triage,
            next: if more { f.page + 1 } else { -1 },
            previous: f.page - 1,
            now: crate::now(),
            csrf: u.csrf,
            review_confidence: a.cfg.review_confidence,
            items,
            f,
            channels,
            servers,
            heading: heading.into(),
            summary,
        }
        .render()?,
    ))
}
#[derive(sqlx::FromRow)]
struct Source {
    id: String,
    content: String,
    author_name: String,
    channel: String,
    server: String,
    deleted: bool,
}
impl Source {
    fn url(&self) -> String {
        format!(
            "https://discord.com/channels/{}/{}/{}",
            self.server, self.channel, self.id
        )
    }
}
#[derive(sqlx::FromRow)]
struct Audit {
    seq: i64,
    #[sqlx(skip)]
    evidence: Vec<ChangeEvidence>,
    actor: String,
    reason: String,
    at: i64,
    after_json: String,
    before_json: Option<String>,
}
#[derive(sqlx::FromRow)]
struct ChangeEvidence {
    field: String,
    quote: String,
    message: String,
    channel: String,
    server: String,
    changed: bool,
}
impl ChangeEvidence {
    fn url(&self) -> String {
        format!(
            "https://discord.com/channels/{}/{}/{}",
            self.server, self.channel, self.message
        )
    }
}
impl Audit {
    fn changes(&self) -> Vec<String> {
        let before: serde_json::Value = self
            .before_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        let after: serde_json::Value = serde_json::from_str(&self.after_json).unwrap_or_default();
        let label = |value: &serde_json::Value, field: &str| -> String {
            if field == "due"
                && let Some(n) = value.as_i64()
            {
                return chrono::DateTime::from_timestamp(n, 0)
                    .map(|d| d.format("%b %d, %Y %H:%M UTC").to_string())
                    .unwrap_or_else(|| "Unknown date".into());
            }
            value
                .as_str()
                .map(|v| v.replace('_', " "))
                .unwrap_or_else(|| "Not set".into())
        };
        [
            ("status", "Status"),
            ("owner", "Responsible party"),
            ("due", "Deadline"),
            ("requester", "Requesting party"),
        ]
        .iter()
        .filter(|(field, _)| !after[*field].is_null() || !before[*field].is_null())
        .filter(|(field, _)| before[*field] != after[*field])
        .map(|(field, name)| {
            format!(
                "{name}: {} → {}",
                label(&before[*field], field),
                label(&after[*field], field)
            )
        })
        .collect()
    }
    fn transition(&self) -> String {
        let before: serde_json::Value = self
            .before_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        let after: serde_json::Value = serde_json::from_str(&self.after_json).unwrap_or_default();
        format!(
            "{} → {}",
            before["status"]
                .as_str()
                .unwrap_or("New item")
                .replace('_', " "),
            after["status"]
                .as_str()
                .unwrap_or("Updated")
                .replace('_', " ")
        )
    }
    fn time_label(&self) -> String {
        chrono::DateTime::from_timestamp(self.at, 0)
            .map(|d| d.format("%b %d · %H:%M UTC").to_string())
            .unwrap_or_default()
    }
}
#[derive(Template)]
#[template(path = "detail.html")]
struct DetailTemplate {
    full: bool,
    channel: String,
    notice: String,
    item: Item,
    sources: Vec<Source>,
    merge_targets: Vec<Item>,
    related: Vec<RelatedItem>,
    audit: Vec<Audit>,
    csrf: String,
}
async fn get_item(a: &App, u: &User, id: &str) -> WebResult<Item> {
    let item: Item = sqlx::query_as("SELECT * FROM items WHERE tenant=? AND id=?")
        .bind(&u.tenant)
        .bind(id)
        .fetch_optional(&a.db)
        .await?
        .ok_or(WebError(StatusCode::NOT_FOUND))?;
    if !auth::channel_access(&a.db, u, &item.channel).await? {
        return Err(WebError(StatusCode::NOT_FOUND));
    }
    Ok(item)
}
async fn detail(
    State(a): State<Arc<App>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> WebResult<Html<String>> {
    let u = user(&a, &h).await?;
    let item = get_item(&a, &u, &id).await?;
    let channel: String = sqlx::query_scalar("SELECT name FROM channels WHERE tenant=? AND id=?")
        .bind(&u.tenant)
        .bind(&item.channel)
        .fetch_one(&a.db)
        .await?;
    let sources=sqlx::query_as("SELECT m.id,m.content,m.author_name,m.channel,c.server,m.deleted FROM item_sources s JOIN messages m ON m.tenant=s.tenant AND m.id=s.message JOIN channels c ON c.tenant=m.tenant AND c.id=m.channel WHERE s.tenant=? AND s.item=? ORDER BY m.created").bind(&u.tenant).bind(&id).fetch_all(&a.db).await?;
    let merge_targets = sqlx::query_as("SELECT * FROM items WHERE tenant=? AND channel=? AND id<>? AND status NOT IN ('resolved','dismissed','snoozed') ORDER BY title").bind(&u.tenant).bind(&item.channel).bind(&id).fetch_all(&a.db).await?;
    let related = sqlx::query_as("SELECT i.id,i.title,l.operation FROM item_links l JOIN items i ON i.tenant=l.tenant AND i.id=CASE WHEN l.source=? THEN l.target ELSE l.source END WHERE l.tenant=? AND (l.source=? OR l.target=?) AND i.channel=?").bind(&id).bind(&u.tenant).bind(&id).bind(&id).bind(&item.channel).fetch_all(&a.db).await?;
    let mut audit=sqlx::query_as::<_, Audit>("SELECT seq,actor,reason,at,after_json,before_json FROM audit WHERE tenant=? AND item=? ORDER BY seq DESC LIMIT 50").bind(&u.tenant).bind(&id).fetch_all(&a.db).await?;
    for entry in &mut audit {
        entry.evidence = sqlx::query_as("SELECT e.field,e.quote,e.message,m.channel,c.server,(m.edited<>e.source_edited) AS changed FROM audit_evidence e JOIN messages m ON m.tenant=e.tenant AND m.id=e.message JOIN channels c ON c.tenant=m.tenant AND c.id=m.channel WHERE e.tenant=? AND e.audit_seq=? AND m.channel=? AND m.deleted=0 ORDER BY e.field,e.message").bind(&u.tenant).bind(entry.seq).bind(&item.channel).fetch_all(&a.db).await?;
    }
    Ok(Html(
        DetailTemplate {
            channel,
            notice: a.cfg.workspace_notice.clone(),
            full: !h.contains_key("HX-Request"),
            item,
            sources,
            merge_targets,
            related,
            audit,
            csrf: u.csrf,
        }
        .render()?,
    ))
}
#[derive(sqlx::FromRow)]
struct RelatedItem {
    id: String,
    title: String,
    operation: String,
}
impl From<crate::item_edits::EditError> for WebError {
    fn from(e: crate::item_edits::EditError) -> Self {
        use crate::item_edits::EditError::*;
        Self(match e {
            Invalid => StatusCode::BAD_REQUEST,
            Conflict => StatusCode::CONFLICT,
            NotFound => StatusCode::NOT_FOUND,
            Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
        })
    }
}
#[derive(Deserialize)]
struct AcceptForm {
    csrf: String,
    version: i64,
}
async fn accept_review(
    State(a): State<Arc<App>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Form(f): Form<AcceptForm>,
) -> WebResult<Redirect> {
    let u = user(&a, &h).await?;
    auth::csrf(&u, &f.csrf)?;
    let old = get_item(&a, &u, &id).await?;
    if old.status == "dismissed" {
        return Err(WebError(StatusCode::CONFLICT));
    }
    let mut tx = a.db.begin().await?;
    let result=sqlx::query("UPDATE items SET human_locked=1,review=0,version=version+1 WHERE tenant=? AND id=? AND version=?").bind(&u.tenant).bind(&id).bind(f.version).execute(&mut *tx).await?;
    if result.rows_affected() != 1 {
        return Err(WebError(StatusCode::CONFLICT));
    }
    let after: Item = sqlx::query_as("SELECT * FROM items WHERE tenant=? AND id=?")
        .bind(&u.tenant)
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO audit(tenant,item,actor,at,before_json,after_json,reason,prompt_version) VALUES(?,?,?,?,?,?,'Human review accepted as recorded; unknown fields remain unknown','none')").bind(&u.tenant).bind(&id).bind(&u.name).bind(crate::now()).bind(serde_json::to_string(&old).unwrap()).bind(serde_json::to_string(&after).unwrap()).execute(&mut *tx).await?;
    tx.commit().await?;
    a.events.changed(&u.tenant);
    Ok(Redirect::to("/inbox?view=review"))
}
#[derive(Deserialize)]
struct MergeForm {
    csrf: String,
    version: i64,
    target: String,
}
async fn merge_item(
    State(a): State<Arc<App>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Form(f): Form<MergeForm>,
) -> WebResult<Redirect> {
    let u = user(&a, &h).await?;
    auth::csrf(&u, &f.csrf)?;
    let (target, version) = f
        .target
        .split_once(':')
        .ok_or(WebError(StatusCode::BAD_REQUEST))?;
    let version = version
        .parse()
        .map_err(|_| WebError(StatusCode::BAD_REQUEST))?;
    crate::item_edits::merge(&a.db, &u, &id, f.version, target, version).await?;
    a.events.changed(&u.tenant);
    Ok(Redirect::to(&format!("/items/{target}")))
}
#[derive(Deserialize)]
struct SplitForm {
    csrf: String,
    version: i64,
    title: String,
    description: String,
    remaining_title: String,
    remaining_description: String,
    message: String,
}
async fn split_item(
    State(a): State<Arc<App>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Form(f): Form<SplitForm>,
) -> WebResult<Redirect> {
    let u = user(&a, &h).await?;
    auth::csrf(&u, &f.csrf)?;
    let new = crate::item_edits::split(
        &a.db,
        &u,
        &id,
        crate::item_edits::Split {
            version: f.version,
            title: &f.title,
            description: &f.description,
            remaining_title: &f.remaining_title,
            remaining_description: &f.remaining_description,
            message: &f.message,
        },
    )
    .await?;
    a.events.changed(&u.tenant);
    Ok(Redirect::to(&format!("/items/{new}")))
}
#[derive(Deserialize)]
struct UpdateForm {
    csrf: String,
    version: i64,
    status: String,
    owner: String,
    due: String,
    snooze: String,
    unlock: Option<String>,
    clear_due: Option<String>,
}
async fn update(
    State(a): State<Arc<App>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Form(f): Form<UpdateForm>,
) -> WebResult<Response> {
    let u = user(&a, &h).await?;
    auth::csrf(&u, &f.csrf)?;
    let old = get_item(&a, &u, &id).await?;
    let merged: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM item_links WHERE tenant=? AND source=? AND operation='merge')",
    )
    .bind(&u.tenant)
    .bind(&id)
    .fetch_one(&a.db)
    .await?;
    if merged {
        return Err(WebError(StatusCode::CONFLICT));
    }
    let status: crate::domain::Status =
        serde_json::from_value(serde_json::Value::String(f.status.clone()))
            .map_err(|_| WebError(StatusCode::BAD_REQUEST))?;
    if f.owner.len() > 200 {
        return Err(WebError(StatusCode::BAD_REQUEST));
    }
    let parse = |s: &str| -> WebResult<Option<i64>> {
        if s.is_empty() {
            Ok(None)
        } else {
            Ok(Some(
                chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M")
                    .map_err(|_| WebError(StatusCode::BAD_REQUEST))?
                    .and_utc()
                    .timestamp(),
            ))
        }
    };
    let snooze = parse(&f.snooze)?;
    if status == crate::domain::Status::Snoozed && snooze.is_none_or(|n| n <= crate::now()) {
        return Err(WebError(StatusCode::BAD_REQUEST));
    }
    let due = if f.clear_due.is_some() {
        None
    } else if f.due.is_empty() {
        old.due
    } else {
        parse(&f.due)?
    };
    let mut tx = a.db.begin().await?;
    let updated=sqlx::query("UPDATE items SET status=?,owner=?,due=?,snoozed_until=?,human_locked=?,review=0,version=version+1 WHERE tenant=? AND id=? AND version=?").bind(&f.status).bind(if f.owner.is_empty(){None}else{Some(&f.owner)}).bind(due).bind(snooze).bind(f.unlock.is_none()).bind(&u.tenant).bind(&id).bind(f.version).execute(&mut *tx).await?;
    if updated.rows_affected() != 1 {
        return Err(WebError(StatusCode::CONFLICT));
    }
    let after: Item = sqlx::query_as("SELECT * FROM items WHERE tenant=? AND id=?")
        .bind(&u.tenant)
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO audit(tenant,item,actor,at,before_json,after_json,reason,prompt_version) VALUES(?,?,?,?,?,?,'Human correction','none')").bind(&u.tenant).bind(&id).bind(&u.name).bind(crate::now()).bind(serde_json::to_string(&old).unwrap()).bind(serde_json::to_string(&after).unwrap()).execute(&mut *tx).await?;
    tx.commit().await?;
    a.events.changed(&u.tenant);
    Ok((
        [("HX-Trigger", "inbox-changed"), ("HX-Redirect", "/")],
        Redirect::to("/"),
    )
        .into_response())
}
async fn followups(
    State(a): State<Arc<App>>,
    h: HeaderMap,
    Form(f): Form<CsrfForm>,
) -> WebResult<Response> {
    let u = user(&a, &h).await?;
    auth::csrf(&u, &f.csrf)?;
    if !a.cfg.demo || !u.admin {
        return Err(WebError(StatusCode::FORBIDDEN));
    }
    crate::demo::seed(&a.db, &a.cfg, true).await?;
    a.events.changed(&u.tenant);
    Ok((
        [("HX-Trigger", "inbox-changed")],
        "Follow-ups processed. Review Recently resolved and Upcoming deadlines.",
    )
        .into_response())
}
async fn events(
    State(a): State<Arc<App>>,
    h: HeaderMap,
) -> WebResult<Sse<impl futures::Stream<Item = Result<Event, Infallible>>>> {
    let u = user(&a, &h).await?;
    let stream = tokio_stream::wrappers::BroadcastStream::new(a.events.0.subscribe()).filter_map(
        move |result| {
            let event = match result {
                Ok(t) if t == u.tenant => {
                    Some(Ok(Event::default().event("inbox-changed").data("refresh")))
                }
                _ => None,
            };
            async move { event }
        },
    );
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}
async fn health(State(a): State<Arc<App>>) -> WebResult<&'static str> {
    sqlx::query("SELECT 1").execute(&a.db).await?;
    Ok("ok")
}
#[derive(Template)]
#[template(path = "processing.html")]
struct ProcessingTemplate {
    full: bool,
    channels: Vec<crate::processing_health::ChannelHealth>,
    now: i64,
    stale_seconds: i64,
    mode: String,
    discord: bool,
    pending: usize,
    failed: usize,
    revisions: i64,
    last_sync: String,
}
async fn processing(State(a): State<Arc<App>>, h: HeaderMap) -> WebResult<Html<String>> {
    let u = user(&a, &h).await?;
    let channels = crate::processing_health::channels(&a.db, &u).await?;
    let pending = channels
        .iter()
        .filter(|c| c.pending || c.revisions > 0)
        .count();
    let failed = channels.iter().filter(|c| c.failed).count();
    let revisions = channels.iter().map(|c| c.revisions).sum();
    let last_sync =
        crate::processing_health::timestamp(channels.iter().filter_map(|c| c.last_success).max());
    let mode = if a.cfg.demo {
        "Synthetic demo · deterministic analysis"
    } else if a.cfg.llm.enabled {
        "Model analysis enabled"
    } else {
        "Model analysis disabled — queued work will wait"
    }
    .into();
    Ok(Html(
        ProcessingTemplate {
            full: !h.contains_key("HX-Request"),
            channels,
            now: crate::now(),
            stale_seconds: a.cfg.sync_stale_seconds,
            mode,
            discord: a.cfg.discord.enabled,
            pending,
            failed,
            revisions,
            last_sync,
        }
        .render()?,
    ))
}
#[derive(sqlx::FromRow)]
struct Job {
    channel: String,
    attempts: i64,
    failed: bool,
}
#[derive(Template)]
#[template(path = "admin.html")]
struct AdminTemplate {
    csrf: String,
    jobs: Vec<Job>,
    channels: Vec<ChannelOption>,
    tokens: i64,
    cost: String,
}
async fn admin(State(a): State<Arc<App>>, h: HeaderMap) -> WebResult<Html<String>> {
    let u = user(&a, &h).await?;
    if !u.admin {
        return Err(WebError(StatusCode::FORBIDDEN));
    }
    let jobs = sqlx::query_as("SELECT channel,attempts,failed FROM jobs WHERE tenant=?")
        .bind(&u.tenant)
        .fetch_all(&a.db)
        .await?;
    let channels = sqlx::query_as("SELECT id,name FROM channels WHERE tenant=? ORDER BY name")
        .bind(&u.tenant)
        .fetch_all(&a.db)
        .await?;
    let row=sqlx::query("SELECT COALESCE(SUM(input_tokens+output_tokens),0) tokens,COALESCE(SUM(cost),0.0) cost FROM runs WHERE tenant=?").bind(&u.tenant).fetch_one(&a.db).await?;
    Ok(Html(
        AdminTemplate {
            csrf: u.csrf,
            jobs,
            channels,
            tokens: row.get("tokens"),
            cost: format!("{:.6}", row.get::<f64, _>("cost")),
        }
        .render()?,
    ))
}
async fn retry(
    State(a): State<Arc<App>>,
    h: HeaderMap,
    Form(f): Form<CsrfForm>,
) -> WebResult<Redirect> {
    let u = user(&a, &h).await?;
    auth::csrf(&u, &f.csrf)?;
    if !u.admin {
        return Err(WebError(StatusCode::FORBIDDEN));
    }
    sqlx::query(
        "UPDATE jobs SET failed=0,attempts=0,available=0,lease=0 WHERE tenant=? AND failed=1",
    )
    .bind(&u.tenant)
    .execute(&a.db)
    .await?;
    Ok(Redirect::to("/admin"))
}
#[derive(Deserialize)]
struct DisconnectForm {
    csrf: String,
    server: String,
}
async fn disconnect(
    State(a): State<Arc<App>>,
    h: HeaderMap,
    Form(f): Form<DisconnectForm>,
) -> WebResult<Redirect> {
    let u = user(&a, &h).await?;
    auth::csrf(&u, &f.csrf)?;
    if !u.admin {
        return Err(WebError(StatusCode::FORBIDDEN));
    }
    if a.cfg.discord.enabled && a.cfg.discord.servers.contains(&f.server) {
        return Err(WebError(StatusCode::CONFLICT));
    }
    crate::storage::disconnect(&a.db, &u.tenant, &f.server).await?;
    a.events.changed(&u.tenant);
    Ok(Redirect::to("/admin"))
}

#[derive(Template)]
#[template(path = "digest.html")]
struct DigestPage {
    csrf: String,
    configured: bool,
    active: bool,
    subscription: crate::digest::Subscription,
    digest: crate::digest::Digest,
    history: Vec<crate::digest::DeliveryRecord>,
}
async fn digest_page(State(a): State<Arc<App>>, h: HeaderMap) -> WebResult<Html<String>> {
    let u = user(&a, &h).await?;
    let recipient = a.cfg.digest.recipient(&u.id);
    let subscription = if let Some(r) = recipient {
        crate::digest::subscription(&a.db, &u.tenant, r).await?
    } else {
        crate::digest::Subscription {
            destination: String::new(),
            enabled: false,
            local_time: "08:00".into(),
            timezone: "UTC".into(),
        }
    };
    Ok(Html(
        DigestPage {
            csrf: u.csrf,
            configured: recipient.is_some(),
            active: a.cfg.digest.enabled,
            subscription,
            digest: crate::digest::build(&a.db, &a.cfg, &u.id, chrono::Utc::now().timestamp())
                .await?,
            history: crate::digest::history(&a.db, &u.tenant, &u.id).await?,
        }
        .render()?,
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DigestForm {
    csrf: String,
    enabled: Option<String>,
    local_time: String,
    timezone: String,
}
async fn digest_save(
    State(a): State<Arc<App>>,
    h: HeaderMap,
    Form(f): Form<DigestForm>,
) -> WebResult<Redirect> {
    let u = user(&a, &h).await?;
    auth::csrf(&u, &f.csrf)?;
    let r = a
        .cfg
        .digest
        .recipient(&u.id)
        .ok_or(WebError(StatusCode::FORBIDDEN))?;
    crate::digest::save_subscription(
        &a.db,
        &u.tenant,
        r,
        f.enabled.as_deref() == Some("on"),
        &f.local_time,
        &f.timezone,
    )
    .await?;
    Ok(Redirect::to("/digest"))
}
