//! The minute pass: what alsoran does by itself, once a minute. It tells Telegram when runs
//! went silent and when an experiment went quiet, removes what has been in the trash for 30
//! days, and nudges once when storage crosses its line. Nothing a run sends waits on it.

use crate::db::{Db, Q};
use crate::files::{size, Store};
use crate::lines::Error;
use crate::model;
use crate::trash::{self, Gone};
use axum::body::Body;
use axum::http::{header, Request};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::{json, Value};
use std::time::Duration;

/// Where messages go: one bot, one chat.
pub struct Telegram {
    client: Client<HttpsConnector<HttpConnector>, Body>,
    address: String,
    chat: String,
}

impl Telegram {
    /// From ALSORAN_TELEGRAM_TOKEN and ALSORAN_TELEGRAM_CHAT. Neither set: no messages.
    pub fn from_env() -> Result<Option<Self>, String> {
        let get = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        match (get("ALSORAN_TELEGRAM_TOKEN"), get("ALSORAN_TELEGRAM_CHAT")) {
            (Some(token), Some(chat)) => {
                let url = get("ALSORAN_TELEGRAM_URL")
                    .unwrap_or_else(|| "https://api.telegram.org".into());
                Ok(Some(Self::new(&url, &token, &chat)))
            }
            (None, None) => Ok(None),
            _ => Err("ALSORAN_TELEGRAM_TOKEN and ALSORAN_TELEGRAM_CHAT go together".into()),
        }
    }

    pub fn new(url: &str, token: &str, chat: &str) -> Self {
        // The certificate roots are compiled in, so the image needs no certificate files.
        let https = hyper_rustls::HttpsConnectorBuilder::new()
            .with_webpki_roots()
            .https_or_http()
            .enable_http1()
            .build();
        Self {
            client: Client::builder(TokioExecutor::new()).build(https),
            address: format!("{}/bot{token}/sendMessage", url.trim_end_matches('/')),
            chat: chat.to_string(),
        }
    }

    /// One plain-text message. The words of a failure never hold the token.
    pub async fn send(&self, text: &str) -> Result<(), String> {
        let body = json!({"chat_id": self.chat, "text": text, "link_preview_options": {"is_disabled": true}});
        let request = Request::post(&self.address)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .map_err(|_| "the Telegram address is not an address".to_string())?;
        let answer = tokio::time::timeout(Duration::from_secs(10), self.client.request(request))
            .await
            .map_err(|_| "Telegram did not answer in 10 s".to_string())?
            .map_err(|_| "Telegram cannot be reached".to_string())?;
        match answer.status() {
            status if status.is_success() => Ok(()),
            status => Err(format!("Telegram refused the message: {status}")),
        }
    }
}

/// The pass's own numbers. A test turns them; the service runs on the defaults.
pub struct Rules {
    /// A silence or an ending older than this is not news, and is not told.
    pub news_seconds: f64,
    /// An experiment is quiet this long after its last run ended, with none running.
    pub quiet_seconds: f64,
    pub trash_days: i64,
    pub nudge_bytes: i64,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            news_seconds: 3600.0,
            quiet_seconds: 600.0,
            trash_days: trash::DAYS,
            nudge_bytes: trash::NUDGE_BYTES,
        }
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Done {
    /// Messages sent, by kind.
    pub silent: usize,
    pub quiet: usize,
    pub nudged: bool,
    pub gone: Gone,
}

/// "6 min", "2 h", "3 d".
fn span(seconds: f64) -> String {
    match seconds {
        s if s < 90.0 => format!("{s:.0} s"),
        s if s < 5400.0 => format!("{:.0} min", s / 60.0),
        s if s < 129_600.0 => format!("{:.0} h", s / 3600.0),
        s => format!("{:.0} d", s / 86400.0),
    }
}

fn link(own: Option<&str>, path: &str) -> String {
    own.map(|own| format!("\n{}{path}", own.trim_end_matches('/')))
        .unwrap_or_default()
}

/// One pass. Without Telegram only the trash is tended, and nothing is marked as told.
pub async fn pass(
    db: &Db,
    store: Option<&Store>,
    telegram: Option<&Telegram>,
    own: Option<&str>,
    rules: &Rules,
) -> Result<Done, Error> {
    let mut done = Done::default();
    if let Some(telegram) = telegram {
        done.silent = silent(db, telegram, own, rules).await?;
        done.quiet = quiet(db, telegram, own, rules).await?;
        done.nudged = nudge(db, telegram, own, rules).await?;
    }
    done.gone = trash::purge(db, store, rules.trash_days).await?.0;
    Ok(done)
}

