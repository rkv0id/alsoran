//! Files, against a real Postgres and a real object store. Set ALSORAN_TEST_DATABASE_URL and
//! the ALSORAN_S3_* settings (address, bucket, key, secret) to run.

use alsoran_server::db::Db;
use alsoran_server::files::{self, Owner, Refusal, Store};
use alsoran_server::lines::apply_batch;
use alsoran_server::{read, view};
use axum::body::{to_bytes, Body};
use axum::http::StatusCode;
use serde_json::json;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

async fn setup() -> Option<(Arc<Db>, Store)> {
    let (Ok(url), Ok(Some(store))) = (
        std::env::var("ALSORAN_TEST_DATABASE_URL"),
        Store::from_env(),
    ) else {
        eprintln!("skipped: ALSORAN_TEST_DATABASE_URL or the ALSORAN_S3_* settings are not set");
        return None;
    };
    store.check().await.expect("the file store answers");
    let db = Db::new(url);
    db.init().await.expect("schema");
    Some((db, store))
}

/// A name no other call gets. The clock alone is not enough: on a Mac it ticks in
/// microseconds, and two calls in a row can read the same instant.
fn unique(tag: &str) -> String {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{tag}-{nanos}-{count}")
}

/// A run in its own project, called silent after one second without a sign of life. Returns the project's name and the run's id.
async fn a_run(db: &Db, tag: &str) -> (String, String) {
    let (project, run) = (unique(tag), unique("run"));
    let start = json!({"run": run, "n": 0, "t": "start", "project": project, "experiment": "exp", "silent_after": 1});
    apply_batch(db, &start.to_string()).await.unwrap();
    (project, run)
}

async fn put(
    db: &Db,
    store: &Store,
    owner: &Owner,
    path: &str,
    bytes: &'static [u8],
    by_run: bool,
) -> Result<files::FileRow, Refusal> {
    files::put(
        db,
        Some(store),
        owner,
        path,
        Some(bytes.len() as u64),
        Body::from(bytes),
        by_run,
    )
    .await
}

async fn read_back(
    db: &Db,
    store: &Store,
    owner: &Owner,
    path: &str,
) -> Result<(String, Vec<u8>), Refusal> {
    let answer = files::get(db, Some(store), owner, path).await?;
    let kind = answer.headers()["content-type"]
        .to_str()
        .unwrap()
        .to_string();
    assert!(answer.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .starts_with("sandbox"));
    Ok((
        kind,
        to_bytes(answer.into_body(), 1 << 26)
            .await
            .unwrap()
            .to_vec(),
    ))
}

#[tokio::test]
async fn a_file_is_stored_read_back_replaced_and_listed() {
    let Some((db, store)) = setup().await else {
        return;
    };
    let (_, run) = a_run(&db, "files").await;
    let owner = files::owner(&db, "r", &[&run]).await.unwrap().unwrap();

    put(&db, &store, &owner, "figures/by task.svg", b"<svg/>", true)
        .await
        .unwrap();
    assert_eq!(
        read_back(&db, &store, &owner, "figures/by task.svg")
            .await
            .unwrap(),
        ("image/svg+xml".into(), b"<svg/>".to_vec())
    );
    // The same path again replaces the file; there is still one.
    put(
        &db,
        &store,
        &owner,
        "figures/by task.svg",
        b"<svg>2</svg>",
        true,
    )
    .await
    .unwrap();
    put(
        &db,
        &store,
        &owner,
        "page.html",
        b"<script>alert(1)</script>",
        true,
    )
    .await
    .unwrap();
    assert_eq!(
        read_back(&db, &store, &owner, "figures/by task.svg")
            .await
            .unwrap()
            .1,
        b"<svg>2</svg>"
    );
    // A web page comes back as plain text: it is shown, never run.
    assert_eq!(
        read_back(&db, &store, &owner, "page.html").await.unwrap().0,
        "text/plain; charset=utf-8"
    );

    let listed = files::list(&db, &owner).await.unwrap();
    let seen: Vec<_> = listed
        .iter()
        .map(|f| (f.path.as_str(), f.bytes, f.by_run))
        .collect();
    assert_eq!(
        seen,
        [("figures/by task.svg", 12, true), ("page.html", 25, true)]
    );

    // A file is a sign of life: the run that was silent is running again.
    a_moment().await;
    assert_eq!(
        read::run_json(&db, &run, false).await.unwrap().unwrap()["status"],
        "silent"
    );
    put(&db, &store, &owner, "late.txt", b"x", true)
        .await
        .unwrap();
    assert_eq!(
        read::run_json(&db, &run, false).await.unwrap().unwrap()["status"],
        "running"
    );
    let files = view::Files {
        address: format!("r/{run}"),
        files: &files::list(&db, &owner).await.unwrap(),
        store: true,
    };
    let html = view::files_panel(&files).into_string();
    assert!(
        html.contains(&format!("/files/r/{run}/figures/by%20task.svg"))
            && html.contains("late.txt")
    );
    // Each file has a button that copies the words that put it on a page.
    assert!(
        html.contains(&format!(
            "data-copy=\"![by task](/files/r/{run}/figures/by%20task.svg)\""
        )),
        "{html}"
    );
    assert!(html.contains(&format!(
        "data-copy=\"[late.txt](/files/r/{run}/late.txt)\""
    )));
    let own = files::FileRow {
        path: "by task.png".into(),
        kind: "image/png".into(),
        ..listed[0].clone()
    };
    assert_eq!(
        view::page_words("e/brain/sweep", &own),
        "![by task](<by task.png>)"
    );
}

