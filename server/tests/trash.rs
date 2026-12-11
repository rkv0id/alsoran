//! The trash, against a real Postgres. Set ALSORAN_TEST_DATABASE_URL to run.

use alsoran_server::board;
use alsoran_server::db::Db;
use alsoran_server::edit::Outcome;
use alsoran_server::lines::apply_batch;
use alsoran_server::model::{self, Ask};
use alsoran_server::read;
use alsoran_server::trash::{self, Gone, Item};
use serde_json::json;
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

async fn a_run(db: &Db, project: &str, experiment: &str, variant: &str) -> String {
    let run = unique("run");
    let lines = [
        json!({"run": run, "n": 0, "t": "start", "project": project, "experiment": experiment, "variant": variant}),
        json!({"run": run, "n": 1, "t": "point", "key": "loss", "xs": [0, 1], "ys": [1.0, 0.5]}),
        json!({"run": run, "n": 2, "t": "end", "status": "finished"}),
    ];
    let body: Vec<String> = lines.iter().map(ToString::to_string).collect();
    apply_batch(db, &body.join("\n")).await.unwrap();
    run
}

async fn runs_of(db: &Db, project: &str, experiment: &str) -> Option<usize> {
    let found = model::experiment(db, "UTC", project, experiment, &Ask::default())
        .await
        .unwrap();
    found.map(|e| e.counts.runs)
}

#[tokio::test]
async fn what_is_trashed_comes_back_as_it_went_and_goes_for_good_only_when_emptied() {
    let Some(db) = db().await else { return };
    let project = unique("trash");
    let (a, b, c) = (
        a_run(&db, &project, "one", "a").await,
        a_run(&db, &project, "one", "b").await,
        a_run(&db, &project, "two", "c").await,
    );
    let in_trash = |stored: &trash::Storage| -> Vec<String> {
        let mine = stored.trash.iter().filter(|e| {
            e.address.contains(&project) || [&a, &b, &c].iter().any(|id| e.address.ends_with(*id))
        });
        mine.map(|e| e.address.clone()).collect()
    };

    // A run: gone from its experiment and its own address, listed in the trash, and back.
    assert_eq!(
        trash::trash(&db, &Item::Run(&a)).await.unwrap(),
        Outcome::Done
    );
    assert_eq!(
        trash::trash(&db, &Item::Run(&a)).await.unwrap(),
        Outcome::Missing
    );
    assert_eq!(runs_of(&db, &project, "one").await, Some(1));
    assert!(read::run_json(&db, &a, false).await.unwrap().is_none());
    let stored = trash::storage(&db).await.unwrap();
    assert_eq!(in_trash(&stored), [format!("r/{a}")]);
    assert_eq!(
        stored
            .trash
            .iter()
            .find(|e| e.address == format!("r/{a}"))
            .unwrap()
            .days_left,
        30
    );
    assert!(stored.postgres_bytes > 0 && stored.total() >= stored.postgres_bytes);
    assert_eq!(
        trash::restore(&db, &Item::Run(&a)).await.unwrap(),
        Outcome::Done
    );
    assert_eq!(runs_of(&db, &project, "one").await, Some(2));

    // An experiment takes its runs along. One trashed before it stays in the trash when the
    // experiment comes back, and cannot come back while its experiment is there.
    trash::trash(&db, &Item::Run(&a)).await.unwrap();
    assert_eq!(
        trash::trash(&db, &Item::Experiment(&project, "one"))
            .await
            .unwrap(),
        Outcome::Done
    );
    assert_eq!(runs_of(&db, &project, "one").await, None);
    assert_eq!(
        in_trash(&trash::storage(&db).await.unwrap()),
        [format!("e/{project}/one")]
    );
    assert!(
        matches!(trash::restore(&db, &Item::Run(&a)).await.unwrap(), Outcome::Refused(why) if why.contains("experiment"))
    );
    assert_eq!(
        trash::restore(&db, &Item::Experiment(&project, "one"))
            .await
            .unwrap(),
        Outcome::Done
    );
    assert_eq!(runs_of(&db, &project, "one").await, Some(1));
    assert!(read::run_json(&db, &b, false).await.unwrap().is_some());
    assert_eq!(
        in_trash(&trash::storage(&db).await.unwrap()),
        [format!("r/{a}")]
    );

    // A project takes everything, and gives back what it took.
    assert_eq!(
        trash::trash(&db, &Item::Project(&project)).await.unwrap(),
        Outcome::Done
    );
    assert!(board::project(&db, &project).await.unwrap().is_none());
    assert!(
        matches!(trash::restore(&db, &Item::Experiment(&project, "two")).await.unwrap(), Outcome::Refused(why) if why.contains("project"))
    );
    assert_eq!(
        in_trash(&trash::storage(&db).await.unwrap()),
        [format!("p/{project}")]
    );
    assert_eq!(
        trash::restore(&db, &Item::Project(&project)).await.unwrap(),
        Outcome::Done
    );
    assert_eq!(
        (
            runs_of(&db, &project, "one").await,
            runs_of(&db, &project, "two").await
        ),
        (Some(1), Some(1))
    );

    // A new run into a trashed experiment brings the experiment back, without what went with it.
    trash::trash(&db, &Item::Experiment(&project, "two"))
        .await
        .unwrap();
    let d = a_run(&db, &project, "two", "d").await;
    assert_eq!(runs_of(&db, &project, "two").await, Some(1));
    assert!(
        read::run_json(&db, &d, false).await.unwrap().is_some()
            && read::run_json(&db, &c, false).await.unwrap().is_none()
    );

    // Nothing goes for good before its time. Emptied, the rows are gone and cannot come back.
    let (kept, _) = trash::purge_in(&db, None, 30, Some(&project))
        .await
        .unwrap();
    assert_eq!(kept, Gone::default());
    trash::trash(&db, &Item::Experiment(&project, "one"))
        .await
        .unwrap();
    let (gone, more) = trash::purge_in(&db, None, 0, Some(&project)).await.unwrap();
    assert_eq!(
        (gone, more),
        (
            Gone {
                runs: 3,
                experiments: 1,
                projects: 0,
                files: 0
            },
            false
        )
    );
    assert_eq!(
        trash::restore(&db, &Item::Run(&a)).await.unwrap(),
        Outcome::Missing
    );
    assert_eq!(
        trash::restore(&db, &Item::Experiment(&project, "one"))
            .await
            .unwrap(),
        Outcome::Missing
    );
    assert!(in_trash(&trash::storage(&db).await.unwrap()).is_empty());
    assert_eq!(runs_of(&db, &project, "two").await, Some(1));
}
