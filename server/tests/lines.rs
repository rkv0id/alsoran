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

/// The run with its points, as `/r/<id>.json?points=1` gives it.
async fn read(db: &Db, run: &str) -> Value {
    let said = run_json(db, run).await.unwrap().expect("run exists");
    let points = alsoran_server::read::points(db, run).await.unwrap();
    serde_json::from_str(&alsoran_server::read::whole(&said, &points).unwrap()).unwrap()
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
    assert!(run_json(&db, &run).await.unwrap().is_none());
}

fn floats(curve: &Value, field: &str) -> Vec<f64> {
    curve[field]
        .as_array()
        .unwrap_or_else(|| panic!("no {field}"))
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}

fn counts(curve: &Value) -> Vec<f64> {
    floats(curve, "counts")
}

#[tokio::test]
async fn a_long_curve_keeps_each_stretch_s_mean_lowest_and_highest() {
    let Some(db) = db().await else { return };
    let run = run_id("thin");
    // A V with its point at x = 4321, and one spike nothing else comes near.
    let xs: Vec<f64> = (0..6000).map(f64::from).collect();
    let mut ys: Vec<f64> = xs.iter().map(|x| (x - 4321.0).abs()).collect();
    ys[5001] = 90_000.0;
    let sent: f64 = ys.iter().sum();
    let batch = [
        start(&run, 0),
        json!({"run": run, "n": 1, "t": "point", "key": "loss", "xs": xs, "ys": ys}).to_string(),
    ]
    .join("\n");
    apply_batch(&db, &batch).await.unwrap();
    let got = read(&db, &run).await;
    let curve = &got["curves"]["loss"];
    // The first 2,048 points one by one, the next 2,048 two by two, the rest four by four.
    assert_eq!(
        (curve["points"].clone(), curve["sent"].clone()),
        (json!(2048 + 1024 + 476), json!(6000))
    );
    assert_eq!(
        (curve["min"].clone(), curve["max"].clone()),
        (json!(0.0), json!(90_000.0))
    );
    assert_eq!(curve["last"], 1678.0);
    let (xs, ys) = (floats(curve, "xs"), floats(curve, "ys"));
    let (lo, hi, n) = (floats(curve, "lo"), floats(curve, "hi"), counts(curve));
    assert!([ys.len(), lo.len(), hi.len(), n.len()]
        .iter()
        .all(|len| *len == xs.len()));
    assert_eq!(
        (n[0], n[2047], n[2048], n[3071], n[3072]),
        (1.0, 1.0, 2.0, 2.0, 4.0)
    );
    // A point kept by itself is its own lowest and highest.
    assert_eq!((xs[7], ys[7], lo[7], hi[7]), (7.0, 4314.0, 4314.0, 4314.0));
    // The first stretch of four is the points at x = 4096 to 4099.
    assert_eq!(
        (xs[3072], ys[3072], lo[3072], hi[3072]),
        (4097.5, 223.5, 222.0, 225.0)
    );
    // Neither the spike nor the lowest point is lost, and each sits in its own stretch.
    assert_eq!(hi[3072 + 226], 90_000.0);
    assert_eq!(lo[3072 + 56], 0.0);
    assert_eq!(hi.iter().filter(|v| **v > 5000.0).count(), 1);
    // The means are means: weighed by their points, they give back everything sent.
    let kept: f64 = ys.iter().zip(&n).map(|(y, n)| y * n).sum();
    assert!((kept - sent).abs() < 1e-6 * sent, "{kept} {sent}");

    // Points that do not fill a stretch yet still close the curve.
    let more = [point(&run, 2, 6000.0, 1.0), point(&run, 3, 6001.0, 2.0)].join("\n");
    apply_batch(&db, &more).await.unwrap();
    let got = read(&db, &run).await;
    let curve = &got["curves"]["loss"];
    assert_eq!(
        (curve["points"].clone(), curve["last"].clone()),
        (json!(3549), json!(2.0))
    );
    assert_eq!(
        (
            end_of(curve, "xs"),
            end_of(curve, "ys"),
            end_of(curve, "lo"),
            end_of(curve, "hi"),
            end_of(curve, "counts")
        ),
        (6000.5, 1.5, 1.0, 2.0, 2.0)
    );
    // Two more fill it: it is kept, and nothing waits.
    let more = [point(&run, 4, 6002.0, 3.0), point(&run, 5, 6003.0, -6.0)].join("\n");
    apply_batch(&db, &more).await.unwrap();
    let got = read(&db, &run).await;
    let curve = &got["curves"]["loss"];
    assert_eq!(curve["points"], 3549);
    assert_eq!(
        (
            end_of(curve, "ys"),
            end_of(curve, "lo"),
            end_of(curve, "hi"),
            end_of(curve, "counts")
        ),
        (0.0, -6.0, 3.0, 4.0)
    );
    assert_eq!(curve["min"], -6.0);
}

fn end_of(curve: &Value, field: &str) -> f64 {
    *floats(curve, field).last().unwrap()
}

