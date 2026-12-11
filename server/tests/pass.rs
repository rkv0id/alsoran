//! The minute pass, against a real Postgres and a stand-in for Telegram.
//! Set ALSORAN_TEST_DATABASE_URL to run.

use alsoran_server::db::Db;
use alsoran_server::lines::apply_batch;
use alsoran_server::pass::{pass, Rules, Telegram};
use alsoran_server::read;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

async fn send(db: &Db, lines: &[Value]) {
    let body: Vec<String> = lines.iter().map(ToString::to_string).collect();
    apply_batch(db, &body.join("\n")).await.unwrap();
}

/// Something that takes messages as Telegram does, and keeps their words.
async fn stand_in() -> (Telegram, Arc<Mutex<Vec<String>>>) {
    let got = Arc::new(Mutex::new(Vec::new()));
    let keep = got.clone();
    let take = move |Json(body): Json<Value>| async move {
        assert_eq!(body["chat_id"], "42");
        assert_eq!(body["link_preview_options"]["is_disabled"], true);
        keep.lock()
            .unwrap()
            .push(body["text"].as_str().unwrap().to_string());
        Json(json!({"ok": true}))
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route("/botsecret/sendMessage", post(take));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (Telegram::new(&url, "secret", "42"), got)
}

#[tokio::test]
async fn each_thing_is_told_once_and_again_only_when_it_happens_again() {
    let Ok(url) = std::env::var("ALSORAN_TEST_DATABASE_URL") else {
        eprintln!("skipped: ALSORAN_TEST_DATABASE_URL is not set");
        return;
    };
    let db = Db::new(url);
    db.init().await.expect("schema");
    let (telegram, got) = stand_in().await;
    let project = unique("pass");
    // What this test's project was told since the last look.
    let told = || -> Vec<String> {
        let mine: Vec<String> = got
            .lock()
            .unwrap()
            .drain(..)
            .filter(|text| text.contains(&project))
            .collect();
        mine
    };
    let own = Some("http://alsoran.example/");
    let far = Rules {
        nudge_bytes: i64::MAX,
        ..Rules::default()
    };
    let rules = || Rules {
        nudge_bytes: i64::MAX,
        ..Rules::default()
    };

    // --- silence. One run says nothing for its one second; one has turned beats off.
    let (quiet_run, no_beats) = (unique("run"), unique("run"));
    send(&db, &[
        json!({"run": quiet_run, "n": 0, "t": "start", "project": project, "experiment": "sweep", "variant": "lookahead 4", "repeat": {"seed": 7}, "silent_after": 1}),
        json!({"run": no_beats, "n": 0, "t": "start", "project": project, "experiment": "sweep", "variant": "slow", "silent_after": 1, "beats": false}),
    ])
    .await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let status = |id: String| {
        let db = db.clone();
        async move { read::run_json(&db, &id, false).await.unwrap().unwrap()["status"].clone() }
    };
    assert_eq!(status(quiet_run.clone()).await, "silent");
    // With beats off a run is given a day, not its own second.
    assert_eq!(status(no_beats.clone()).await, "running");

    // Without Telegram nothing is told and nothing is marked as told.
    assert_eq!(pass(&db, None, None, own, &far).await.unwrap().silent, 0);
    // With Telegram away the pass fails and marks nothing, so the message is not lost.
    let away = Telegram::new("http://127.0.0.1:1", "secret", "42");
    let failed = pass(&db, None, Some(&away), own, &far)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        failed.contains("Telegram") && !failed.contains("secret"),
        "{failed}"
    );

    pass(&db, None, Some(&telegram), own, &rules())
        .await
        .unwrap();
    let first = told();
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(
        first[0].starts_with(&format!(
            "Silent: a run of {project}/sweep\nlookahead 4 · seed 7, last heard "
        )),
        "{first:?}"
    );
    assert!(
        first[0].ends_with(&format!("ago\nhttp://alsoran.example/p/{project}/sweep")),
        "{first:?}"
    );
    pass(&db, None, Some(&telegram), own, &rules())
        .await
        .unwrap();
    assert!(told().is_empty());
    // It speaks, goes silent again, and that is news again.
    send(&db, &[json!({"run": quiet_run, "n": 1, "t": "beat"})]).await;
    assert_eq!(status(quiet_run.clone()).await, "running");
    tokio::time::sleep(Duration::from_millis(1200)).await;
    pass(&db, None, Some(&telegram), own, &rules())
        .await
        .unwrap();
    assert_eq!(told().len(), 1);
    // A silence older than the news window is not told at all.
    send(&db, &[json!({"run": quiet_run, "n": 2, "t": "beat"})]).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let stale = Rules {
        news_seconds: 0.0,
        nudge_bytes: i64::MAX,
        ..Rules::default()
    };
    pass(&db, None, Some(&telegram), own, &stale).await.unwrap();
    assert!(told().is_empty());

    // --- an experiment goes quiet: its runs have ended and none is running.
    let runs: Vec<String> = (0..3).map(|_| unique("run")).collect();
    for (i, run) in runs.iter().enumerate() {
        let end = if i == 2 {
            json!({"run": run, "n": 1, "t": "end", "status": "failed", "reason": "boom"})
        } else {
            json!({"run": run, "n": 1, "t": "end", "status": "finished"})
        };
        send(&db, &[json!({"run": run, "n": 0, "t": "start", "project": project, "experiment": "done", "variant": format!("v{i}")}), end]).await;
    }
    let now = || Rules {
        quiet_seconds: 0.0,
        nudge_bytes: i64::MAX,
        ..Rules::default()
    };
    // Ten minutes have not passed: nothing yet.
    pass(&db, None, Some(&telegram), own, &rules())
        .await
        .unwrap();
    assert!(told().iter().all(|text| !text.starts_with("Quiet")));
    pass(&db, None, Some(&telegram), own, &now()).await.unwrap();
    let quiet: Vec<String> = told()
        .into_iter()
        .filter(|text| text.starts_with("Quiet"))
        .collect();
    assert_eq!(
        quiet,
        [format!(
            "Quiet: {project}/done\n2 finished, 1 failed\nhttp://alsoran.example/p/{project}/done"
        )]
    );
    pass(&db, None, Some(&telegram), own, &now()).await.unwrap();
    assert!(told().iter().all(|text| !text.starts_with("Quiet")));
    // One more run: nothing while it runs, one summary once it has ended.
    let more = unique("run");
    send(&db, &[json!({"run": more, "n": 0, "t": "start", "project": project, "experiment": "done", "variant": "v3"})]).await;
    pass(&db, None, Some(&telegram), own, &now()).await.unwrap();
    assert!(told().iter().all(|text| !text.contains("/done")));
    send(
        &db,
        &[json!({"run": more, "n": 1, "t": "end", "status": "finished"})],
    )
    .await;
    pass(&db, None, Some(&telegram), own, &now()).await.unwrap();
    assert!(told()
        .iter()
        .any(|text| text.starts_with(&format!("Quiet: {project}/done\n3 finished, 1 failed"))));

    // --- the nudge: once when the line is crossed, again only after going back under it.
    let over = || Rules {
        nudge_bytes: 0,
        ..Rules::default()
    };
    pass(&db, None, Some(&telegram), own, &rules())
        .await
        .unwrap(); // under the line: the mark is cleared
    got.lock().unwrap().clear();
    assert!(
        pass(&db, None, Some(&telegram), own, &over())
            .await
            .unwrap()
            .nudged
    );
    let nudges: Vec<String> = got
        .lock()
        .unwrap()
        .drain(..)
        .filter(|text| text.starts_with("Storage passed"))
        .collect();
    assert_eq!(nudges.len(), 1);
    assert!(
        nudges[0].ends_with("http://alsoran.example/storage"),
        "{nudges:?}"
    );
    assert!(
        !pass(&db, None, Some(&telegram), own, &over())
            .await
            .unwrap()
            .nudged
    );
    assert!(
        !pass(&db, None, Some(&telegram), own, &rules())
            .await
            .unwrap()
            .nudged
    );
    assert!(
        pass(&db, None, Some(&telegram), own, &over())
            .await
            .unwrap()
            .nudged
    );
    pass(&db, None, Some(&telegram), own, &rules())
        .await
        .unwrap();
}
