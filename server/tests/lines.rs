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

fn floats(curve: &Value, field: &str) -> Vec<f64> {
    curve[field]
        .as_array()
        .unwrap_or_else(|| panic!("no {field}"))
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}

#[tokio::test]
async fn a_long_curve_keeps_each_stretch_s_mean_lowest_and_highest() {
    let Some(db) = db().await else { return };
    let run = run_id("thin");
    // A V with its point at x = 4321, and one spike nothing else comes near.
    let xs: Vec<f64> = (0..6000).map(f64::from).collect();
    let mut ys: Vec<f64> = xs.iter().map(|x| (x - 4321.0).abs()).collect();
    ys[1001] = 90_000.0;
    let sent_mean = ys.iter().sum::<f64>() / ys.len() as f64;
    let batch = [
        start(&run, 0),
        json!({"run": run, "n": 1, "t": "point", "key": "loss", "xs": xs, "ys": ys}).to_string(),
    ]
    .join("\n");
    apply_batch(&db, &batch).await.unwrap();
    let got = read(&db, &run).await;
    let curve = &got["curves"]["loss"];
    // 6,000 points joined two by two, twice: 1,500 stretches of 4.
    assert_eq!(
        (curve["points"].clone(), curve["every"].clone()),
        (json!(1500), json!(4))
    );
    assert_eq!(
        (curve["min"].clone(), curve["max"].clone()),
        (json!(0.0), json!(90_000.0))
    );
    assert_eq!(curve["last"], 1678.0);
    let (xs, ys) = (floats(curve, "xs"), floats(curve, "ys"));
    let (lo, hi) = (floats(curve, "lo"), floats(curve, "hi"));
    assert!(xs.len() == 1500 && ys.len() == 1500 && lo.len() == 1500 && hi.len() == 1500);
    // The first stretch is the points at x = 0, 1, 2 and 3.
    assert_eq!((xs[0], ys[0], lo[0], hi[0]), (1.5, 4319.5, 4318.0, 4321.0));
    // Neither the spike nor the lowest point is lost, and each sits in its own stretch.
    assert_eq!(hi[250], 90_000.0);
    assert_eq!(lo[1080], 0.0);
    assert_eq!(hi.iter().filter(|v| **v > 5000.0).count(), 1);
    // The means are means: together they give the mean of everything sent.
    let kept_mean = ys.iter().sum::<f64>() / ys.len() as f64;
    assert!(
        (kept_mean - sent_mean).abs() < 1e-6,
        "{kept_mean} {sent_mean}"
    );

    // Points that do not fill a stretch yet still close the curve.
    let more = [point(&run, 2, 6000.0, 1.0), point(&run, 3, 6001.0, 2.0)].join("\n");
    apply_batch(&db, &more).await.unwrap();
    let got = read(&db, &run).await;
    let curve = &got["curves"]["loss"];
    assert_eq!(
        (curve["points"].clone(), curve["last"].clone()),
        (json!(1501), json!(2.0))
    );
    let end = |field: &str| *floats(curve, field).last().unwrap();
    assert_eq!(
        (end("xs"), end("ys"), end("lo"), end("hi")),
        (6000.5, 1.5, 1.0, 2.0)
    );
    // Two more fill it: it is kept, and nothing waits.
    let more = [point(&run, 4, 6002.0, 3.0), point(&run, 5, 6003.0, -6.0)].join("\n");
    apply_batch(&db, &more).await.unwrap();
    let got = read(&db, &run).await;
    let curve = &got["curves"]["loss"];
    assert_eq!(curve["points"], 1501);
    assert_eq!(
        (
            end_of(curve, "ys"),
            end_of(curve, "lo"),
            end_of(curve, "hi")
        ),
        (0.0, -6.0, 3.0)
    );
    assert_eq!(curve["min"], -6.0);
}

fn end_of(curve: &Value, field: &str) -> f64 {
    *floats(curve, field).last().unwrap()
}

