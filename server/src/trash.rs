//! The trash, and what is stored. Deleting only marks: nothing is destroyed until the trash is
//! emptied. A mark on a project or an experiment is copied, with the same instant, onto what it
//! holds, so a restore brings back exactly what that deletion took and nothing trashed earlier.

use crate::db::{Db, Q};
use crate::edit::Outcome;
use crate::files::size;
use crate::files::Store;
use crate::limits as L;
use crate::lines::Error;
use maud::{html, Markup};
use serde::Serialize;

/// Days in the trash before the minute pass removes for good.
pub const DAYS: i64 = 30;
/// The total at which the storage bar turns red and one nudge is sent.
pub const NUDGE_BYTES: i64 = 5_000_000_000;
/// Runs removed for good in one go; emptying by hand repeats until none is left.
const BATCH: usize = 200;

/// Whole days left in the trash, for one "deleted" column.
macro_rules! left {
    ($column:literal) => {
        concat!(
            "greatest(0, $1 - extract(day from now() - ",
            $column,
            ")::bigint)"
        )
    };
}

/// In the trash for $1 days or more.
macro_rules! old {
    () => {
        "deleted <= now() - make_interval(days => $1::int)"
    };
}

pub enum Item<'a> {
    Project(&'a str),
    Experiment(&'a str, &'a str),
    Run(&'a str),
}

impl<'a> Item<'a> {
    /// From the letter and the parts of an address, like a file's: r/{id}, e/{project}/{experiment}, p/{project}.
    pub fn from(kind: &str, parts: &[&'a str]) -> Option<Self> {
        match (kind, parts) {
            ("r", [id]) => Some(Self::Run(id)),
            ("e", [project, experiment]) => Some(Self::Experiment(project, experiment)),
            ("p", [project]) => Some(Self::Project(project)),
            _ => None,
        }
    }
}

/// Moves a project, an experiment or a run to the trash.
pub async fn trash(db: &Db, item: &Item<'_>) -> Result<Outcome, Error> {
    let mut guard = db.writer().await?;
    let conn = guard.as_mut().expect("connected");
    let tx = conn.client.transaction().await?;
    let mut q = Q::new(&tx, &mut conn.cache);
    // now() is the transaction's start: every mark made here carries the same instant.
    let found = match item {
        Item::Run(id) => {
            q.execute(
                "update run set deleted = now() where id = $1 and deleted is null",
                &[id],
            )
            .await?
                > 0
        }
        Item::Experiment(project, name) => {
            let row = q
                .query_opt(
                    "update experiment e set deleted = now() from project p where p.id = e.project \
                     and p.name = $1 and e.name = $2 and e.deleted is null and p.deleted is null returning e.id",
                    &[project, name],
                )
                .await?;
            if let Some(row) = &row {
                let id: i64 = row.get(0);
                q.execute(
                    "update run set deleted = now() where experiment = $1 and deleted is null",
                    &[&id],
                )
                .await?;
            }
            row.is_some()
        }
        Item::Project(name) => {
            let row = q
                .query_opt(
                    "update project set deleted = now() where name = $1 and deleted is null returning id",
                    &[name],
                )
                .await?;
            if let Some(row) = &row {
                let id: i64 = row.get(0);
                q.execute(
                    "update run set deleted = now() where deleted is null \
                     and experiment in (select id from experiment where project = $1 and deleted is null)",
                    &[&id],
                )
                .await?;
                q.execute(
                    "update experiment set deleted = now() where project = $1 and deleted is null",
                    &[&id],
                )
                .await?;
            }
            row.is_some()
        }
    };
    tx.commit().await?;
    Ok(if found {
        Outcome::Done
    } else {
        Outcome::Missing
    })
}

/// Brings it back, with what went to the trash in the same deletion.
pub async fn restore(db: &Db, item: &Item<'_>) -> Result<Outcome, Error> {
    let mut guard = db.writer().await?;
    let conn = guard.as_mut().expect("connected");
    let tx = conn.client.transaction().await?;
    let mut q = Q::new(&tx, &mut conn.cache);
    let held =
        |inside: &str| Outcome::Refused(format!("its {inside} is in the trash; restore that"));
    match item {
        Item::Run(id) => {
            let Some(row) = q
                .query_opt(
                    "select e.deleted is not null from run r join experiment e on e.id = r.experiment \
                     where r.id = $1 and r.deleted is not null for update of r",
                    &[id],
                )
                .await?
            else {
                return Ok(Outcome::Missing);
            };
            if row.get(0) {
                return Ok(held("experiment"));
            }
            q.execute("update run set deleted = null where id = $1", &[id])
                .await?;
        }
        Item::Experiment(project, name) => {
            let Some(row) = q
                .query_opt(
                    "select e.id, p.deleted is not null from experiment e join project p on p.id = e.project \
                     where p.name = $1 and e.name = $2 and e.deleted is not null for update of e",
                    &[project, name],
                )
                .await?
            else {
                return Ok(Outcome::Missing);
            };
            if row.get(1) {
                return Ok(held("project"));
            }
            let id: i64 = row.get(0);
            q.execute(
                "update run set deleted = null where experiment = $1 \
                 and deleted = (select deleted from experiment where id = $1)",
                &[&id],
            )
            .await?;
            q.execute("update experiment set deleted = null where id = $1", &[&id])
                .await?;
        }
        Item::Project(name) => {
            let Some(row) = q
                .query_opt(
                    "select id from project where name = $1 and deleted is not null for update",
                    &[name],
                )
                .await?
            else {
                return Ok(Outcome::Missing);
            };
            let id: i64 = row.get(0);
            q.execute(
                "update run set deleted = null where deleted = (select deleted from project where id = $1) \
                 and experiment in (select id from experiment where project = $1)",
                &[&id],
            )
            .await?;
            q.execute(
                "update experiment set deleted = null where project = $1 \
                 and deleted = (select deleted from project where id = $1)",
                &[&id],
            )
            .await?;
            q.execute("update project set deleted = null where id = $1", &[&id])
                .await?;
        }
    }
    tx.commit().await?;
    Ok(Outcome::Done)
}

/// One thing in the trash: what was deleted, not each thing that went with it.
#[derive(Debug, Serialize)]
pub struct Entry {
    /// "project", "experiment" or "run".
    pub kind: &'static str,
    /// Its address after /edit/restore/ and after /api/, as for files: p/.., e/../.., r/..
    pub address: String,
    pub name: String,
    pub place: Option<String>,
    pub runs: i64,
    /// Whole days until it goes for good.
    pub days_left: i64,
}

#[derive(Debug, Serialize)]
pub struct Size {
    pub project: String,
    pub experiment: String,
    pub runs: i64,
    pub file_bytes: i64,
    pub point_bytes: i64,
}

#[derive(Debug, Serialize)]
pub struct Storage {
    pub postgres_bytes: i64,
    pub file_bytes: i64,
    pub files: i64,
    pub nudge_bytes: i64,
    pub experiments: Vec<Size>,
    pub trash: Vec<Entry>,
}

impl Storage {
    pub fn total(&self) -> i64 {
        self.postgres_bytes + self.file_bytes
    }
}

/// The two totals alone, for the bar on the board.
pub async fn total(db: &Db) -> Result<i64, Error> {
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let mut q = Q::new(&conn.client, &mut conn.cache);
    let row = q
        .query_one(
            "select pg_database_size(current_database()) + (select coalesce(sum(bytes), 0) from file)::bigint",
            &[],
        )
        .await?;
    Ok(row.get(0))
}

pub async fn storage(db: &Db) -> Result<Storage, Error> {
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let mut q = Q::new(&conn.client, &mut conn.cache);
    let totals = q
        .query_one(
            "select pg_database_size(current_database()), coalesce(sum(bytes), 0)::bigint, count(*) from file",
            &[],
        )
        .await?;
    // A kept point is two numbers of eight bytes, and four more for its time. A stretch of a
    // long curve adds its lowest and highest; a snapshot of a distribution is about 300 bytes.
    // Files are the experiment's own and its runs'.
    let experiments = q
        .query(
            "select p.name, e.name, count(r.id), \
             (coalesce((select sum(bytes) from file f where f.experiment = e.id), 0) \
              + coalesce((select sum(f.bytes) from file f join run fr on fr.id = f.run where fr.experiment = e.id), 0))::bigint, \
             (coalesce((select sum(c.n::bigint * (case when c.timed then 20 else 16 end) \
                 + (case when c.seen > c.n then 16 * greatest(c.n - 2048, 0) else 0 end)) \
               from curve c join run cr on cr.id = c.run where cr.experiment = e.id), 0) \
              + coalesce((select sum(d.n)::bigint * 300 from dist d join run dr on dr.id = d.run where dr.experiment = e.id), 0))::bigint \
             from experiment e join project p on p.id = e.project \
             left join run r on r.experiment = e.id and r.deleted is null \
             where e.deleted is null and p.deleted is null group by p.name, e.name, e.id \
             order by 4 + 5 desc, p.name, e.name limit 100",
            &[],
        )
        .await?
        .iter()
        .map(|row| Size {
            project: row.get(0),
            experiment: row.get(1),
            runs: row.get(2),
            file_bytes: row.get(3),
            point_bytes: row.get(4),
        })
        .collect();
    let mut trash = Vec::new();
    for row in q
        .query(
            concat!(
                "select name, (select count(*) from run r join experiment e on e.id = r.experiment where e.project = p.id), ",
                left!("deleted"),
                " from project p where deleted is not null order by deleted desc"
            ),
            &[&DAYS],
        )
        .await?
    {
        let name: String = row.get(0);
        trash.push(Entry {
            kind: "project",
            address: format!("p/{name}"),
            name,
            place: None,
            runs: row.get(1),
            days_left: row.get(2),
        });
    }
    for row in q
        .query(
            concat!(
                "select p.name, e.name, (select count(*) from run r where r.experiment = e.id), ",
                left!("e.deleted"),
                " from experiment e join project p on p.id = e.project \
                 where e.deleted is not null and p.deleted is null order by e.deleted desc"
            ),
            &[&DAYS],
        )
        .await?
    {
        let (project, name): (String, String) = (row.get(0), row.get(1));
        trash.push(Entry {
            kind: "experiment",
            address: format!("e/{project}/{name}"),
            name,
            place: Some(project),
            runs: row.get(2),
            days_left: row.get(3),
        });
    }
    for row in q
        .query(
            concat!(
                "select r.id, r.variant, p.name, e.name, ",
                left!("r.deleted"),
                " from run r join experiment e on e.id = r.experiment \
                 join project p on p.id = e.project where r.deleted is not null and e.deleted is null \
                 order by r.deleted desc, r.id limit 500"
            ),
            &[&DAYS],
        )
        .await?
    {
        let (id, variant, project, experiment): (String, String, String, String) =
            (row.get(0), row.get(1), row.get(2), row.get(3));
        trash.push(Entry {
            kind: "run",
            address: format!("r/{id}"),
            name: variant,
            place: Some(format!("{project}/{experiment}")),
            runs: 1,
            days_left: row.get(4),
        });
    }
    Ok(Storage {
        postgres_bytes: totals.get(0),
        file_bytes: totals.get(1),
        files: totals.get(2),
        nudge_bytes: NUDGE_BYTES,
        experiments,
        trash,
    })
}

#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Gone {
    pub runs: u64,
    pub experiments: u64,
    pub projects: u64,
    pub files: usize,
}

/// Removes for good what has been in the trash for `days` days or more: the objects first, then
/// the rows. With 0 days, everything in the trash. One batch; `more` says whether to call again.
pub async fn purge(db: &Db, store: Option<&Store>, days: i64) -> Result<(Gone, bool), Error> {
    purge_in(db, store, days, None).await
}

/// The same, kept to one project when one is named: so a test never touches another's trash.
pub async fn purge_in(
    db: &Db,
    store: Option<&Store>,
    days: i64,
    only: Option<&str>,
) -> Result<(Gone, bool), Error> {
    let mut guard = db.writer().await?;
    let conn = guard.as_mut().expect("connected");
    let mut q = Q::new(&conn.client, &mut conn.cache);
    let days = i32::try_from(days).unwrap_or(i32::MAX);
    let runs: Vec<String> = q
        .query(
            concat!(
                "select id from run where ",
                old!(),
                " and ($2::text is null or experiment in (select e.id from experiment e \
                 join project p on p.id = e.project where p.name = $2)) order by deleted limit 200"
            ),
            &[&days, &only],
        )
        .await?
        .iter()
        .map(|row| row.get(0))
        .collect();
    let more = runs.len() == BATCH;
    // Experiments and projects go once no run, and no experiment, is left in them.
    let experiments: Vec<i64> = match more {
        true => Vec::new(),
        false => q
            .query(
                concat!(
                    "select id from experiment e where ",
                    old!(),
                    " and not exists (select 1 from run r where r.experiment = e.id and not (r.id = any($2))) \
                     and ($3::text is null or project = (select id from project where name = $3))"
                ),
                &[&days, &runs, &only],
            )
            .await?
            .iter()
            .map(|row| row.get(0))
            .collect(),
    };
    let projects: Vec<i64> = match more {
        true => Vec::new(),
        false => q
            .query(
                concat!(
                    "select id from project p where ",
                    old!(),
                    " and not exists (select 1 from experiment e where e.project = p.id and not (e.id = any($2))) \
                     and ($3::text is null or name = $3)"
                ),
                &[&days, &experiments, &only],
            )
            .await?
            .iter()
            .map(|row| row.get(0))
            .collect(),
    };
    let files: Vec<i64> = q
        .query(
            "select id from file where run = any($1) or experiment = any($2) or project = any($3)",
            &[&runs, &experiments, &projects],
        )
        .await?
        .iter()
        .map(|row| row.get(0))
        .collect();
    if let Some(store) = store {
        for id in &files {
            store.delete(&format!("f/{id}")).await?;
        }
    }
    let mut gone = Gone {
        files: files.len(),
        ..Gone::default()
    };
    gone.runs = q
        .execute("delete from run where id = any($1)", &[&runs])
        .await?;
    q.execute(
        "delete from metric where experiment = any($1)",
        &[&experiments],
    )
    .await?;
    gone.experiments = q
        .execute("delete from experiment where id = any($1)", &[&experiments])
        .await?;
    gone.projects = q
        .execute("delete from project where id = any($1)", &[&projects])
        .await?;
    Ok((gone, more))
}

/// Empties the trash by hand: batches until nothing is left.
pub async fn empty(db: &Db, store: Option<&Store>) -> Result<Gone, Error> {
    let mut all = Gone::default();
    loop {
        let (gone, more) = purge(db, store, 0).await?;
        all.runs += gone.runs;
        all.experiments += gone.experiments;
        all.projects += gone.projects;
        all.files += gone.files;
        if !more {
            return Ok(all);
        }
    }
}

/// The storage bar: how much is stored against the nudge line. Red only past the line.
pub fn bar(total: i64) -> Markup {
    meter(total, true)
}

fn meter(total: i64, titled: bool) -> Markup {
    let share = (total as f64 / NUDGE_BYTES as f64 * 100.0).clamp(0.5, 100.0);
    html! {
        a.store.over[total >= NUDGE_BYTES] href="/storage" title="Storage" {
            span { @if titled { b { "Storage" } } span { (size(total)) " of " (size(NUDGE_BYTES)) } }
            i { i style=(format!("width:{share:.1}%")) {} }
        }
    }
}

pub fn view(s: &Storage) -> Markup {
    let things = s.trash.len();
    let detail = crate::lines::detail() as f64;
    let limits: [(&str, String); 14] = [
        ("a file", "20 MB".into()),
        ("files of a run", L::RUN_FILES.to_string()),
        ("files of a page", L::PAGE_FILES.to_string()),
        ("files of one run or page, together", "200 MB".into()),
        ("numbers of a run", L::NUMBERS.to_string()),
        ("curves of a run", L::CURVES.to_string()),
        (
            "points of a curve kept whole",
            crate::stats::num(detail * 2.0),
        ),
        (
            "then, each time it doubles",
            format!("{} stretches", crate::stats::num(detail)),
        ),
        ("distributions of a run", L::DISTS.to_string()),
        ("a batch of lines", "1 MB".into()),
        ("a page", "50,000 characters".into()),
        ("a note", format!("{} characters", L::NOTE)),
        ("days in the trash", DAYS.to_string()),
        ("the nudge line", size(NUDGE_BYTES)),
    ];
    html! {
        main.board {
            div {
                section.panel {
                    header { h2 { "Stored" } span.hint { "nothing is deleted by age; space comes back by emptying the trash" } }
                    (meter(s.total(), false))
                    div.kv {
                        div { span { "Postgres" } span { (size(s.postgres_bytes)) } }
                        div { span { "files, " (s.files) } span { (size(s.file_bytes)) } }
                    }
                }
                section.panel {
                    header { h2 { "By experiment" } span.hint { "largest first" } }
                    @if s.experiments.is_empty() { p.soft { "Nothing yet." } } @else {
                        div.scroll { table.stor {
                            thead { tr { th.l { "experiment" } th { "runs" } th { "files" } th { "points" } th { "together" } } }
                            tbody { @for e in &s.experiments {
                                tr {
                                    td.l { a href=(format!("/p/{}/{}", e.project, e.experiment)) { (e.experiment) } " " span.soft { (e.project) } }
                                    td { (e.runs) } td { (size(e.file_bytes)) } td { (size(e.point_bytes)) } td { (size(e.file_bytes + e.point_bytes)) }
                                }
                            } }
                        } }
                    }
                }
            }
            div {
                section.panel {
                    header { h2 { "Trash" } span.hint { @if things == 0 { "empty" } @else { (things) " to restore" } } }
                    @if things > 0 {
                        div.bin { @for entry in &s.trash {
                            form method="post" action=(format!("/edit/restore/{}", entry.address)) {
                                div {
                                    b title=(entry.name) { (entry.name) }
                                    span { (entry.kind) @if let Some(place) = &entry.place { " of " (place) } @if entry.kind != "run" { " · " (entry.runs) @if entry.runs == 1 { " run" } @else { " runs" } } " · " (entry.days_left) @if entry.days_left == 1 { " day left" } @else { " days left" } }
                                }
                                button.link { "Restore" }
                            }
                        } }
                        details.say {
                            summary { "Empty the trash" }
                            form method="post" action="/edit/empty" { button.link.del { "Remove all of it for good" } span.soft { "This cannot be undone." } }
                        }
                    }
                }
                section.panel {
                    header { h2 { "Limits" } span.hint { "what one thing may hold" } }
                    div.kv { @for (name, value) in &limits { div { span { (name) } span { (value) } } } }
                }
            }
        }
    }
}
