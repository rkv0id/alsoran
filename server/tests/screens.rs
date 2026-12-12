//! What the screens work out, against a real Postgres. Set ALSORAN_TEST_DATABASE_URL to run.

use alsoran_server::chart::View;
use alsoran_server::db::Db;
use alsoran_server::lines::apply_batch;
use alsoran_server::model::{self, Ask};
use alsoran_server::{compare, read, search, view};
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

/// Sends one run. `more` holds lines after the start, without run and number.
async fn send(db: &Db, project: &str, start: Value, more: Vec<Value>) -> String {
    let run = unique("run");
    let mut lines = vec![start];
    lines.extend(more);
    let text: Vec<String> = lines
        .into_iter()
        .enumerate()
        .map(|(n, mut line)| {
            let fields = line.as_object_mut().unwrap();
            fields.insert("run".into(), json!(run));
            fields.insert("n".into(), json!(n));
            if n == 0 {
                fields.insert("t".into(), json!("start"));
                fields.insert("project".into(), json!(project));
                fields.entry("experiment").or_insert(json!("exp"));
            }
            line.to_string()
        })
        .collect();
    let answer = apply_batch(db, &text.join("\n")).await.unwrap();
    assert_eq!(answer.next[&run], text.len() as i64);
    run
}

fn finished(score: f64, at: f64) -> Vec<Value> {
    vec![
        json!({"t": "number", "key": "score", "value": score}),
        json!({"t": "end", "status": "finished", "ended": at}),
    ]
}

async fn sql(db: &Db, statement: &str) {
    let guard = db.writer().await.unwrap();
    guard
        .as_ref()
        .unwrap()
        .client
        .batch_execute(statement)
        .await
        .unwrap();
}

async fn load(db: &Db, project: &str, ask: Ask) -> model::Experiment {
    model::experiment(db, "UTC", project, "exp", &ask)
        .await
        .unwrap()
        .expect("experiment")
}

#[tokio::test]
async fn what_counts_is_finished_latest_and_not_set_aside() {
    let Some(db) = db().await else { return };
    let p = unique("counts");
    let start = |variant: &str, seed: i64, at: f64| json!({"variant": variant, "repeat": {"seed": seed}, "started": at});
    send(&db, &p, start("a", 1, 1000.0), finished(10.0, 1060.0)).await;
    let first = send(&db, &p, start("a", 2, 1000.0), finished(99.0, 1060.0)).await;
    send(&db, &p, start("a", 2, 2000.0), finished(14.0, 2120.0)).await; // the rerun replaces it
    send(
        &db,
        &p,
        start("a", 3, 1000.0),
        vec![json!({"t": "end", "status": "failed", "reason": "boom"})],
    )
    .await;
    let aside = send(&db, &p, start("b", 1, 1000.0), finished(50.0, 1060.0)).await;
    send(&db, &p, start("b", 2, 1000.0), finished(30.0, 1060.0)).await;
    // Runs that give no repeat never replace each other.
    send(
        &db,
        &p,
        json!({"variant": "b", "started": 1000.0}),
        finished(32.0, 1060.0),
    )
    .await;
    send(
        &db,
        &p,
        json!({"variant": "b", "started": 1000.0}),
        finished(34.0, 1060.0),
    )
    .await;
    sql(
        &db,
        &format!("update run set set_aside = true where id = '{aside}'"),
    )
    .await;

    let e = load(&db, &p, Ask::default()).await;
    let (a, b) = (&e.variants[0], &e.variants[1]);
    assert_eq!((a.name.as_str(), a.counted, a.slots), ("a", 2, 3));
    let score = a.cells[0].unwrap();
    assert_eq!((score.mean, score.n), (12.0, 2));
    assert!((score.sd.unwrap() - 8f64.sqrt()).abs() < 1e-9);
    assert_eq!(a.seconds, Some(90.0));
    // b: seed 1 is set aside, so its slot is not expected either.
    assert_eq!((b.counted, b.slots), (3, 3));
    assert_eq!(b.cells[0].unwrap().mean, 32.0);

    let mark = |id: &str| e.runs.iter().find(|r| r.id == id).unwrap().mark;
    assert_eq!((mark(&first), mark(&aside)), ("replaced", "aside"));
    let c = &e.counts;
    assert_eq!(
        (c.runs, c.counted, c.replaced, c.aside, c.failed, c.running),
        (8, 5, 1, 1, 1, 0)
    );

    // A later finished run of the same variant and repeat takes the failed one off the count.
    send(&db, &p, start("a", 3, 3000.0), finished(11.0, 3060.0)).await;
    let e = load(&db, &p, Ask::default()).await;
    assert_eq!(
        (e.counts.failed, e.variants[0].counted, e.variants[0].slots),
        (0, 3, 3)
    );
    let listed = model::list(&db, Some(&p)).await.unwrap();
    assert_eq!((listed.len(), listed[0].runs, listed[0].failed), (1, 9, 0));
}

