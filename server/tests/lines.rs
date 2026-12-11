//! Runs against a real Postgres. Set ALSORAN_TEST_DATABASE_URL to run these tests.

use alsoran_server::db::Db;
use alsoran_server::lines::apply_batch;
use alsoran_server::read::run_json;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

async fn db() -> Option<Arc<Db>> {
    let Ok(url) = std::env::var("ALSORAN_TEST_DATABASE_URL") else {
        eprintln!("skipped: ALSORAN_TEST_DATABASE_URL is not set");
        return None;
    };
    let db = Db::new(url);
    db.init().await.expect("schema");
    Some(db)
}

fn run_id(tag: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    // The clock alone is not enough: on a Mac it ticks in microseconds.
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("test-{tag}-{nanos}-{count}")
}

fn start(run: &str, n: i64) -> String {
    json!({"run": run, "n": n, "t": "start", "project": "tests", "experiment": "lines",
           "variant": "lookahead-4", "repeat": {"seed": 7}, "config": {"lookahead": 4},
           "started": 1765400000.0, "note": "first note"})
    .to_string()
}

fn point(run: &str, n: i64, x: f64, y: f64) -> String {
    json!({"run": run, "n": n, "t": "point", "key": "loss", "x": x, "y": y}).to_string()
}

async fn read(db: &Db, run: &str) -> Value {
    run_json(db, run, true).await.unwrap().expect("run exists")
}

#[tokio::test]
async fn a_run_goes_in_and_comes_back() {
    let Some(db) = db().await else { return };
    let run = run_id("roundtrip");
    let batch = [
        start(&run, 0),
        point(&run, 1, 100.0, 0.92),
        point(&run, 2, 200.0, 0.61),
        json!({"run": run, "n": 3, "t": "number", "key": "mistakes", "value": 207.0}).to_string(),
        json!({"run": run, "n": 4, "t": "end", "status": "finished"}).to_string(),
    ]
    .join("\n");
    let next = apply_batch(&db, &batch).await.unwrap();
    assert_eq!(next.next[&run], 5);

    let got = read(&db, &run).await;
    assert_eq!(got["status"], "finished");
    assert_eq!(got["project"], "tests");
    assert_eq!(got["variant"], "lookahead-4");
    assert_eq!(got["repeat"]["seed"], 7);
    assert_eq!(got["started"], 1765400000.0);
    assert_eq!(got["numbers"]["mistakes"], 207.0);
    assert_eq!(got["curves"]["loss"]["points"], 2);
    assert_eq!(got["curves"]["loss"]["last"], 0.61);
    assert_eq!(got["curves"]["loss"]["max"], 0.92);
    assert_eq!(got["curves"]["loss"]["xs"], json!([100.0, 200.0]));
    assert!(got["config_hash"].is_string());
}

#[tokio::test]
async fn sending_twice_changes_nothing() {
    let Some(db) = db().await else { return };
    let run = run_id("twice");
    let batch = [
        start(&run, 0),
        point(&run, 1, 1.0, 5.0),
        point(&run, 2, 2.0, 4.0),
    ]
    .join("\n");
    let first = apply_batch(&db, &batch).await.unwrap();
    let before = read(&db, &run).await;
    let second = apply_batch(&db, &batch).await.unwrap();
    let after = read(&db, &run).await;
    assert_eq!(first, second);
    assert_eq!(before["curves"], after["curves"]);
    assert_eq!(after["curves"]["loss"]["points"], 2);
}

#[tokio::test]
async fn a_gap_stops_the_run_and_says_what_is_expected() {
    let Some(db) = db().await else { return };
    let run = run_id("gap");
    let batch = [
        start(&run, 0),
        point(&run, 1, 1.0, 5.0),
        point(&run, 3, 3.0, 3.0),
    ]
    .join("\n");
    let next = apply_batch(&db, &batch).await.unwrap();
    assert_eq!(next.next[&run], 2);
    assert_eq!(read(&db, &run).await["curves"]["loss"]["points"], 1);

    let rest = [point(&run, 2, 2.0, 4.0), point(&run, 3, 3.0, 3.0)].join("\n");
    assert_eq!(apply_batch(&db, &rest).await.unwrap().next[&run], 4);
    assert_eq!(read(&db, &run).await["curves"]["loss"]["points"], 3);
}

#[tokio::test]
async fn nothing_applies_before_a_start() {
    let Some(db) = db().await else { return };
    let run = run_id("nostart");
    let next = apply_batch(&db, &point(&run, 0, 1.0, 1.0)).await.unwrap();
    assert_eq!(next.next[&run], 0);
    assert!(run_json(&db, &run, false).await.unwrap().is_none());
}