#[tokio::test]
async fn a_curve_grows_by_as_much_each_time_it_doubles_and_a_short_one_is_kept_whole() {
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
    let (xs, ys, lo, hi, n) = (
        floats(curve, "xs"),
        floats(curve, "ys"),
        floats(curve, "lo"),
        floats(curve, "hi"),
        counts(curve),
    );
    // 2,048 points whole, then 1,024 stretches for each doubling, and what is left of the last.
    assert_eq!(xs.len(), 2048 + 4 * 1024 + (40_000 - 32_768) / 32);
    assert!(xs.windows(2).all(|w| w[0] < w[1]), "stretches are in order");
    assert!((0..xs.len()).all(|i| lo[i] <= ys[i] && ys[i] <= hi[i]));
    assert!(n.windows(2).all(|w| w[1] == w[0] || w[1] == 2.0 * w[0]));
    assert_eq!(
        (n[0], *n.last().unwrap(), n.iter().sum::<f64>()),
        (1.0, 32.0, 40_000.0)
    );
    let kept: f64 = ys.iter().zip(&n).map(|(y, n)| y * n).sum();
    assert!((kept - sent).abs() < 1e-6 * sent.abs(), "{kept} {sent}");

    // A short curve: every point as sent, no range and no counts.
    let few = &got["curves"]["few"];
    assert_eq!(few["ys"], json!([5.0, 6.0, 7.0]));
    assert!(few.get("lo").is_none() && few.get("counts").is_none());
}

#[tokio::test]
async fn a_curve_thinned_before_0_2_goes_on() {
    let Some(db) = db().await else { return };
    let run = run_id("old");
    let batch = [
        start(&run, 0),
        json!({"run": run, "n": 1, "t": "point", "key": "loss", "xs": [0, 2, 4], "ys": [9, 7, 5]})
            .to_string(),
    ]
    .join("\n");
    apply_batch(&db, &batch).await.unwrap();
    // As 0.1 left it: every second point kept, and a chunk that says nothing of its own.
    let guard = db.writer().await.unwrap();
    let client = &guard.as_ref().unwrap().client;
    client
        .execute(
            "update curve set stride = 2, seen = 6 where run = $1",
            &[&run],
        )
        .await
        .unwrap();
    client
        .execute("update chunk set every = null where run = $1", &[&run])
        .await
        .unwrap();
    drop(guard);
    let got = read(&db, &run).await;
    assert_eq!(floats(&got["curves"]["loss"], "lo"), [9.0, 7.0, 5.0]);
    assert_eq!(counts(&got["curves"]["loss"]), [2.0, 2.0, 2.0]);

    let more = [point(&run, 2, 6.0, 4.0), point(&run, 3, 7.0, 2.0)].join("\n");
    apply_batch(&db, &more).await.unwrap();
    let got = read(&db, &run).await;
    let curve = &got["curves"]["loss"];
    assert_eq!(floats(curve, "xs"), [0.0, 2.0, 4.0, 6.5]);
    assert_eq!(floats(curve, "ys"), [9.0, 7.0, 5.0, 3.0]);
    assert_eq!(floats(curve, "lo"), [9.0, 7.0, 5.0, 2.0]);
    assert_eq!(floats(curve, "hi"), [9.0, 7.0, 5.0, 4.0]);
    assert_eq!(counts(curve), [2.0, 2.0, 2.0, 2.0]);
    assert!(curve.get("ts").is_none());
}

#[tokio::test]
async fn a_point_keeps_its_time_and_one_without_ends_the_time_axis() {
    let Some(db) = db().await else { return };
    let run = run_id("time");
    let timed = |n: i64, x: f64, y: f64, at: f64| {
        json!({"run": run, "n": n, "t": "point", "key": "loss", "x": x, "y": y, "at": at})
            .to_string()
    };
    let batch = [
        start(&run, 0),
        timed(1, 0.0, 9.0, 0.5),
        timed(2, 1.0, 8.0, 1.25),
        json!({"run": run, "n": 3, "t": "point", "key": "loss", "xs": [2, 3], "ys": [7, 6], "ats": [2.5, 4.0]}).to_string(),
        json!({"run": run, "n": 4, "t": "point", "key": "bare", "x": 0, "y": 1}).to_string(),
    ]
    .join("\n");
    apply_batch(&db, &batch).await.unwrap();
    let got = read(&db, &run).await;
    assert_eq!(floats(&got["curves"]["loss"], "ts"), [0.5, 1.25, 2.5, 4.0]);
    assert!(got["curves"]["bare"].get("ts").is_none());

    // A time that cannot be one counts as none, and the curve stops having a time axis.
    apply_batch(&db, &timed(5, 4.0, 5.0, -3.0)).await.unwrap();
    let got = read(&db, &run).await;
    assert_eq!(
        floats(&got["curves"]["loss"], "ys"),
        [9.0, 8.0, 7.0, 6.0, 5.0]
    );
    assert!(got["curves"]["loss"].get("ts").is_none());
}