#[tokio::test]
async fn a_curve_grows_for_ever_inside_its_limit_and_a_short_one_is_kept_whole() {
    let Some(db) = db().await else { return };
    let run = run_id("grow");
    let mut lines = vec![start(&run, 0)];
    // 40,000 points in batches of 700, so stretches fill across batches.
    let mut sent = 0.0;
    for (n, from) in (0..40_000).step_by(700).enumerate() {
        let xs: Vec<f64> = (from..(from + 700).min(40_000)).map(f64::from).collect();
        let ys: Vec<f64> = xs.iter().map(|x| (x / 50.0).sin() + x / 10_000.0).collect();
        sent += ys.iter().sum::<f64>();
        lines.push(
            json!({"run": run, "n": n + 1, "t": "point", "key": "loss", "xs": xs, "ys": ys})
                .to_string(),
        );
    }
    lines.push(json!({"run": run, "n": lines.len(), "t": "point", "key": "few", "xs": [0, 1, 2], "ys": [5, 6, 7]}).to_string());
    for batch in lines.chunks(9) {
        apply_batch(&db, &batch.join("\n")).await.unwrap();
    }
    let got = read(&db, &run).await;
    let curve = &got["curves"]["loss"];
    let (xs, ys, lo, hi) = (
        floats(curve, "xs"),
        floats(curve, "ys"),
        floats(curve, "lo"),
        floats(curve, "hi"),
    );
    let every = curve["every"].as_f64().unwrap();
    assert!((1250..=2500).contains(&xs.len()), "{} stretches", xs.len());
    assert!(xs.windows(2).all(|w| w[0] < w[1]), "stretches are in order");
    assert!((0..xs.len()).all(|i| lo[i] <= ys[i] && ys[i] <= hi[i]));
    // Every full stretch stands for the same number of points, the last for what is left.
    let full = (xs.len() - 1) as f64 * every;
    let left = 40_000.0 - full;
    assert!(left > 0.0 && left <= every, "{left} of {every}");
    let kept = ys[..ys.len() - 1].iter().sum::<f64>() * every + ys[ys.len() - 1] * left;
    assert!((kept - sent).abs() < 1e-6 * sent.abs(), "{kept} {sent}");

    // A short curve: every point as sent, and no range.
    let few = &got["curves"]["few"];
    assert_eq!(
        (few["every"].clone(), few["ys"].clone()),
        (json!(1), json!([5.0, 6.0, 7.0]))
    );
    assert!(few.get("lo").is_none());
}

#[tokio::test]
async fn a_curve_thinned_the_old_way_goes_on() {
    let Some(db) = db().await else { return };
    let run = run_id("old");
    let batch = [
        start(&run, 0),
        json!({"run": run, "n": 1, "t": "point", "key": "loss", "xs": [0, 2, 4], "ys": [9, 7, 5]})
            .to_string(),
    ]
    .join("\n");
    apply_batch(&db, &batch).await.unwrap();
    // As an older version left it: every second point kept, no range stored.
    let guard = db.writer().await.unwrap();
    guard
        .as_ref()
        .unwrap()
        .client
        .execute(
            "update curve set stride = 2, seen = 6 where run = $1",
            &[&run],
        )
        .await
        .unwrap();
    drop(guard);
    let got = read(&db, &run).await;
    assert_eq!(floats(&got["curves"]["loss"], "lo"), [9.0, 7.0, 5.0]);

    let more = [point(&run, 2, 6.0, 4.0), point(&run, 3, 7.0, 2.0)].join("\n");
    apply_batch(&db, &more).await.unwrap();
    let got = read(&db, &run).await;
    let curve = &got["curves"]["loss"];
    assert_eq!(floats(curve, "xs"), [0.0, 2.0, 4.0, 6.5]);
    assert_eq!(floats(curve, "ys"), [9.0, 7.0, 5.0, 3.0]);
    assert_eq!(floats(curve, "lo"), [9.0, 7.0, 5.0, 2.0]);
    assert_eq!(floats(curve, "hi"), [9.0, 7.0, 5.0, 4.0]);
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