/// Runs that went silent and were not told since their last sign of life: one message an experiment.
async fn silent(
    db: &Db,
    telegram: &Telegram,
    own: Option<&str>,
    rules: &Rules,
) -> Result<usize, Error> {
    let rows = {
        let mut guard = db.reader().await?;
        let conn = guard.as_mut().expect("connected");
        Q::new(&conn.client, &mut conn.cache)
            .query(
                concat!(
                    "select r.id, r.variant, r.repeat, p.name, e.name, extract(epoch from now() - r.last_seen)::float8 \
                     from run r join experiment e on e.id = r.experiment join project p on p.id = e.project \
                     where r.deleted is null and r.status = 'running' and (r.told is null or r.told < r.last_seen) \
                     and now() - r.last_seen > make_interval(secs => ",
                    window_sql!(),
                    ") and now() - r.last_seen < make_interval(secs => ",
                    window_sql!(),
                    " + $1::float8) order by p.name, e.name, r.started, r.id limit 300"
                ),
                &[&rules.news_seconds],
            )
            .await?
    };
    let mut sent = 0;
    let mut at = 0;
    while at < rows.len() {
        let (project, experiment): (String, String) = (rows[at].get(3), rows[at].get(4));
        let end = rows[at..]
            .iter()
            .position(|row| {
                row.get::<_, String>(3) != project || row.get::<_, String>(4) != experiment
            })
            .map_or(rows.len(), |n| at + n);
        let group = &rows[at..end];
        let mut text = match group.len() {
            1 => format!("Silent: a run of {project}/{experiment}"),
            n => format!("Silent: {n} runs of {project}/{experiment}"),
        };
        for row in group.iter().take(8) {
            let repeat: Option<Value> = row.get(2);
            let label = model::words(repeat.as_ref().filter(|r| !r.is_null()));
            let dot = if label.is_empty() { "" } else { " · " };
            text += &format!(
                "\n{}{dot}{label}, last heard {} ago",
                row.get::<_, String>(1),
                span(row.get(5))
            );
        }
        if group.len() > 8 {
            text += &format!("\nand {} more", group.len() - 8);
        }
        text += &link(own, &format!("/p/{project}/{experiment}"));
        telegram.send(&text).await?;
        let ids: Vec<String> = group.iter().map(|row| row.get(0)).collect();
        let mut guard = db.writer().await?;
        let conn = guard.as_mut().expect("connected");
        Q::new(&conn.client, &mut conn.cache)
            .execute("update run set told = now() where id = any($1)", &[&ids])
            .await?;
        sent += 1;
        at = end;
    }
    Ok(sent)
}

/// Experiments whose last run ended a while ago with none running: one summary each.
async fn quiet(
    db: &Db,
    telegram: &Telegram,
    own: Option<&str>,
    rules: &Rules,
) -> Result<usize, Error> {
    let rows = {
        let mut guard = db.reader().await?;
        let conn = guard.as_mut().expect("connected");
        Q::new(&conn.client, &mut conn.cache)
            .query(
                concat!(
                    "select p.name, e.name, e.id, count(*) filter (where t.s = 'finished'), \
                     count(*) filter (where t.s = 'failed'), count(*) filter (where t.s = 'silent') \
                     from (select r.experiment, r.ended, ",
                    status_sql!(),
                    " as s from run r where r.deleted is null) t \
                     join experiment e on e.id = t.experiment join project p on p.id = e.project \
                     where e.deleted is null and p.deleted is null group by p.name, e.name, e.id, e.quiet_told \
                     having count(*) filter (where t.s = 'running') = 0 \
                     and max(t.ended) <= now() - make_interval(secs => $1::float8) \
                     and max(t.ended) > now() - make_interval(secs => $1::float8 + $2::float8) \
                     and (e.quiet_told is null or e.quiet_told < max(t.ended)) order by p.name, e.name limit 100"
                ),
                &[&rules.quiet_seconds, &rules.news_seconds],
            )
            .await?
    };
    for row in &rows {
        let (project, experiment, id): (String, String, i64) = (row.get(0), row.get(1), row.get(2));
        let counts: [(i64, &str); 3] = [
            (row.get(3), "finished"),
            (row.get(4), "failed"),
            (row.get(5), "silent"),
        ];
        let said: Vec<String> = counts
            .iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, kind)| format!("{n} {kind}"))
            .collect();
        let text = format!(
            "Quiet: {project}/{experiment}\n{}{}",
            said.join(", "),
            link(own, &format!("/p/{project}/{experiment}"))
        );
        telegram.send(&text).await?;
        let mut guard = db.writer().await?;
        let conn = guard.as_mut().expect("connected");
        Q::new(&conn.client, &mut conn.cache)
            .execute(
                "update experiment set quiet_told = now() where id = $1",
                &[&id],
            )
            .await?;
    }
    Ok(rows.len())
}

/// One message when the total crosses the line. Back under it, the next crossing tells again.
async fn nudge(
    db: &Db,
    telegram: &Telegram,
    own: Option<&str>,
    rules: &Rules,
) -> Result<bool, Error> {
    let total = trash::total(db).await?;
    let over = total >= rules.nudge_bytes;
    let told = {
        let mut guard = db.reader().await?;
        let conn = guard.as_mut().expect("connected");
        Q::new(&conn.client, &mut conn.cache)
            .query_opt("select 1 from told where what = 'storage'", &[])
            .await?
            .is_some()
    };
    if over == told {
        return Ok(false);
    }
    if over {
        let text = format!(
            "Storage passed {}: {} now. Space comes back by emptying the trash.{}",
            size(rules.nudge_bytes),
            size(total),
            link(own, "/storage")
        );
        telegram.send(&text).await?;
    }
    let change = match over {
        true => "insert into told (what) values ('storage') on conflict do nothing",
        false => "delete from told where what = 'storage'",
    };
    let mut guard = db.writer().await?;
    let conn = guard.as_mut().expect("connected");
    Q::new(&conn.client, &mut conn.cache)
        .execute(change, &[])
        .await?;
    Ok(over)
}