#[tokio::test]
async fn a_long_curve_keeps_the_mean_time_of_each_stretch() {
    let Some(db) = db().await else { return };
    let run = run_id("times");
    let xs: Vec<f64> = (0..2052).map(f64::from).collect();
    let ats: Vec<f64> = xs.iter().map(|x| x / 4.0).collect();
    let batch = [
        start(&run, 0),
        json!({"run": run, "n": 1, "t": "point", "key": "loss", "xs": xs, "ys": xs, "ats": ats})
            .to_string(),
    ]
    .join("\n");
    apply_batch(&db, &batch).await.unwrap();
    let got = read(&db, &run).await;
    let ts = floats(&got["curves"]["loss"], "ts");
    // 2,048 points by themselves, then two stretches of two: x = 2048 and 2049, 2050 and 2051.
    assert_eq!(ts.len(), 2050);
    assert_eq!((ts[2047], ts[2048], ts[2049]), (511.75, 512.125, 512.625));
}

#[tokio::test]
async fn a_metric_can_name_its_chart() {
    let Some(db) = db().await else { return };
    let run = run_id("chart");
    let batch = [
        start(&run, 0),
        json!({"run": run, "n": 1, "t": "metric", "key": "loss/val", "chart": "loss"}).to_string(),
        json!({"run": run, "n": 2, "t": "metric", "key": "loss/val", "unit": "nats"}).to_string(),
    ]
    .join("\n");
    apply_batch(&db, &batch).await.unwrap();
    let guard = db.reader().await.unwrap();
    let row = guard
        .as_ref()
        .unwrap()
        .client
        .query_one(
            "select m.chart, m.unit from metric m join run r on r.experiment = m.experiment \
             where r.id = $1 and m.key = 'loss/val'",
            &[&run],
        )
        .await
        .unwrap();
    // A later line that says nothing of the chart leaves it.
    assert_eq!(
        (
            row.get::<_, Option<String>>(0),
            row.get::<_, Option<String>>(1)
        ),
        (Some("loss".into()), Some("nats".into()))
    );
}

#[tokio::test]
async fn a_distribution_is_kept_and_a_long_one_joins_its_snapshots() {
    let Some(db) = db().await else { return };
    let run = run_id("dist");
    let mut lines = vec![start(&run, 0)];
    // 300 snapshots of four bins. Each is a little wider than the one before.
    for i in 0..300_i64 {
        let wide = 1.0 + i as f64 / 100.0;
        lines.push(
            json!({"run": run, "n": i + 1, "t": "hist", "key": "weights", "x": i * 10, "at": i,
                   "lo": -wide, "hi": wide, "mean": 0.25, "bins": [1, 2, 3, 4]})
            .to_string(),
        );
    }
    // One that cannot be read as a distribution, and one sent with more bins than are kept.
    lines.push(
        json!({"run": run, "n": 301, "t": "hist", "key": "weights", "lo": 2, "hi": 1, "bins": [1]})
            .to_string(),
    );
    lines.push(json!({"run": run, "n": 302, "t": "hist", "key": "fine", "lo": 0, "hi": 1, "bins": vec![1; 128]}).to_string());
    for batch in lines.chunks(40) {
        apply_batch(&db, &batch.join("\n")).await.unwrap();
    }
    let got = read(&db, &run).await;
    assert_eq!(got["refused"], 1);
    let dist = &got["dists"]["weights"];
    // The first 256 are kept one by one, the 44 after them two by two.
    assert_eq!(
        (dist["snapshots"].clone(), dist["sent"].clone()),
        (json!(256 + 22), json!(300))
    );
    let every = floats(dist, "every");
    assert_eq!(
        (every[0], every[255], every[256], every[277]),
        (1.0, 1.0, 2.0, 2.0)
    );
    let bins = dist["bins"].as_array().unwrap();
    let sum = |i: usize| -> f64 {
        bins[i]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_f64().unwrap())
            .sum()
    };
    assert_eq!(bins[3], json!([1.0, 2.0, 3.0, 4.0]));
    // Snapshots 256 and 257 joined: their middle, their widest range, both their counts.
    assert_eq!(
        (
            floats(dist, "xs")[256],
            floats(dist, "ts")[256],
            floats(dist, "count")[256]
        ),
        (2565.0, 256.5, 20.0)
    );
    assert_eq!(
        (floats(dist, "lo")[256], floats(dist, "hi")[256]),
        (-3.57, 3.57)
    );
    assert_eq!(bins[256].as_array().unwrap().len(), 64);
    assert!((sum(256) - 20.0).abs() < 1e-4, "{}", sum(256));
    assert!((floats(dist, "mean")[256] - 0.25).abs() < 1e-9);

    let fine = &got["dists"]["fine"];
    assert_eq!(fine["bins"][0].as_array().unwrap().len(), 64);
    assert_eq!(fine["bins"][0][0], 2.0);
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