#[tokio::test]
async fn sorting_the_baseline_and_the_split_are_plain_arithmetic() {
    let Some(db) = db().await else { return };
    let p = unique("sort");
    for (variant, base) in [
        ("lookahead 10", 30.0),
        ("lookahead 2", 20.0),
        ("none", 40.0),
    ] {
        for seed in [1, 2] {
            let start =
                json!({"variant": variant, "repeat": {"seed": seed, "task": "t"}, "started": 0.0});
            send(&db, &p, start, finished(base + f64::from(seed), 60.0)).await;
        }
    }
    sql(&db, &format!("update experiment set baseline = 'none' where id = (select e.id from experiment e join project p on p.id = e.project where p.name = '{p}')")).await;

    let names = |e: &model::Experiment| {
        e.variants
            .iter()
            .map(|v| v.name.clone())
            .collect::<Vec<_>>()
    };
    let e = load(&db, &p, Ask::default()).await;
    assert_eq!(names(&e), ["lookahead 2", "lookahead 10", "none"]); // as a person reads them
    assert_eq!((e.sort.as_str(), e.focus), ("variant", Some(0)));
    let diff = e.variants[0].diffs[0].unwrap();
    assert_eq!(
        (diff.value, diff.percent),
        (-20.0, Some(-20.0 / 41.5 * 100.0))
    );
    assert!(e.variants[2].baseline && e.variants[2].diffs[0].unwrap().value == 0.0);
    assert_eq!(e.repeat_keys, ["seed", "task"]);
    // Few variants keep their colour whatever the sort.
    let colour = |e: &model::Experiment, name: &str| {
        e.variants.iter().find(|v| v.name == name).unwrap().colour
    };
    assert_eq!(colour(&e, "none"), Some(2));

    let ask = Ask {
        sort: Some("score".into()),
        dir: Some("down".into()),
        split: Some("seed".into()),
        ..Ask::default()
    };
    let e = load(&db, &p, ask).await;
    assert_eq!(names(&e), ["none", "lookahead 10", "lookahead 2"]);
    assert_eq!(colour(&e, "none"), Some(2));
    let split = e.split.as_ref().unwrap();
    assert_eq!(
        (split.key.as_str(), split.values.as_slice()),
        ("seed", ["1".to_string(), "2".to_string()].as_slice())
    );
    assert_eq!(
        e.variants[0]
            .split
            .iter()
            .map(|s| s.unwrap().mean)
            .collect::<Vec<_>>(),
        [41.0, 42.0]
    );

    // An unknown sort or split is ignored, not an error.
    let ask = Ask {
        sort: Some("nope".into()),
        split: Some("nope".into()),
        ..Ask::default()
    };
    let e = load(&db, &p, ask).await;
    assert!(e.sort == "variant" && e.split.is_none());
}