async fn a_moment() {
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
}

#[tokio::test]
async fn the_rules_on_files_hold() {
    let Some((db, store)) = setup().await else {
        return;
    };
    let (project, run) = a_run(&db, "rules").await;
    let of_run = files::owner(&db, "r", &[&run]).await.unwrap().unwrap();
    let of_experiment = files::owner(&db, "e", &[&project, "exp"])
        .await
        .unwrap()
        .unwrap();
    let of_project = files::owner(&db, "p", &[&project]).await.unwrap().unwrap();
    assert!(files::owner(&db, "p", &["no-such-project"])
        .await
        .unwrap()
        .is_none());
    assert!(files::owner(&db, "x", &[&run]).await.unwrap().is_none());

    let status = |refusal: Result<files::FileRow, Refusal>| match refusal {
        Err(Refusal::Rule(status, _)) => status,
        other => panic!("expected a rule, got {other:?}"),
    };
    assert_eq!(
        status(put(&db, &store, &of_run, "../up.txt", b"x", true).await),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let no_length = files::put(
        &db,
        Some(&store),
        &of_run,
        "a.txt",
        None,
        Body::from("x"),
        true,
    )
    .await;
    assert_eq!(status(no_length), StatusCode::LENGTH_REQUIRED);
    let too_long = files::put(
        &db,
        Some(&store),
        &of_run,
        "a.bin",
        Some(21 * 1024 * 1024),
        Body::empty(),
        true,
    )
    .await;
    assert_eq!(status(too_long), StatusCode::PAYLOAD_TOO_LARGE);
    let no_store = files::put(&db, None, &of_run, "a.txt", Some(1), Body::from("x"), true).await;
    assert!(matches!(no_store, Err(Refusal::Store(_))));
    assert_eq!(
        files::get(&db, Some(&store), &of_run, "nope.txt")
            .await
            .unwrap_err(),
        Refusal::Missing
    );

    // A page holds at most 100 files. Ninety-nine rows stand in for them.
    put(&db, &store, &of_project, "one.txt", b"1", false)
        .await
        .unwrap();
    let Owner::Project(id) = of_project else {
        panic!()
    };
    let fill = format!("insert into file (project, path, bytes, kind) select {id}, 'n' || n, 1, 'text/plain' from generate_series(1, 99) n");
    db.writer()
        .await
        .unwrap()
        .as_ref()
        .unwrap()
        .client
        .batch_execute(&fill)
        .await
        .unwrap();
    assert_eq!(
        status(put(&db, &store, &of_project, "one-too-many.txt", b"x", false).await),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    // Replacing one of the hundred is not one more.
    put(&db, &store, &of_project, "one.txt", b"again", false)
        .await
        .unwrap();

    // By hand it can be removed; what the run sent goes only with its run.
    put(&db, &store, &of_run, "from-the-run.txt", b"x", true)
        .await
        .unwrap();
    put(&db, &store, &of_experiment, "by-hand.png", b"x", false)
        .await
        .unwrap();
    // Nor does a file added by hand take its place under the same name.
    assert_eq!(
        status(put(&db, &store, &of_run, "from-the-run.txt", b"other", false).await),
        StatusCode::CONFLICT
    );
    assert!(matches!(
        files::remove(&db, Some(&store), &of_run, "from-the-run.txt").await,
        Err(Refusal::Rule(StatusCode::CONFLICT, _))
    ));
    files::remove(&db, Some(&store), &of_experiment, "by-hand.png")
        .await
        .unwrap();
    assert_eq!(
        files::get(&db, Some(&store), &of_experiment, "by-hand.png")
            .await
            .unwrap_err(),
        Refusal::Missing
    );
    assert_eq!(
        files::remove(&db, Some(&store), &of_experiment, "by-hand.png")
            .await
            .unwrap_err(),
        Refusal::Missing
    );
}

#[test]
fn a_store_that_is_wrongly_set_says_so() {
    let wrong = Store::new("https://garage.example", "b", "garage", "k", "s")
        .err()
        .unwrap();
    assert!(wrong.contains("must start with http://"), "{wrong}");
    assert!(Store::new("http://127.0.0.1:3900", "b", "garage", "k", "s").is_ok());
}
