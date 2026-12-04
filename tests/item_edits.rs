use app::{
    auth::User,
    domain::Item,
    item_edits::{self, EditError, Split},
};
use discord_operational_inbox as app;
use sqlx::SqlitePool;
async fn setup() -> (SqlitePool, User, Item, Item) {
    let db = app::storage::connect("sqlite::memory:").await.unwrap();
    let cfg = app::config::Config {
        demo: true,
        tenant: "demo".into(),
        ..Default::default()
    };
    app::demo::seed(&db, &cfg, false).await.unwrap();
    let (id, _) = app::auth::create_user(&db, "demo", "Reviewer", true)
        .await
        .unwrap();
    let u = User {
        id,
        tenant: "demo".into(),
        name: "Reviewer".into(),
        admin: true,
        csrf: String::new(),
    };
    let old: Item = sqlx::query_as("SELECT * FROM items WHERE identity='brief-approval'")
        .fetch_one(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO items(id,tenant,channel,identity,kind,title,description,basis,confidence,status,created,activity) SELECT 'duplicate',tenant,channel,'duplicate',kind,'Duplicate',description,basis,confidence,status,created,activity FROM items WHERE id=?").bind(&old.id).execute(&db).await.unwrap();
    let duplicate = sqlx::query_as("SELECT * FROM items WHERE id='duplicate'")
        .fetch_one(&db)
        .await
        .unwrap();
    (db, u, old, duplicate)
}
#[tokio::test]
async fn merge_retains_sources_and_history_and_rejects_replay() {
    let (db, u, old, target) = setup().await;
    item_edits::merge(&db, &u, &old.id, old.version, &target.id, target.version)
        .await
        .unwrap();
    let source: Item = sqlx::query_as("SELECT * FROM items WHERE id=?")
        .bind(&old.id)
        .fetch_one(&db)
        .await
        .unwrap();
    let kept: Item = sqlx::query_as("SELECT * FROM items WHERE id=?")
        .bind(&target.id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(source.status, "dismissed");
    assert!(source.human_locked && kept.human_locked);
    assert_eq!(kept.title, target.title);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM item_sources WHERE item=?")
        .bind(&target.id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(n > 0);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit WHERE reason LIKE 'Human merge%'")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(n, 2);
    assert!(matches!(
        item_edits::merge(&db, &u, &old.id, old.version, &target.id, target.version).await,
        Err(EditError::Conflict)
    ));
    assert!(matches!(
        item_edits::merge(&db, &u, &old.id, source.version, &target.id, kept.version).await,
        Err(EditError::Conflict)
    ));
}
#[tokio::test]
async fn merge_rejects_scope_changes_and_stale_target_without_partial_writes() {
    let (db, mut u, old, target) = setup().await;
    assert!(matches!(
        item_edits::merge(&db, &u, &old.id, old.version, &target.id, 99).await,
        Err(EditError::Conflict)
    ));
    u.admin = false;
    assert!(matches!(
        item_edits::merge(&db, &u, &old.id, old.version, &target.id, target.version).await,
        Err(EditError::NotFound)
    ));
    u.admin = true;
    u.tenant = "foreign".into();
    assert!(matches!(
        item_edits::merge(&db, &u, &old.id, old.version, &target.id, target.version).await,
        Err(EditError::NotFound)
    ));
    u.tenant = "demo".into();
    let other: Item = sqlx::query_as("SELECT * FROM items WHERE identity='rough-cut'")
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(matches!(
        item_edits::merge(&db, &u, &old.id, old.version, &other.id, other.version).await,
        Err(EditError::Invalid)
    ));
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM item_links")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(n, 0);
    let status: String = sqlx::query_scalar("SELECT status FROM items WHERE id=?")
        .bind(&old.id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(status, old.status);
}
#[tokio::test]
async fn split_shares_selected_evidence_without_inventing_owner_or_deadline() {
    let (db, u, old, _) = setup().await;
    let source: String =
        sqlx::query_scalar("SELECT message FROM item_sources WHERE item=? LIMIT 1")
            .bind(&old.id)
            .fetch_one(&db)
            .await
            .unwrap();
    let form = || Split {
        version: old.version,
        title: "Separate approval",
        description: "Check the deliverable separately",
        remaining_title: "Original approval",
        remaining_description: "Only the original scope",
        message: &source,
    };
    let id = item_edits::split(&db, &u, &old.id, form()).await.unwrap();
    let new: Item = sqlx::query_as("SELECT * FROM items WHERE id=?")
        .bind(&id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(new.human_locked);
    assert!(new.owner.is_none() && new.due.is_none());
    assert_eq!(new.status, "open");
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM item_sources WHERE message=? AND item IN (?,?)")
            .bind(&source)
            .bind(&old.id)
            .bind(&id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(n, 2);
    assert!(matches!(
        item_edits::split(&db, &u, &old.id, form()).await,
        Err(EditError::Conflict)
    ));
    app::storage::delete_message(&db, &u.tenant, &old.channel, &source)
        .await
        .unwrap();
    let description: String = sqlx::query_scalar("SELECT description FROM items WHERE id=?")
        .bind(&id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(description.is_empty());
}
#[tokio::test]
async fn split_rejects_unrelated_evidence_without_creating_work() {
    let (db, u, old, _) = setup().await;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM items")
        .fetch_one(&db)
        .await
        .unwrap();
    let result = item_edits::split(
        &db,
        &u,
        &old.id,
        Split {
            version: old.version,
            title: "Task",
            description: "Work",
            remaining_title: "Original",
            remaining_description: "Remaining",
            message: "foreign-message",
        },
    )
    .await;
    assert!(matches!(result, Err(EditError::Invalid)));
    let after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM items")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(n, after);
}