#[tokio::test]
async fn curves_are_read_by_their_summary_and_drawn_in_buckets() {
    let Some(db) = db().await else { return };
    let p = unique("curves");
    for (seed, lift) in [(1, 0.0), (2, 2.0)] {
        let xs: Vec<f64> = (0..1000).map(f64::from).collect();
        let ys: Vec<f64> = xs.iter().map(|x| 100.0 - x / 10.0 + lift).collect();
        let lines = vec![
            json!({"t": "metric", "key": "loss", "summary": "min", "x_label": "steps", "unit": "nats", "read_at": [500]}),
            json!({"t": "point", "key": "loss", "xs": xs, "ys": ys}),
            json!({"t": "end", "status": "finished", "ended": 60.0}),
        ];
        send(
            &db,
            &p,
            json!({"variant": "a", "repeat": {"seed": seed}, "started": 0.0}),
            lines,
        )
        .await;
    }
    // Still running: drawn as its own thin line, in no mean.
    let live = vec![json!({"t": "point", "key": "loss", "xs": [0, 100, 200], "ys": [90, 80, 70]})];
    send(
        &db,
        &p,
        json!({"variant": "b", "repeat": {"seed": 1}, "beats": false}),
        live,
    )
    .await;

    let e = load(&db, &p, Ask::default()).await;
    let labels: Vec<&str> = e.columns.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["loss, min", "loss @500"]);
    let a = e.variants.iter().find(|v| v.name == "a").unwrap();
    assert!((a.cells[0].unwrap().mean - 1.1).abs() < 1e-9); // (0.1 + 2.1) / 2
    assert!((a.cells[1].unwrap().mean - 51.0).abs() < 1e-9);
    let b = e.variants.iter().find(|v| v.name == "b").unwrap();
    assert!(b.cells[0].is_none() && (b.counted, b.slots) == (0, 1));

    let chart = e.chart.as_ref().unwrap();
    assert_eq!(
        (chart.key.as_str(), chart.unit.as_deref(), chart.x),
        ("loss", Some("nats"), (0.0, 999.0))
    );
    let line = chart.series.iter().find(|s| s.variant == "a").unwrap();
    assert_eq!((line.points.len(), line.runs), (200, 2));
    let (x, mean, spread) = line.points[0];
    assert!(
        (x - 2.0).abs() < 1e-9
            && (mean - 100.8).abs() < 1e-9
            && (spread.unwrap() - 2f64.sqrt()).abs() < 1e-9
    );
    let thin = chart.series.iter().find(|s| s.variant == "b").unwrap();
    assert!(
        thin.points.is_empty() && thin.live == [vec![(0.0, 90.0), (100.0, 80.0), (200.0, 70.0)]]
    );
    assert_eq!(e.counts.running, 1);

    // Zoomed along this curve's x-axis: the chart spans the stretch asked for, its buckets
    // divide that stretch, and nothing outside it is drawn.
    let zoomed = |x: &str, by: &str| Ask {
        x: Some(x.to_string()),
        by: Some(by.to_string()),
        ..Ask::default()
    };
    let near = load(&db, &p, zoomed("400,499", "steps")).await;
    let chart = near.chart.as_ref().unwrap();
    assert_eq!(chart.x, (400.0, 499.0));
    let line = chart.series.iter().find(|s| s.variant == "a").unwrap();
    assert_eq!(line.points.len(), 100);
    assert!(line.points.iter().all(|p| (400.0..=499.0).contains(&p.0)));
    assert!((line.points[0].1 - 61.0).abs() < 1e-9); // 100 - 400 / 10, plus half the lift
    assert!(chart
        .series
        .iter()
        .all(|s| s.live.iter().all(Vec::is_empty)));
    // The table does not move with the zoom: it reads the whole curve.
    let a = near.variants.iter().find(|v| v.name == "a").unwrap();
    assert!((a.cells[0].unwrap().mean - 1.1).abs() < 1e-9);
    // A zoom made along another x-axis leaves this chart whole.
    let other = load(&db, &p, zoomed("400,499", "seconds")).await;
    assert_eq!(other.chart.as_ref().unwrap().x, (0.0, 999.0));
}

