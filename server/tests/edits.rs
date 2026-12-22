//! Writing by hand and over the API, and the board. Set ALSORAN_TEST_DATABASE_URL to run.

use alsoran_server::db::Db;
use alsoran_server::edit::{self, Outcome};
use alsoran_server::lines::apply_batch;
use alsoran_server::model::{self, Ask};
use alsoran_server::{board, foreign, foreign_for, read, view};
use axum::http::Method;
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

async fn send(db: &Db, project: &str, mut start: Value, more: Vec<Value>) -> String {
    let run = unique("run");
    let fields = start.as_object_mut().unwrap();
    fields.insert("t".into(), json!("start"));
    fields.insert("project".into(), json!(project));
    fields.entry("experiment").or_insert(json!("exp"));
    let text: Vec<String> = std::iter::once(start)
        .chain(more)
        .enumerate()
        .map(|(n, mut line)| {
            line["run"] = json!(run);
            line["n"] = json!(n);
            line.to_string()
        })
        .collect();
    apply_batch(db, &text.join("\n")).await.unwrap();
    run
}

fn done(score: f64) -> Vec<Value> {
    vec![
        json!({"t": "number", "key": "score", "value": score}),
        json!({"t": "end", "status": "finished"}),
    ]
}

fn body(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn refused(outcome: Outcome) -> String {
    match outcome {
        Outcome::Refused(words) => words,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn what_a_person_writes_wins_over_what_a_run_sent() {
    let Some(db) = db().await else { return };
    let p = unique("words");
    let id = send(
        &db,
        &p,
        json!({"title": "From the run", "experiment_note": "why", "note": "run note"}),
        done(1.0),
    )
    .await;

    let change = body(
        json!({"title": "  By hand  ", "conclusion": "It works.", "page": "# Page\r\n\r\nText"}),
    );
    assert_eq!(
        edit::experiment(&db, &p, "exp", &change).await.unwrap(),
        Outcome::Done
    );
    assert_eq!(
        edit::run(&db, &id, &body(json!({"note": "by hand"})))
            .await
            .unwrap(),
        Outcome::Done
    );
    // A later run's words fill nothing that is already filled.
    send(
        &db,
        &p,
        json!({"title": "Again from a run", "experiment_note": "other"}),
        done(2.0),
    )
    .await;

    let e = model::experiment(&db, "UTC", &p, "exp", &Ask::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            e.title.as_deref(),
            e.note.as_deref(),
            e.conclusion.as_deref()
        ),
        (Some("By hand"), Some("why"), Some("It works."))
    );
    assert_eq!(e.page.as_deref(), Some("# Page\n\nText"));
    assert_eq!(
        read::run_json(&db, &id).await.unwrap().unwrap()["note"],
        "by hand"
    );

    // Empty or null clears; what is not named stays.
    edit::experiment(
        &db,
        &p,
        "exp",
        &body(json!({"title": "", "conclusion": null})),
    )
    .await
    .unwrap();
    let e = model::experiment(&db, "UTC", &p, "exp", &Ask::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (e.title, e.conclusion, e.note.as_deref()),
        (None, None, Some("why"))
    );

    // The page comes out as HTML that cannot do anything.
    edit::experiment(
        &db,
        &p,
        "exp",
        &body(json!({"page": "<script>x</script>\n\nthen [go](javascript:x)"})),
    )
    .await
    .unwrap();
    let e = model::experiment(&db, "UTC", &p, "exp", &Ask::default())
        .await
        .unwrap()
        .unwrap();
    let html = view::experiment(&e, &Ask::default(), &view::Files::none()).into_string();
    assert!(
        html.contains("&lt;script&gt;x&lt;/script&gt;")
            && !html.contains("<script>x")
            && !html.contains("javascript:")
    );
    assert!(view::markdown(&e).contains("| default | 1.50 ± 0.71 | 2 |"));
}

#[tokio::test]
async fn changes_that_break_a_rule_are_refused_with_the_reason() {
    let Some(db) = db().await else { return };
    let p = unique("rules");
    let id = send(&db, &p, json!({"variant": "a"}), done(1.0)).await;
    send(&db, &p, json!({"experiment": "other"}), done(1.0)).await;
    let experiment = |change: Value| {
        let (db, p) = (db.clone(), p.clone());
        async move {
            edit::experiment(&db, &p, "exp", &body(change))
                .await
                .unwrap()
        }
    };

    assert_eq!(
        refused(experiment(json!({"title": "x".repeat(81)})).await),
        "title is 81 characters; the limit is 80"
    );
    assert_eq!(
        experiment(json!({"title": "é".repeat(80)})).await,
        Outcome::Done
    ); // characters, not bytes
    assert!(
        refused(experiment(json!({"page": "x".repeat(50_001)})).await).contains("limit is 50000")
    );
    assert!(refused(experiment(json!({"winner": "a"})).await)
        .starts_with("\"winner\" cannot be set here"));
    assert!(refused(experiment(json!({"note": 5})).await).contains("must be text"));
    assert!(
        refused(experiment(json!({"baseline": "b"})).await).contains("no run of this experiment")
    );
    assert_eq!(experiment(json!({"baseline": "a"})).await, Outcome::Done);
    assert_eq!(experiment(json!({"baseline": null})).await, Outcome::Done);
    assert!(refused(experiment(json!({"name": "has space"})).await).contains("letters, digits"));
    assert!(refused(experiment(json!({"name": "other"})).await).contains("already has that name"));
    assert_eq!(experiment(json!({"name": "renamed"})).await, Outcome::Done);
    assert!(
        model::experiment(&db, "UTC", &p, "renamed", &Ask::default())
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        edit::experiment(&db, &p, "exp", &body(json!({"title": "x"})))
            .await
            .unwrap(),
        Outcome::Missing
    );

    let run = |change: Value| {
        let (db, id) = (db.clone(), id.clone());
        async move { edit::run(&db, &id, &body(change)).await.unwrap() }
    };
    assert!(refused(run(json!({"config": {}})).await).contains("cannot be set here"));
    assert!(refused(run(json!({"variant": null})).await).contains("always has a variant"));
    assert!(refused(run(json!({"repeat": [1]})).await).contains("repeat is a set"));
    assert!(refused(run(json!({"set_aside": "yes"})).await).contains("true or false"));
    assert_eq!(
        edit::run(&db, "no-such-run", &body(json!({"note": "x"})))
            .await
            .unwrap(),
        Outcome::Missing
    );

    assert_eq!(
        edit::project(
            &db,
            &p,
            &body(json!({"note": "a project", "page": "hello"}))
        )
        .await
        .unwrap(),
        Outcome::Done
    );
    let found = board::project(&db, &p).await.unwrap().unwrap();
    assert_eq!(
        (
            found.note.as_deref(),
            found.page.as_deref(),
            found.experiments.len()
        ),
        (Some("a project"), Some("hello"), 2)
    );
    assert!(view::project(&found, &view::Files::none())
        .into_string()
        .contains("<p>hello</p>"));
}

#[tokio::test]
async fn a_run_can_be_set_aside_fixed_and_moved() {
    let Some(db) = db().await else { return };
    let p = unique("fix");
    let id = send(
        &db,
        &p,
        json!({"variant": "typo", "repeat": {"seed": 1}}),
        done(4.0),
    )
    .await;
    send(
        &db,
        &p,
        json!({"variant": "a", "repeat": {"seed": 2}}),
        done(6.0),
    )
    .await;
    let load = |name: &'static str| {
        let (db, p) = (db.clone(), p.clone());
        async move {
            model::experiment(&db, "UTC", &p, name, &Ask::default())
                .await
                .unwrap()
        }
    };

    edit::run(
        &db,
        &id,
        &body(json!({"variant": "a", "repeat": {"seed": 3}})),
    )
    .await
    .unwrap();
    let e = load("exp").await.unwrap();
    assert_eq!(
        (
            e.variants.len(),
            e.variants[0].cells[0].unwrap().mean,
            e.variants[0].counted
        ),
        (1, 5.0, 2)
    );

    edit::run(&db, &id, &body(json!({"set_aside": true})))
        .await
        .unwrap();
    let e = load("exp").await.unwrap();
    assert_eq!(
        (e.variants[0].cells[0].unwrap().mean, e.counts.aside),
        (6.0, 1)
    );

    // Moved to an experiment that did not exist: it is made, and the run's metrics go along.
    edit::run(
        &db,
        &id,
        &body(json!({"set_aside": false, "experiment": "moved"})),
    )
    .await
    .unwrap();
    let (old, new) = (load("exp").await.unwrap(), load("moved").await.unwrap());
    assert_eq!((old.counts.runs, new.counts.runs), (1, 1));
    assert_eq!(
        (
            new.columns[0].id.as_str(),
            new.variants[0].cells[0].unwrap().mean
        ),
        ("score", 4.0)
    );
}

#[tokio::test]
async fn the_board_shows_what_runs_and_what_needs_a_look() {
    let Some(db) = db().await else { return };
    let p = unique("board");
    send(
        &db,
        &p,
        json!({"variant": "a", "repeat": {"seed": 1}, "host": "node-1", "beats": false}),
        vec![],
    )
    .await;
    send(
        &db,
        &p,
        json!({"variant": "a", "repeat": {"seed": 2}}),
        done(1.0),
    )
    .await;
    let failed = send(
        &db,
        &p,
        json!({"variant": "a", "repeat": {"seed": 3}}),
        vec![json!({"t": "end", "status": "failed", "reason": "boom"})],
    )
    .await;
    let mine = |b: &board::Board| {
        let live: Vec<_> = b
            .live
            .iter()
            .filter(|l| l.project == p)
            .map(|l| (l.marks.clone(), l.hosts.clone()))
            .collect();
        let looks: Vec<_> = b
            .looks
            .iter()
            .filter(|l| l.project == p)
            .map(|l| (l.id.clone(), l.reason.clone()))
            .collect();
        (live, looks)
    };

    let b = board::board(&db).await.unwrap();
    let (live, looks) = mine(&b);
    assert_eq!(
        live,
        [(
            vec!["running".to_string(), "finished".into(), "failed".into()],
            vec!["node-1".to_string()]
        )]
    );
    assert_eq!(looks, [(failed.clone(), Some("boom".to_string()))]);
    let row = b.projects.iter().find(|row| row.name == p).unwrap();
    assert_eq!((row.experiments, row.runs), (1, 3));
    let html = view::board(&b).into_string();
    assert!(
        html.contains("Running now")
            && html.contains("Needs a look")
            && html.contains("failed now: boom")
    );

    // A rerun that finishes takes the failed run off the list. So does setting it aside.
    send(
        &db,
        &p,
        json!({"variant": "a", "repeat": {"seed": 3}}),
        done(2.0),
    )
    .await;
    assert!(mine(&board::board(&db).await.unwrap()).1.is_empty());
    let other = send(
        &db,
        &p,
        json!({"variant": "b"}),
        vec![json!({"t": "end", "status": "failed"})],
    )
    .await;
    assert_eq!(mine(&board::board(&db).await.unwrap()).1.len(), 1);
    edit::run(&db, &other, &body(json!({"set_aside": true})))
        .await
        .unwrap();
    assert!(mine(&board::board(&db).await.unwrap()).1.is_empty());
}

#[test]
fn a_screen_with_something_running_brings_itself_up_to_date() {
    let frame = |refresh: bool| view::Frame {
        title: "x".into(),
        path: Vec::new(),
        live: (1, 0),
        refresh,
        hover: false,
        skin: alsoran_server::skin::Skin::Classic,
        font: alsoran_server::skin::Font::Classic,
        board: alsoran_server::skin::BoardView::Cards,
        here: "/".into(),
    };
    let page = |refresh: bool| view::page(&frame(refresh), maud::html! { main {} }).into_string();
    // Running: the script asks again every five seconds; without scripts, a reload.
    let live = page(true);
    assert!(live.contains("<body data-live=\"5\">") && live.contains("/a/hover.js"));
    assert!(live.contains("<noscript><meta http-equiv=\"refresh\" content=\"30\"></noscript>"));
    // Nothing running: neither.
    let still = page(false);
    assert!(still.contains("<body>") && !still.contains("refresh") && !still.contains("hover.js"));
}

#[test]
fn a_change_is_taken_only_from_alsoran_itself() {
    let host = Some("alsoran.tail1234.ts.net");
    assert!(!foreign(
        &Method::POST,
        Some("https://alsoran.tail1234.ts.net"),
        host
    ));
    assert!(!foreign(
        &Method::POST,
        Some("http://127.0.0.1:8080"),
        Some("127.0.0.1:8080")
    ));
    assert!(foreign(&Method::POST, Some("https://evil.example"), host));
    assert!(foreign(&Method::PATCH, Some("null"), host));
    assert!(foreign(
        &Method::POST,
        Some("http://127.0.0.1:9999"),
        Some("127.0.0.1:8080")
    ));
    // No origin: not a browser. Reading never needs one.
    assert!(!foreign(&Method::POST, None, host));
    assert!(!foreign(&Method::GET, Some("https://evil.example"), host));
    // Behind a proxy that changes the Host, alsoran's own address still counts as home.
    let (inside, own) = (
        Some("alsoran.alsoran.svc:8080"),
        Some("https://alsoran.example.ts.net/"),
    );
    let from_own = Some("https://alsoran.example.ts.net");
    assert!(foreign_for(&Method::POST, from_own, inside, None));
    assert!(!foreign_for(&Method::POST, from_own, inside, own));
    assert!(foreign_for(
        &Method::POST,
        Some("https://evil.example"),
        inside,
        own
    ));
}

#[test]
fn a_run_links_to_grafana_by_host_and_time_window() {
    use alsoran_server::grafana_link;
    let pattern = "https://grafana.example/d/nodes?var-node={host}&from={from}&to={to}";
    // A minute wider on each side, in milliseconds.
    assert_eq!(
        grafana_link(pattern, Some("node 1"), 1_000.0, Some(2_000.5)).as_deref(),
        Some("https://grafana.example/d/nodes?var-node=node%201&from=940000&to=2060500")
    );
    // A run still going ends at now.
    assert!(grafana_link(pattern, Some("n"), 1_000.0, None)
        .unwrap()
        .ends_with("&to=now"));
    // No host, and the pattern asks for one: no link. A pattern without a host still links.
    assert_eq!(grafana_link(pattern, None, 1_000.0, None), None);
    assert_eq!(
        grafana_link(
            "https://g/d/heavy?from={from}&to={to}",
            None,
            30.0,
            Some(31.0)
        )
        .as_deref(),
        Some("https://g/d/heavy?from=0&to=91000")
    );
}

#[tokio::test]
async fn a_chart_named_by_hand_stays_until_it_is_cleared() {
    let Some(db) = db().await else { return };
    let p = unique("charts");
    let curves = |chart: &str| {
        vec![
            json!({"t": "metric", "key": "loss", "chart": chart}),
            json!({"t": "metric", "key": "step size"}),
            json!({"t": "point", "key": "loss", "x": 1, "y": 2.0}),
            json!({"t": "point", "key": "step size", "x": 1, "y": 0.1}),
            json!({"t": "end", "status": "finished"}),
        ]
    };
    send(&db, &p, json!({"variant": "a"}), curves("losses")).await;
    let charted = || async { edit::charted(&db, &p, "exp").await.unwrap() };
    let pair = |loss: Option<&str>, step: Option<&str>| {
        vec![
            ("loss".to_string(), loss.map(str::to_string)),
            ("step size".to_string(), step.map(str::to_string)),
        ]
    };
    // As the run declared it.
    assert_eq!(charted().await, pair(Some("losses"), None));

    // Named by hand: both curves in one chart, and a later run's word does not move it.
    let change = body(json!({"charts": {"loss": "training", "step size": " training "}}));
    assert_eq!(
        edit::experiment(&db, &p, "exp", &change).await.unwrap(),
        Outcome::Done
    );
    send(&db, &p, json!({"variant": "b"}), curves("losses")).await;
    assert_eq!(charted().await, pair(Some("training"), Some("training")));
    let e = model::experiment(&db, "UTC", &p, "exp", &Ask::default())
        .await
        .unwrap()
        .unwrap();
    assert!(e
        .curves
        .iter()
        .all(|c| c.chart.as_deref() == Some("training")));

    // Cleared: the choice goes back to the runs, and the next one makes it.
    let clear = body(json!({"charts": {"loss": null, "step size": ""}}));
    assert_eq!(
        edit::experiment(&db, &p, "exp", &clear).await.unwrap(),
        Outcome::Done
    );
    assert_eq!(charted().await, pair(None, None));
    send(&db, &p, json!({"variant": "c"}), curves("losses")).await;
    assert_eq!(charted().await, pair(Some("losses"), None));

    // What cannot be: a curve nobody sent, a chart that is not a name, a name too long.
    for (wrong, words) in [
        (
            json!({"charts": {"nope": "x"}}),
            "no curve of this experiment",
        ),
        (json!({"charts": {"loss": 3}}), "must be a name or null"),
        (json!({"charts": ["loss"]}), "charts is a set"),
        (
            json!({"charts": {"loss": "x".repeat(101)}}),
            "the limit is 100",
        ),
    ] {
        let outcome = edit::experiment(&db, &p, "exp", &body(wrong))
            .await
            .unwrap();
        assert!(refused(outcome).contains(words), "{words}");
    }
    assert_eq!(charted().await, pair(Some("losses"), None));
}
