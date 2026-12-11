//! Runs against a real tracker. Set ALSORAN_TEST_URL (a running alsoran) to run these tests.

use alsoran::{object, replay, Options, Run, Value};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// A port nothing listens on.
const NOWHERE: &str = "http://127.0.0.1:9";

fn tracker() -> Option<String> {
    let url = std::env::var("ALSORAN_TEST_URL").ok();
    if url.is_none() {
        eprintln!("skipped: ALSORAN_TEST_URL is not set");
    }
    url
}

fn dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    // The clock alone is not enough: on a Mac it ticks in microseconds.
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("alsoran-test-{tag}-{nanos}-{count}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn options(tag: &str, url: Option<&str>, dir: &Path) -> Options {
    Options {
        variant: Some("lookahead-4".into()),
        repeat: Some(object([("seed", json!(7))])),
        config: Some(object([("lookahead", json!(4))])),
        // An empty address means "no tracker", whatever ALSORAN_URL says.
        url: Some(url.unwrap_or("").to_string()),
        dir: Some(dir.to_path_buf()),
        ..Options::new("tests", format!("core-{tag}"))
    }
}

fn read(url: &str, id: &str) -> Option<Value> {
    let mut answer = ureq::get(format!("{url}/r/{id}.json?points=1"))
        .config()
        .http_status_as_error(false)
        .build()
        .call()
        .unwrap();
    (answer.status().as_u16() == 200)
        .then(|| serde_json::from_str(&answer.body_mut().read_to_string().unwrap()).unwrap())
}

fn files(dir: &Path) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

#[test]
fn a_run_reaches_the_tracker_and_leaves_no_file() {
    let Some(url) = tracker() else { return };
    let dir = dir("through");
    let run = Run::start(options("through", Some(&url), &dir));
    let id = run.id().to_string();
    for step in 0..1000 {
        run.log(
            f64::from(step),
            &[("loss", 1.0 / f64::from(step + 1)), ("accuracy", 0.5)],
        );
    }
    run.number("mistakes", 207.0);
    run.note("first note");
    run.finish();

    let stats = run.stats();
    assert_eq!(stats.lines, 2004);
    assert_eq!(stats.sent, 2004);
    let got = read(&url, &id).unwrap();
    assert_eq!(got["status"], "finished");
    assert_eq!(got["variant"], "lookahead-4");
    assert_eq!(got["repeat"]["seed"], 7);
    assert_eq!(got["config"]["lookahead"], 4);
    assert_eq!(got["numbers"]["mistakes"], 207.0);
    assert_eq!(got["curves"]["loss"]["points"], 1000);
    assert_eq!(got["curves"]["loss"]["last"], 0.001);
    assert_eq!(got["note"], "first note");
    assert_eq!(got["refused"], 0);
    assert!(got["env"]["cpus"].as_u64().unwrap() >= 1);
    assert!(got["command"].as_str().unwrap().contains("run-"));
    assert_eq!(files(&dir), 0);
}