#[tokio::test]
async fn what_differs_is_grouped_and_mixed_provenance_is_named() {
    let Some(db) = db().await else { return };
    let p = unique("differs");
    for (variant, lr, seed, commit) in [
        ("a", 0.1, 1, "aaaaaaa1"),
        ("a", 0.1, 2, "aaaaaaa1"),
        ("b", 0.2, 1, "bbbbbbb2"),
    ] {
        let start = json!({"variant": variant, "repeat": {"seed": seed}, "commit": commit, "dirty": variant == "b",
            "data": "v7", "host": "node-1", "config": {"lr": lr, "seed": seed, "model": {"width": 64}, "tag": "x"}});
        send(&db, &p, start, finished(1.0, 60.0)).await;
    }
    let d = load(&db, &p, Ask::default()).await.differs;
    assert_eq!(
        (d.between, d.inside, d.same),
        (vec!["lr".to_string()], vec!["seed".to_string()], 2)
    );
    assert_eq!(
        (d.commits, d.dirty, d.data, d.hosts.len()),
        (
            vec!["aaaaaaa".to_string(), "bbbbbbb".to_string()],
            1,
            vec!["v7".to_string()],
            1
        )
    );
}

#[tokio::test]
async fn a_run_that_says_nothing_reads_as_silent_unless_it_turned_beats_off() {
    let Some(db) = db().await else { return };
    let p = unique("silent");
    let quiet = send(&db, &p, json!({"variant": "a", "silent_after": 0}), vec![]).await;
    let patient = send(
        &db,
        &p,
        json!({"variant": "a", "silent_after": 0, "beats": false}),
        vec![],
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let state = |run: Option<Value>| run.unwrap()["status"].as_str().unwrap().to_string();
    assert_eq!(state(read::run_json(&db, &quiet).await.unwrap()), "silent");
    assert_eq!(
        state(read::run_json(&db, &patient).await.unwrap()),
        "running"
    );
    let e = load(&db, &p, Ask::default()).await;
    assert_eq!((e.counts.silent, e.counts.running), (1, 1));
    // Any later line brings it back.
    apply_batch(
        &db,
        &json!({"run": quiet, "n": 1, "t": "end", "status": "finished"}).to_string(),
    )
    .await
    .unwrap();
    assert_eq!(
        state(read::run_json(&db, &quiet).await.unwrap()),
        "finished"
    );
}

#[tokio::test]
async fn the_screens_render_what_was_sent_and_nothing_else() {
    let Some(db) = db().await else { return };
    let p = unique("render");
    let start = json!({"variant": "<b>bold</b>", "repeat": {"seed": 1}, "title": "A & B", "experiment_note": "why <i>not</i>",
        "config": {"lr": 0.1}, "commit": "abcdef0123", "dirty": true, "note": "<script>alert(1)</script>", "started": 0.0});
    let lines = vec![
        json!({"t": "metric", "key": "loss", "x_label": "steps"}),
        json!({"t": "point", "key": "loss", "xs": [1, 2, 3], "ys": [3.0, 2.0, 1.0]}),
        json!({"t": "number", "key": "score", "value": 0.5}),
        json!({"t": "end", "status": "finished", "ended": 2460.0}),
    ];
    let id = send(&db, &p, start, lines).await;
    let ask = Ask::default();
    let e = load(&db, &p, Ask::default()).await;
    let html = view::experiment(&e, &ask, &view::Files::none()).into_string();
    for expected in [
        "A &amp; B",
        "why &lt;i&gt;not&lt;/i&gt;",
        "&lt;b&gt;bold&lt;/b&gt;",
        "41 min",
        "loss, last",
        "score",
        "abcdef0",
        "1 dirty",
    ] {
        assert!(html.contains(expected), "missing {expected}");
    }
    assert!(!html.contains("<b>bold</b>") && !html.contains("<i>not"));

    let run = read::run_json(&db, &id).await.unwrap().unwrap();
    let around = model::around(&db, "UTC", &id).await.unwrap().unwrap();
    assert_eq!(around.when, "1 Jan, 00:00 to 00:41");
    let points = read::points(&db, &id).await.unwrap();
    let draw =
        |look: &View| view::run(&run, &points, &around, &view::Files::none(), look).into_string();
    let html = draw(&View::default());
    // Linear unless the address asks: the switches are offered and off, the plot says
    // nothing of logs, and nothing is smoothed.
    assert!(html.contains(&format!("href=\"/r/{id}?log=loss\"")) && html.contains(">log y<"));
    assert!(html.contains(&format!("href=\"/r/{id}?logx=1\"")) && html.contains(">log x<"));
    assert!(!html.contains(" log 1000\"") && !html.contains("aria-pressed=\"true\""));
    assert!(html.contains("data-ax=\"lin 0 n 0\"") && !html.contains("data-of="));
    // No point came with its time: no choice of x-axis is offered.
    assert!(!html.contains("x-axis"));
    // Asked for: the plot says so for the hover readout, and the switch leads back.
    let logged = draw(&View::default().switched("loss"));
    assert!(logged.contains(" log 1000\"") && logged.contains("aria-pressed=\"true\""));
    assert!(logged.contains(&format!("href=\"/r/{id}\"")));
    // Nothing is smoothed until asked: the kinds are offered, and no slider for how much.
    assert!(html.contains(&format!("href=\"/r/{id}?smooth=ema&amp;strength=0.5\"")));
    assert!(!html.contains("type=\"range\""));
    // Smoothed, as 0.1 asked for it: the line as sent lies under it, the kind in force is
    // named, and how much is a slider.
    let look = View::read(&|part| (part == "smooth").then(|| "1".to_string()));
    let smooth = draw(&look);
    assert!(smooth.contains("data-of=") && smooth.contains("type=\"range\""));
    assert!(smooth.contains("<summary class=\"on\" aria-label=\"Smoothing\">Gaussian</summary>"));
    // Zoomed past everything that was sent: the chart says so and the way out is offered.
    let zoomed = |by: &'static str| {
        View::read(&move |part| match part {
            "x" => Some("5000,6000".to_string()),
            "by" => Some(by.to_string()),
            _ => None,
        })
    };
    let far = draw(&zoomed("steps"));
    assert!(far.contains("Nothing in this stretch.") && far.contains("zoom out"));
    // A zoom made along another x-axis leaves this chart whole.
    let other = draw(&zoomed("seconds"));
    assert!(!other.contains("Nothing in this stretch.") && other.contains("zoom out"));
    for expected in [
        "&lt;script&gt;alert(1)&lt;/script&gt;",
        "seed 1",
        "abcdef0",
        ", dirty",
        "said finished",
        "0.5",
    ] {
        assert!(html.contains(expected), "missing {expected}");
    }
    assert!(!html.contains("<script>"));

    // Two curves in one chart, each point with its time: the x-axis is a choice, the curve
    // read against the y-axis is another, and the other is fitted to the plot's height.
    let lines = vec![
        json!({"t": "metric", "key": "loss", "chart": "training", "x_label": "steps"}),
        json!({"t": "metric", "key": "step size", "chart": "training", "x_label": "steps"}),
        json!({"t": "point", "key": "loss", "xs": [1, 2, 3], "ys": [3.0, 2.0, 1.0], "ats": [10.0, 20.0, 30.0]}),
        json!({"t": "point", "key": "step size", "xs": [1, 2, 3], "ys": [0.01, 0.02, 0.005], "ats": [10.0, 20.0, 30.0]}),
        json!({"t": "end", "status": "finished", "ended": 60.0}),
    ];
    let id = send(&db, &p, json!({"variant": "timed", "started": 0.0}), lines).await;
    let run = read::run_json(&db, &id).await.unwrap().unwrap();
    let around = model::around(&db, "UTC", &id).await.unwrap().unwrap();
    let points = read::points(&db, &id).await.unwrap();
    let draw =
        |look: &View| view::run(&run, &points, &around, &view::Files::none(), look).into_string();
    let html = draw(&View::default());
    assert!(html.contains("x-axis") && html.contains(&format!("href=\"/r/{id}?on=time\"")));
    assert_eq!(html.matches("class=\"chart").count(), 1);
    assert!(html.contains("<h2>training</h2>"));
    assert!(html.contains(" guest\" data-n=\"step size\" data-y=\"0.005 0.02\""));
    assert!(html.contains(&format!("href=\"/r/{id}?read=step%20size\"")));
    // Read against the other curve: the first becomes the guest.
    let look = View::read(&|part| (part == "read").then(|| "step size".to_string()));
    let other = draw(&look);
    assert!(other.contains(" guest\" data-n=\"loss\" data-y=\"1 3\""));
    // On time, the plot says so for the readout and the foot names the axis.
    let look = View::read(&|part| (part == "on").then(|| "time".to_string()));
    let timed = draw(&look);
    assert!(timed.contains("data-ax=\"lin 0 e 0\"") && timed.contains("time since the start"));

    // An experiment nobody sent, a run nobody sent.
    assert!(model::experiment(&db, "UTC", &p, "nope", &ask)
        .await
        .unwrap()
        .is_none());
    assert!(model::around(&db, "UTC", "nope").await.unwrap().is_none());
    assert!(model::list(&db, Some("no-such-project"))
        .await
        .unwrap()
        .is_empty());
    let (running, silent) = model::live(&db).await.unwrap();
    assert!(running >= 0 && silent >= 0);
}