#[tokio::test]
async fn a_long_curve_is_thinned_but_its_extremes_are_exact() {
    let Some(db) = db().await else { return };
    let run = run_id("thin");
    let xs: Vec<f64> = (0..6000).map(f64::from).collect();
    let ys: Vec<f64> = xs.iter().map(|x| (x - 4321.0).abs()).collect();
    let batch = [
        start(&run, 0),
        json!({"run": run, "n": 1, "t": "point", "key": "loss", "xs": xs, "ys": ys}).to_string(),
    ]
    .join("\n");
    apply_batch(&db, &batch).await.unwrap();
    let got = read(&db, &run).await;
    let curve = &got["curves"]["loss"];
    assert_eq!(curve["points"], 3000);
    assert_eq!(curve["min"], 0.0); // at x = 4321, which thinning dropped
    assert_eq!(curve["max"], 4321.0);
    assert_eq!(curve["last"], 1678.0);
    assert_eq!(curve["xs"][1], 2.0);

    // After thinning, only every second new point is kept.
    let more = [point(&run, 2, 6000.0, 1.0), point(&run, 3, 6001.0, 2.0)].join("\n");
    apply_batch(&db, &more).await.unwrap();
    let got = read(&db, &run).await;
    assert_eq!(got["curves"]["loss"]["points"], 3001);
    assert_eq!(got["curves"]["loss"]["last"], 2.0);
}

#[tokio::test]
async fn text_from_a_run_only_fills_an_empty_field() {
    let Some(db) = db().await else { return };
    let run = run_id("note");
    let batch = [
        start(&run, 0),
        json!({"run": run, "n": 1, "t": "note", "text": "second note"}).to_string(),
    ]
    .join("\n");
    apply_batch(&db, &batch).await.unwrap();
    assert_eq!(read(&db, &run).await["note"], "first note");
}

#[tokio::test]
async fn too_many_numbers_are_refused_and_counted() {
    let Some(db) = db().await else { return };
    let run = run_id("limit");
    let mut lines = vec![start(&run, 0)];
    for i in 0..501 {
        lines.push(
            json!({"run": run, "n": i + 1, "t": "number", "key": format!("k{i}"), "value": 1.0})
                .to_string(),
        );
    }
    lines.push(json!({"run": run, "n": 502, "t": "nonsense"}).to_string());
    let next = apply_batch(&db, &lines.join("\n")).await.unwrap();
    assert_eq!(next.next[&run], 503);
    let got = read(&db, &run).await;
    assert_eq!(got["numbers"].as_object().unwrap().len(), 500);
    assert_eq!(got["refused"], 2);
}

#[tokio::test]
async fn a_failed_run_keeps_its_reason_and_can_resume() {
    let Some(db) = db().await else { return };
    let run = run_id("resume");
    let batch = [
        start(&run, 0),
        json!({"run": run, "n": 1, "t": "end", "status": "failed", "reason": "out of memory"})
            .to_string(),
    ]
    .join("\n");
    apply_batch(&db, &batch).await.unwrap();
    let got = read(&db, &run).await;
    assert_eq!(got["status"], "failed");
    assert_eq!(got["reason"], "out of memory");

    apply_batch(&db, &start(&run, 2)).await.unwrap();
    let got = read(&db, &run).await;
    assert_eq!(got["status"], "running");
    assert_eq!(got["ended"], Value::Null);
    assert_eq!(got["variant"], "lookahead-4");
}

#[tokio::test]
async fn bad_input_never_blocks_a_batch() {
    let Some(db) = db().await else { return };
    let run = run_id("bad");
    let batch = [
        "not json at all".to_string(),
        json!({"run": run, "n": 0, "t": "start", "project": "te sts", "experiment": "lines",
               "started": 1e18, "host": "a\u{0}b", "config": {"k": "x\u{0}y"}})
        .to_string(),
        json!({"run": run, "n": 1, "t": "point", "key": "loss", "x": 1.0, "y": null}).to_string(),
        json!({"run": run, "n": 2, "t": "note", "text": "a\u{0}b"}).to_string(),
    ]
    .join("\n");
    let answer = apply_batch(&db, &batch).await.unwrap();
    assert_eq!(answer.unreadable, 1);
    assert_eq!(answer.next[&run], 3);
    let got = read(&db, &run).await;
    assert_eq!(got["project"], "te-sts");
    assert_eq!(got["host"], "ab");
    assert_eq!(got["note"], "ab");
    assert_eq!(got["config"], Value::Null);
    assert_eq!(got["refused"], 2); // the config and the empty point
    assert!(got["started"].as_f64().unwrap() < 4_102_444_800.0);
}