#[test]
fn points_say_when_they_were_logged_and_distributions_arrive_reduced() {
    let Some(url) = tracker() else { return };
    let dir = dir("formats");
    let run = Run::start(options("formats", Some(&url), &dir));
    let id = run.id().to_string();
    run.metric(
        "loss/val",
        &alsoran::Metric {
            chart: Some("loss".into()),
            ..Default::default()
        },
    );
    run.log(0.0, &[("loss", 1.0), ("loss/val", 1.5)]);
    std::thread::sleep(Duration::from_millis(30));
    run.log(1.0, &[("loss", 0.5)]);
    // A thousand values from -1 to 1, and two that are not numbers.
    let mut values: Vec<f64> = (0..1000).map(|i| f64::from(i) / 499.5 - 1.0).collect();
    values.extend([f64::NAN, f64::INFINITY]);
    run.histogram("weights", &values, Some(40.0));
    run.histogram("weights", &[3.0, 3.0, 3.0], None);
    run.histogram("nothing", &[f64::NAN], Some(1.0));
    run.finish();

    let got = read(&url, &id).unwrap();
    assert_eq!(got["refused"], 0);
    let ts: Vec<f64> = got["curves"]["loss"]["ts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_f64().unwrap())
        .collect();
    assert!(
        ts[0] >= 0.0 && ts[1] >= ts[0] + 0.029 && ts[1] < 5.0,
        "{ts:?}"
    );
    // Both curves of one log call carry the same time.
    assert_eq!(got["curves"]["loss/val"]["ts"][0].as_f64(), Some(ts[0]));
    let weights = &got["dists"]["weights"];
    assert_eq!(weights["snapshots"], 2);
    assert_eq!(weights["xs"], json!([40.0, 1.0]));
    assert_eq!(
        (
            weights["lo"][0].as_f64(),
            weights["hi"][0].as_f64(),
            weights["count"][0].as_f64()
        ),
        (Some(-1.0), Some(1.0), Some(1000.0))
    );
    assert!(weights["mean"][0].as_f64().unwrap().abs() < 1e-9);
    assert_eq!(weights["bins"][0].as_array().unwrap().len(), 64);
    // Everything at one value is one bin.
    assert_eq!(weights["bins"][1], json!([3.0]));
    assert!(got["dists"].get("nothing").is_none());
}

#[test]
fn with_no_address_the_file_is_all_there_is_and_a_replay_sends_it() {
    let Some(url) = tracker() else { return };
    let dir = dir("file-only");
    let run = Run::start(options("file-only", None, &dir));
    let id = run.id().to_string();
    for step in 0..100 {
        run.point("loss", f64::from(step), 0.5);
    }
    let before = Instant::now();
    run.finish();
    assert!(
        before.elapsed() < Duration::from_secs(1),
        "nothing to wait for"
    );
    assert_eq!(run.stats().sent, 0);
    assert!(read(&url, &id).is_none());

    // The file is plain numbered lines: one curl could send it.
    let text = std::fs::read_to_string(dir.join(format!("{id}.ndjson"))).unwrap();
    for (n, line) in text.lines().enumerate() {
        let line: Value = serde_json::from_str(line).unwrap();
        assert_eq!(line["n"], n);
        assert_eq!(line["run"], id.as_str());
    }
    assert_eq!(text.lines().count(), 102);

    let done = replay(&url, &dir);
    assert_eq!((done.files, done.lines, done.left), (1, 102, 0));
    let got = read(&url, &id).unwrap();
    assert_eq!(got["status"], "finished");
    assert_eq!(got["curves"]["loss"]["points"], 100);
    assert_eq!(files(&dir), 0);
}

#[test]
fn a_tracker_that_is_away_costs_the_run_nothing_but_five_seconds_at_the_end() {
    let Some(url) = tracker() else { return };
    let dir = dir("away");
    let run = Run::start(options("away", Some(NOWHERE), &dir));
    let id = run.id().to_string();
    let logging = Instant::now();
    for step in 0..100_000 {
        run.point("loss", f64::from(step), 0.5);
    }
    assert!(
        logging.elapsed() < Duration::from_secs(1),
        "{:?}",
        logging.elapsed()
    );
    let ending = Instant::now();
    run.finish();
    let waited = ending.elapsed();
    assert!(
        waited >= Duration::from_secs(4) && waited < Duration::from_secs(6),
        "{waited:?}"
    );
    assert_eq!(run.stats().sent, 0);

    let gone = replay(NOWHERE, &dir);
    assert_eq!((gone.files, gone.left), (0, 1));
    let done = replay(&url, &dir);
    assert_eq!((done.files, done.lines, done.left), (1, 100_002, 0));
    let got = read(&url, &id).unwrap();
    assert_eq!(got["status"], "finished");
    assert_eq!(got["lines"], 100_002);
    assert_eq!(files(&dir), 0);
}

#[test]
fn what_a_killed_run_left_is_sent_once_and_only_what_is_missing() {
    let Some(url) = tracker() else { return };
    let dir = dir("killed");
    let id = format!(
        "KILLED{}",
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let mut lines = vec![
        json!({"run": id, "n": 0, "t": "start", "project": "tests", "experiment": "core-killed"}),
    ];
    for n in 1..=50 {
        lines.push(json!({"run": id, "n": n, "t": "point", "key": "loss", "x": n, "y": 0.5}));
    }
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();

    // The tracker already has the first 21 lines; the run died before the rest went out.
    let first: String = text
        .lines()
        .take(21)
        .map(|line| format!("{line}\n"))
        .collect();
    ureq::post(format!("{url}/api/lines")).send(first).unwrap();
    // The last line was cut short by the kill.
    std::fs::write(
        dir.join(format!("{id}.ndjson")),
        format!("{text}{{\"run\":\"{id}\",\"n\":51,\"t\":\"po"),
    )
    .unwrap();

    let done = replay(&url, &dir);
    assert_eq!((done.files, done.lines, done.left), (1, 30, 0));
    let got = read(&url, &id).unwrap();
    assert_eq!(got["status"], "running");
    assert_eq!(got["lines"], 51);
    assert_eq!(got["curves"]["loss"]["points"], 50);
    assert_eq!(files(&dir), 0);
}

#[test]
fn a_replay_leaves_a_live_run_alone() {
    let Some(url) = tracker() else { return };
    let dir = dir("live");
    let run = Run::start(options("live", None, &dir));
    run.point("loss", 1.0, 0.5);
    let done = replay(&url, &dir);
    assert_eq!((done.files, done.lines, done.left), (0, 0, 0));
    // Its lines are still there. (From a tree with uncommitted changes, so is its diff.)
    assert!(dir.join(format!("{}.ndjson", run.id())).exists());
    assert!(read(&url, run.id()).is_none());
    run.finish();
}

#[test]
fn a_value_that_is_not_a_number_is_counted_not_fatal() {
    let Some(url) = tracker() else { return };
    let dir = dir("nan");
    let run = Run::start(options("nan", Some(&url), &dir));
    run.point("loss", 1.0, 0.5);
    run.point("loss", 2.0, f64::NAN);
    run.point("loss", 3.0, 0.25);
    run.fail("loss went to NaN\nsecond line");
    let got = read(&url, run.id()).unwrap();
    assert_eq!(got["status"], "failed");
    assert_eq!(got["reason"], "loss went to NaN");
    assert_eq!(got["curves"]["loss"]["points"], 2);
    assert_eq!(got["refused"], 1);
}

#[test]
fn a_run_that_cannot_write_its_file_does_nothing_quietly() {
    let run = Run::start(Options {
        dir: Some(PathBuf::from("/proc/alsoran-cannot-exist")),
        url: Some(String::new()),
        ..Options::new("tests", "core-nowhere")
    });
    run.point("loss", 1.0, 0.5);
    run.finish();
    assert_eq!(run.stats().lines, 0);
}

#[test]
fn a_log_call_is_cheap() {
    let dir = dir("speed");
    let run = Run::start(options("speed", None, &dir));
    let started = Instant::now();
    for step in 0..1_000_000 {
        run.point("loss", f64::from(step), 0.5);
    }
    let each = started.elapsed().as_nanos() / 1_000_000;
    run.finish();
    eprintln!("a log call: {each} ns");
    assert!(each < 5_000, "{each} ns");
}

/// True when the tracker under test has a file store. Without one, file tests skip.
/// The question is put the way a run would put it: a file for a run that exists. A run that
/// does not exist is refused the same way with or without a store.
fn files_on(url: &str) -> bool {
    static ASKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = format!(
        "probe-{}-{}",
        std::process::id(),
        ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let start =
        format!(r#"{{"run":"{id}","n":0,"t":"start","project":"probe","experiment":"files"}}"#);
    ureq::post(format!("{url}/api/lines")).send(start).unwrap();
    let answer = ureq::put(format!("{url}/files/r/{id}/probe.txt"))
        .config()
        .http_status_as_error(false)
        .build()
        .send("x")
        .unwrap();
    if answer.status().as_u16() == 503 {
        eprintln!("skipped: the tracker has no file store");
    }
    answer.status().as_u16() != 503
}

fn fetch(url: &str, id: &str, name: &str) -> Option<Vec<u8>> {
    let mut answer = ureq::get(format!("{url}/files/r/{id}/{name}"))
        .config()
        .http_status_as_error(false)
        .build()
        .call()
        .unwrap();
    (answer.status().as_u16() == 200).then(|| answer.body_mut().read_to_vec().unwrap())
}

#[test]
fn a_file_goes_with_its_run_and_the_original_may_go() {
    let Some(url) = tracker().filter(|url| files_on(url)) else {
        return;
    };
    let dir = dir("file");
    let figure = dir.join("by task.svg");
    std::fs::write(&figure, "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
    let big = dir.join("big.bin");
    std::fs::write(&big, vec![0u8; 21 * 1024 * 1024]).unwrap();
    let spool = dir.join("spool");

    let run = Run::start(options("file", Some(&url), &spool));
    run.file(&figure, None);
    run.file(&figure, Some("figures/renamed.svg"));
    run.file(&big, None); // over 20 MB: not sent, and the run goes on
    run.file(&dir.join("not there.txt"), None);
    std::fs::remove_file(&figure).unwrap();
    run.point("loss", 1.0, 0.5);
    run.finish();

    assert_eq!(
        fetch(&url, run.id(), "by%20task.svg").unwrap(),
        b"<svg xmlns='http://www.w3.org/2000/svg'/>"
    );
    assert!(fetch(&url, run.id(), "figures/renamed.svg").is_some());
    assert!(fetch(&url, run.id(), "big.bin").is_none());
    let got = read(&url, run.id()).unwrap();
    // Run from a tree with uncommitted changes, the diff goes along as one more file.
    let sent: Vec<&str> = got["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .filter(|path| *path != "diff.patch")
        .collect();
    assert_eq!(sent, ["by task.svg", "figures/renamed.svg"]);
    assert_eq!(got["files"][0]["by_run"], true);
    if got["dirty"] == true {
        let diff = fetch(&url, run.id(), "diff.patch").unwrap();
        assert!(diff.starts_with(b"diff --git"));
    }
    assert_eq!(files(&spool), 0);
}

#[test]
fn files_wait_with_the_lines_and_a_replay_sends_both() {
    let Some(url) = tracker().filter(|url| files_on(url)) else {
        return;
    };
    let dir = dir("file-away");
    let note = dir.join("note.txt");
    std::fs::write(&note, "kept").unwrap();
    let spool = dir.join("spool");

    let run = Run::start(options("file-away", Some(NOWHERE), &spool));
    run.file(&note, None);
    run.finish();
    assert_eq!(files(&spool), 2); // the lines and the folder of files
    assert!(read(&url, run.id()).is_none());

    let done = replay(&url, &spool);
    assert_eq!((done.files, done.left), (1, 0));
    assert_eq!(fetch(&url, run.id(), "note.txt").unwrap(), b"kept");
    assert_eq!(files(&spool), 0);
}