#[tokio::test]
async fn an_experiment_reads_as_a_search_over_the_settings_that_differ() {
    let Some(db) = db().await else { return };
    let p = unique("search");
    // Six trials: the loss falls as the step size rises, whatever the optimiser. The seed
    // tells repeats apart and the batch never changes: neither is a setting of the search.
    let trials = [
        (0.0001, "sgd", 0.9),
        (0.001, "adam", 0.7),
        (0.01, "sgd", 0.5),
        (0.1, "adam", 0.4),
        (0.5, "sgd", 0.3),
        (1.0, "adam", 30.0),
    ];
    for (i, (step, name, loss)) in trials.iter().enumerate() {
        let start = json!({"variant": "random", "repeat": {"seed": i}, "started": i as f64,
            "config": {"step": step, "batch": 32, "seed": i, "optimizer": {"name": name}}});
        let lines = vec![
            json!({"t": "number", "key": "loss", "value": loss}),
            json!({"t": "end", "status": "finished", "ended": i as f64 + 60.0}),
        ];
        send(&db, &p, start, lines).await;
    }
    // One more that failed: not a trial.
    send(
        &db,
        &p,
        json!({"variant": "random", "repeat": {"seed": 9}, "config": {"step": 2.0, "optimizer": {"name": "sgd"}}}),
        vec![json!({"t": "end", "status": "failed"})],
    )
    .await;

    let ask = Ask {
        view: Some("search".into()),
        ..Ask::default()
    };
    let e = load(&db, &p, Ask::default()).await;
    // A run carries its settings that differ somewhere: the batch too, which the failed run
    // did not say. Among the trials it is the same, so the search leaves it out.
    let keys: Vec<&String> = e.runs[0].settings.keys().collect();
    assert_eq!(keys, ["batch", "optimizer.name", "step"]);
    assert_eq!(e.runs[0].settings["step"], json!(0.0001));

    let found = search::read(&e, &ask).unwrap();
    assert_eq!((found.trials.len(), found.high), (6, false));
    // The setting of numbers first, on a log axis, with its rank correlation. By hand: the
    // ranks 1 to 6 against 5 4 3 2 1 6, d² sums to 40, and 1 − 6·40/(6·35) is −1/7.
    let step = &found.settings[0];
    assert_eq!(
        (step.key.as_str(), &step.scale),
        ("step", &search::Scale::Log(0.0001, 1.0))
    );
    assert!((step.rho.unwrap() - -1.0 / 7.0).abs() < 1e-9);
    let names = &found.settings[1];
    assert_eq!(
        names.scale,
        search::Scale::Names(vec!["adam".into(), "sgd".into()])
    );
    assert_eq!(names.rho, None);
    // The lowest is the best: the highest step of colour. The one far off is past the axis.
    let best = found.trials.iter().max_by_key(|t| t.step).unwrap();
    assert_eq!(best.value, 0.3);
    assert!(found.range.1 < 30.0 && found.range.0 == 0.3);

    // A kept range leaves the others out, and the result is a range like any other.
    let kept = |keep: &str| {
        let ask = Ask {
            view: Some("search".into()),
            keep: Some(keep.into()),
            ..Ask::default()
        };
        let found = search::read(&e, &ask).unwrap();
        found
            .trials
            .iter()
            .filter(|t| t.kept)
            .map(|t| t.value)
            .collect::<Vec<f64>>()
    };
    assert_eq!(kept("step~0.001~0.1"), [0.7, 0.5, 0.4]);
    assert_eq!(kept("step~0.001~0.1|optimizer.name~0~0"), [0.7, 0.4]);
    assert_eq!(kept("=~0~0.45"), [0.4, 0.3]);
    assert_eq!(kept("nope~0~1").len(), 6);

    // The screen: the switch, a slice per setting, a dot per trial in each plot, a line per
    // trial, and every trial in the list.
    let html = view::experiment(&e, &ask, &view::Files::none()).into_string();
    assert!(
        html.contains(">variants</a>")
            && html.contains("class=\"on\"")
            && html.contains(">search</a>")
    );
    assert_eq!(html.matches("class=\"slice\"").count(), 2);
    // Each plot draws its dots as one picture and says where each trial sits, in the order
    // they ran: two slices, the pair and the order, six trials each.
    let places: Vec<&str> = html
        .split(" data-xy=\"")
        .skip(1)
        .map(|rest| &rest[..rest.find('"').unwrap()])
        .collect();
    assert_eq!(places.len(), 4);
    assert!(places
        .iter()
        .all(|p| p.split(',').filter(|xy| !xy.is_empty()).count() == 6));
    assert!(html.contains("<path class=\"dt c0\" d=\"M"));
    assert_eq!(html.matches("class=\"pl ").count(), 6);
    // What the hover says of each trial is written once, for the whole screen.
    assert_eq!(html.matches("[\"random · seed ").count(), 6);
    assert_eq!(html.matches("<tr data-i=").count(), 6);
    assert!(html.contains("ρ −0.14") && html.contains("6 trials"));
    // The highest as the best turns the order of the list.
    let high = Ask {
        view: Some("search".into()),
        best: Some("high".into()),
        ..Ask::default()
    };
    let html = view::experiment(&e, &high, &view::Files::none()).into_string();
    let (first, last) = (
        html.find("<b>30</b>").unwrap(),
        html.find("<b>0.3</b>").unwrap(),
    );
    assert!(first < last);
    // Without the view asked for, the table of variants as before, and the way in.
    let html = view::experiment(&e, &Ask::default(), &view::Files::none()).into_string();
    assert!(!html.contains("class=\"slice\"") && html.contains("view=search"));
}

#[tokio::test]
async fn distributions_are_drawn_three_ways_and_laid_over_each_other() {
    let Some(db) = db().await else { return };
    let p = unique("shapes");
    // Two runs, each with a distribution at three steps and one without a step.
    let mut ids = Vec::new();
    for (variant, shift) in [("a", 0.0), ("b", 1.0)] {
        let mut lines: Vec<Value> = (0..3)
            .map(|step| {
                json!({"t": "hist", "key": "weights", "x": step * 100, "at": step as f64 * 10.0,
                    "lo": shift - 1.0 - step as f64, "hi": shift + 1.0 + step as f64, "bins": [1, 4, 9, 4, 1]})
            })
            .collect();
        lines.push(json!({"t": "hist", "key": "losses", "lo": 0.0, "hi": 2.0, "bins": [5, 3, 1]}));
        lines.push(json!({"t": "end", "status": "finished", "ended": 60.0}));
        ids.push(send(&db, &p, json!({"variant": variant, "started": 0.0}), lines).await);
    }
    let run = read::run_json(&db, &ids[0]).await.unwrap().unwrap();
    let around = model::around(&db, "UTC", &ids[0]).await.unwrap().unwrap();
    let points = read::points(&db, &ids[0]).await.unwrap();
    let draw =
        |look: &View| view::run(&run, &points, &around, &view::Files::none(), look).into_string();
    let asked = |name: &'static str, value: &'static str| {
        View::read(&move |part| (part == name).then(|| value.to_string()))
    };

    // Bands: a band for everything, one for the middle 90%, and the median inside the
    // middle half. The one without a step is bars, whatever is asked for.
    let html = draw(&View::default());
    assert!(
        html.contains(">distributions<")
            && html.contains(&format!("href=\"/r/{}?dist=heat\"", ids[0]))
    );
    for band in ["all", "middle 90%", "median, middle half"] {
        assert!(html.contains(&format!("data-band=\"{band}\"")), "{band}");
    }
    assert_eq!(html.matches("data-n=\"median, middle half\"").count(), 1);
    assert_eq!(html.matches("class=\"bars c0\"").count(), 1);
    assert!(html.contains("in each bin, of 9") && html.contains(">log counts<"));
    // Heat: patches under the median, no bands.
    let heat = draw(&asked("dist", "heat"));
    assert!(heat.contains("class=\"hq q6\"") && heat.contains("data-n=\"median\""));
    assert!(!heat.contains("data-band=\"all\""));
    // One step: the last unless another is asked for, the steps to move over under it, and
    // every step's bars for the script.
    let bars = draw(&asked("dist", "hist"));
    assert!(bars.contains("data-pin=\"2\"") && bars.contains("step <b>200</b>"));
    assert!(bars.contains("data-bars=\"0:") && bars.contains(";100:") && bars.contains(";200:"));
    let look = View::read(&|part| match part {
        "dist" => Some("hist".into()),
        "at" => Some("90".into()),
        _ => None,
    });
    let pinned = draw(&look);
    assert!(pinned.contains("data-pin=\"1\"") && pinned.contains("step <b>100</b>"));
    assert!(pinned.contains(&format!("href=\"/r/{}?dist=hist&amp;at=200\"", ids[0])));
    // Along time: the same snapshots at their times.
    let timed = draw(&asked("on", "time"));
    assert!(timed.contains("data-ax=\"lin 0 e 0\"") && timed.contains("data-band=\"all\""));

    // Compared: one outline per run, the first distribution unless another is named.
    let mut runs = Vec::new();
    for id in &ids {
        runs.push(compare::Run {
            json: read::run_json(&db, id).await.unwrap().unwrap(),
            points: read::points(&db, id).await.unwrap(),
            files: Vec::new(),
        });
    }
    let rows = compare::rows(&runs);
    let html = compare::view(&runs, &rows, &[], None, &View::default(), 0.0).into_string();
    assert!(html.contains("<h2>losses</h2>") && html.contains("of 2 runs at one step"));
    assert_eq!(html.matches("<path class=\"ln c").count(), 2);
    let html = compare::view(&runs, &rows, &[], None, &asked("of", "weights"), 0.0).into_string();
    assert!(html.contains("<h2>weights</h2>") && html.contains("step <b>200</b>"));
    assert!(html.contains("at=100&amp;of=weights"));
}
