//! Files: figures, logs, a diff. Their bytes live in the object store (Garage, or anything
//! that speaks S3) and pass through alsoran in both directions as a stream; nothing is kept
//! in memory or on disk here, and no address of the store is ever handed out.

use crate::db::{Db, Q};
use crate::limits as L;
use crate::lines::Error;
use axum::body::Body;
use axum::http::{header, Request, Response, StatusCode};
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use serde::Serialize;
use std::time::Duration;

/// Who a file belongs to.
#[derive(Debug, Clone, PartialEq)]
pub enum Owner {
    Run(String),
    Experiment(i64),
    Project(i64),
}

impl Owner {
    /// The three owner columns of the file table; exactly one is set.
    fn columns(&self) -> (Option<&str>, Option<i64>, Option<i64>) {
        match self {
            Owner::Run(id) => (Some(id), None, None),
            Owner::Experiment(id) => (None, Some(*id), None),
            Owner::Project(id) => (None, None, Some(*id)),
        }
    }

    fn most_files(&self) -> i64 {
        if matches!(self, Owner::Run(_)) {
            L::RUN_FILES
        } else {
            L::PAGE_FILES
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FileRow {
    #[serde(skip)]
    pub id: i64,
    pub path: String,
    pub bytes: i64,
    pub kind: String,
    /// Sent by the run itself: it goes only with its run.
    pub by_run: bool,
}

impl FileRow {
    pub fn is_image(&self) -> bool {
        self.kind.starts_with("image/")
    }
}

/// Why a file was not taken.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// No such run, experiment, project or file.
    Missing,
    /// It breaks a rule; the words say which.
    Rule(StatusCode, String),
    /// No file store is set, or it did not answer.
    Store(String),
}

/// Static SQL with the owner clause spliced in: the three owner columns, one of them set.
macro_rules! const_format_owner {
    ($before:literal, $after:literal) => {
        concat!(
            $before,
            "run is not distinct from $1 and experiment is not distinct from $2 and project is not distinct from $3",
            $after
        )
    };
}

/// The object store, and the one HTTP client that talks to it.
pub struct Store {
    bucket: Bucket,
    credentials: Credentials,
    client: Client<HttpConnector, Body>,
    /// One upload at a time: the count and size rules are checked and applied without a race.
    turn: tokio::sync::Mutex<()>,
}

impl Store {
    /// From ALSORAN_S3_URL, _BUCKET, _KEY, _SECRET and _REGION ("garage" unless set).
    pub fn from_env() -> Result<Option<Self>, String> {
        let get = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let Some(url) = get("ALSORAN_S3_URL") else {
            return Ok(None);
        };
        let (Some(bucket), Some(key), Some(secret)) = (
            get("ALSORAN_S3_BUCKET"),
            get("ALSORAN_S3_KEY"),
            get("ALSORAN_S3_SECRET"),
        ) else {
            return Err("ALSORAN_S3_URL is set, so ALSORAN_S3_BUCKET, ALSORAN_S3_KEY and ALSORAN_S3_SECRET must be too".into());
        };
        Self::new(
            &url,
            &bucket,
            &get("ALSORAN_S3_REGION").unwrap_or_else(|| "garage".into()),
            &key,
            &secret,
        )
        .map(Some)
    }

    pub fn new(
        url: &str,
        bucket: &str,
        region: &str,
        key: &str,
        secret: &str,
    ) -> Result<Self, String> {
        if !url.starts_with("http://") {
            return Err(format!("the file store's address must start with http:// (it is {url:?}); alsoran reaches it inside the cluster"));
        }
        let endpoint = url.parse().map_err(|error| {
            format!("the file store's address {url:?} is not an address: {error}")
        })?;
        let bucket = Bucket::new(
            endpoint,
            UrlStyle::Path,
            bucket.to_string(),
            region.to_string(),
        )
        .map_err(|error| format!("the file store's bucket: {error}"))?;
        Ok(Self {
            bucket,
            credentials: Credentials::new(key, secret),
            client: Client::builder(TokioExecutor::new()).build_http(),
            turn: tokio::sync::Mutex::new(()),
        })
    }

    async fn send(&self, request: Request<Body>, wait: Duration) -> Result<Response<Body>, String> {
        match tokio::time::timeout(wait, self.client.request(request)).await {
            Ok(Ok(answer)) => Ok(answer.map(Body::new)),
            Ok(Err(error)) => Err(format!("the file store did not answer: {error}")),
            Err(_) => Err("the file store took too long".into()),
        }
    }

    /// Stores a stream of known length under a key.
    async fn put(&self, key: &str, body: Body, length: u64) -> Result<(), String> {
        let url = self
            .bucket
            .put_object(Some(&self.credentials), key)
            .sign(Duration::from_secs(300));
        let request = Request::put(url.as_str())
            .header(header::CONTENT_LENGTH, length)
            .body(body)
            .map_err(|error| error.to_string())?;
        let answer = self.send(request, Duration::from_secs(300)).await?;
        if answer.status().is_success() {
            Ok(())
        } else {
            Err(format!(
                "the file store answered {} to a write",
                answer.status()
            ))
        }
    }

    async fn get(&self, key: &str) -> Result<Response<Body>, String> {
        let url = self
            .bucket
            .get_object(Some(&self.credentials), key)
            .sign(Duration::from_secs(60));
        let request = Request::get(url.as_str())
            .body(Body::empty())
            .map_err(|error| error.to_string())?;
        self.send(request, Duration::from_secs(20)).await
    }

    pub async fn delete(&self, key: &str) -> Result<(), String> {
        let url = self
            .bucket
            .delete_object(Some(&self.credentials), key)
            .sign(Duration::from_secs(60));
        let request = Request::delete(url.as_str())
            .body(Body::empty())
            .map_err(|error| error.to_string())?;
        self.send(request, Duration::from_secs(20)).await.map(drop)
    }

    /// One round trip that proves the address, the bucket and the keys, for the start-up log.
    pub async fn check(&self) -> Result<(), String> {
        let answer = self.get("f/0").await?;
        match answer.status().as_u16() {
            200 | 404 => Ok(()),
            status => Err(format!(
                "the file store answered {status}: check the bucket and the keys"
            )),
        }
    }
}

/// A file's path inside its owner: no way up, no way out, nothing a terminal would choke on.
pub fn clean(path: &str) -> Option<String> {
    let fine = !path.is_empty()
        && path.len() <= L::FILE_PATH
        && !path.contains(['\\', '\0'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && part.trim() == part);
    fine.then(|| path.to_string())
}

/// What a file is served as, by its ending. Nothing is ever served as a web page.
pub fn kind(path: &str) -> &'static str {
    let ending = path
        .rsplit_once('.')
        .map_or("", |(_, ending)| ending)
        .to_ascii_lowercase();
    match ending.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" | "csv" | "tsv" | "txt" | "log" | "md" | "patch" | "diff" | "yaml" | "yml"
        | "toml" | "ndjson" | "jsonl" | "html" | "htm" | "xml" | "py" | "rs" | "sh" | "gleam"
        | "erl" | "ml" | "zig" | "sql" | "ini" | "cfg" | "tex" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn owner_exists(q: &mut Q<'_, tokio_postgres::Client>, owner: &Owner) -> Result<bool, Error> {
    let found = match owner {
        Owner::Run(id) => {
            q.query_opt("select 1 from run where id = $1 and deleted is null", &[id])
                .await?
        }
        Owner::Experiment(id) => {
            q.query_opt(
                "select 1 from experiment where id = $1 and deleted is null",
                &[id],
            )
            .await?
        }
        Owner::Project(id) => {
            q.query_opt(
                "select 1 from project where id = $1 and deleted is null",
                &[id],
            )
            .await?
        }
    };
    Ok(found.is_some())
}

/// Finds who an address names. `parts` is ("r", [run]) or ("e", [project, experiment]) or ("p", [project]).
pub async fn owner(db: &Db, kind: &str, parts: &[&str]) -> Result<Option<Owner>, Error> {
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let mut q = Q::new(&conn.client, &mut conn.cache);
    Ok(match (kind, parts) {
        ("r", [id]) => q
            .query_opt(
                "select id from run where id = $1 and deleted is null",
                &[id],
            )
            .await?
            .map(|row| Owner::Run(row.get(0))),
        ("e", [project, experiment]) => q
            .query_opt(
                "select e.id from experiment e join project p on p.id = e.project \
                 where p.name = $1 and e.name = $2 and e.deleted is null and p.deleted is null",
                &[project, experiment],
            )
            .await?
            .map(|row| Owner::Experiment(row.get(0))),
        ("p", [project]) => q
            .query_opt(
                "select id from project where name = $1 and deleted is null",
                &[project],
            )
            .await?
            .map(|row| Owner::Project(row.get(0))),
        _ => None,
    })
}

pub async fn list(db: &Db, owner: &Owner) -> Result<Vec<FileRow>, Error> {
    let (run, experiment, project) = owner.columns();
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let rows = Q::new(&conn.client, &mut conn.cache)
        .query(
            const_format_owner!(
                "select id, path, bytes, kind, by_run from file where ",
                " order by path"
            ),
            &[&run, &experiment, &project],
        )
        .await?;
    Ok(rows.iter().map(row).collect())
}

fn row(r: &tokio_postgres::Row) -> FileRow {
    FileRow {
        id: r.get(0),
        path: r.get(1),
        bytes: r.get(2),
        kind: r.get(3),
        by_run: r.get(4),
    }
}

/// Stores a file. `by_run`: the run itself sent it, so it cannot be removed by hand.
pub async fn put(
    db: &Db,
    store: Option<&Store>,
    owner: &Owner,
    path: &str,
    length: Option<u64>,
    body: Body,
    by_run: bool,
) -> Result<FileRow, Refusal> {
    let rule = |status, words: String| Refusal::Rule(status, words);
    let store = store.ok_or_else(|| Refusal::Store("no file store is set".into()))?;
    let Some(path) = clean(path) else {
        let words = format!("a file's path is at most {} characters, with no \"..\", no backslash and no empty part", L::FILE_PATH);
        return Err(rule(StatusCode::UNPROCESSABLE_ENTITY, words));
    };
    let Some(length) = length else {
        return Err(rule(
            StatusCode::LENGTH_REQUIRED,
            "say how long the file is: send Content-Length".into(),
        ));
    };
    if length > L::FILE_BYTES {
        let words = format!("the file is {length} bytes; the limit is {}", L::FILE_BYTES);
        return Err(rule(StatusCode::PAYLOAD_TOO_LARGE, words));
    }
    let fault = |error: Error| Refusal::Store(error.to_string());
    let (run, experiment, project) = owner.columns();
    let _turn = store.turn.lock().await;

    // Count and weigh what the owner already holds, the file being replaced aside.
    let (id, fresh) = {
        let mut guard = db.writer().await.map_err(|e| fault(e.into()))?;
        let conn = guard.as_mut().expect("connected");
        let mut q = Q::new(&conn.client, &mut conn.cache);
        if !owner_exists(&mut q, owner).await.map_err(fault)? {
            return Err(Refusal::Missing);
        }
        let held = q
            .query_one(
                const_format_owner!("select count(*), coalesce(sum(bytes), 0)::bigint, max(id) filter (where path = $4), coalesce(max(bytes) filter (where path = $4), 0), coalesce(bool_or(by_run) filter (where path = $4), false) from file where ", ""),
                &[&run, &experiment, &project, &path],
            )
            .await
            .map_err(|e| fault(e.into()))?;
        let (count, bytes, old, old_bytes): (i64, i64, Option<i64>, i64) =
            (held.get(0), held.get(1), held.get(2), held.get(3));
        // What a run sent is a fact of that run: a file added by hand does not take its place.
        if held.get::<_, bool>(4) && !by_run {
            let words = "the run sent a file by that name, and it goes only with its run".into();
            return Err(rule(StatusCode::CONFLICT, words));
        }
        if old.is_none() && count >= owner.most_files() {
            let words = format!(
                "it already holds {count} files; the limit is {}",
                owner.most_files()
            );
            return Err(rule(StatusCode::UNPROCESSABLE_ENTITY, words));
        }
        if bytes - old_bytes + length as i64 > L::OWNER_BYTES {
            let words = format!(
                "its files would weigh {} bytes; the limit is {}",
                bytes - old_bytes + length as i64,
                L::OWNER_BYTES
            );
            return Err(rule(StatusCode::UNPROCESSABLE_ENTITY, words));
        }
        match old {
            Some(id) => (id, false),
            None => {
                let id: i64 = q
                    .query_one("select nextval(pg_get_serial_sequence('file', 'id'))", &[])
                    .await
                    .map_err(|e| fault(e.into()))?
                    .get(0);
                (id, true)
            }
        }
    };

    // The bytes first: a row never names an object that is not there.
    store
        .put(&format!("f/{id}"), body, length)
        .await
        .map_err(Refusal::Store)?;

    let mut guard = db.writer().await.map_err(|e| fault(e.into()))?;
    let conn = guard.as_mut().expect("connected");
    let mut q = Q::new(&conn.client, &mut conn.cache);
    let (bytes, kind) = (length as i64, kind(&path));
    let written = if fresh {
        q.execute(
            "insert into file (id, run, experiment, project, path, bytes, kind, by_run) values ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[&id, &run, &experiment, &project, &path, &bytes, &kind, &by_run],
        )
        .await
    } else {
        q.execute(
            "update file set bytes = $2, kind = $3, by_run = $4, created = now() where id = $1",
            &[&id, &bytes, &kind, &by_run],
        )
        .await
    };
    written.map_err(|e| fault(e.into()))?;
    if let Owner::Run(run) = owner {
        // A file is a sign of life too.
        let _ = q
            .execute("update run set last_seen = now() where id = $1", &[run])
            .await;
    }
    Ok(FileRow {
        id,
        path,
        bytes,
        kind: kind.to_string(),
        by_run,
    })
}

async fn find(db: &Db, owner: &Owner, path: &str) -> Result<Option<FileRow>, Error> {
    let (run, experiment, project) = owner.columns();
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let found = Q::new(&conn.client, &mut conn.cache)
        .query_opt(
            const_format_owner!(
                "select id, path, bytes, kind, by_run from file where path = $4 and ",
                ""
            ),
            &[&run, &experiment, &project, &path],
        )
        .await?;
    Ok(found.as_ref().map(row))
}

/// A file as a response: streamed from the store, typed by alsoran, and unable to run anything.
pub async fn get(
    db: &Db,
    store: Option<&Store>,
    owner: &Owner,
    path: &str,
) -> Result<Response<Body>, Refusal> {
    let store = store.ok_or_else(|| Refusal::Store("no file store is set".into()))?;
    let file = find(db, owner, path)
        .await
        .map_err(|e| Refusal::Store(e.to_string()))?
        .ok_or(Refusal::Missing)?;
    let answer = store
        .get(&format!("f/{}", file.id))
        .await
        .map_err(Refusal::Store)?;
    if !answer.status().is_success() {
        return Err(Refusal::Store(format!(
            "the file store answered {} to a read",
            answer.status()
        )));
    }
    let name = file
        .path
        .rsplit('/')
        .next()
        .unwrap_or("file")
        .replace(['"', '\\'], "_");
    // Images and text open in place. Everything else is a download.
    let place = if file.is_image() || file.kind.starts_with("text/") {
        "inline"
    } else {
        "attachment"
    };
    Response::builder()
        .header(header::CONTENT_TYPE, &file.kind)
        .header(header::CONTENT_LENGTH, file.bytes)
        .header(
            header::CONTENT_DISPOSITION,
            format!("{place}; filename=\"{name}\""),
        )
        // Whatever is in the file, the browser may not run it or let it load anything.
        .header(
            header::CONTENT_SECURITY_POLICY,
            "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data:",
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "private, max-age=60")
        .body(answer.into_body())
        .map_err(|error| Refusal::Store(error.to_string()))
}

/// Removes a file added by hand. A file its run sent goes only with its run.
pub async fn remove(
    db: &Db,
    store: Option<&Store>,
    owner: &Owner,
    path: &str,
) -> Result<(), Refusal> {
    let store = store.ok_or_else(|| Refusal::Store("no file store is set".into()))?;
    let fault = |error: Error| Refusal::Store(error.to_string());
    let file = find(db, owner, path)
        .await
        .map_err(fault)?
        .ok_or(Refusal::Missing)?;
    if file.by_run {
        return Err(Refusal::Rule(
            StatusCode::CONFLICT,
            "the run sent this file; it goes only with its run".into(),
        ));
    }
    let _turn = store.turn.lock().await;
    {
        let mut guard = db.writer().await.map_err(|e| fault(e.into()))?;
        let conn = guard.as_mut().expect("connected");
        Q::new(&conn.client, &mut conn.cache)
            .execute("delete from file where id = $1", &[&file.id])
            .await
            .map_err(|e| fault(e.into()))?;
    }
    // The row is gone, so the file is gone for every screen. An object left behind by a
    // store that is away is only lost space.
    let _ = store.delete(&format!("f/{}", file.id)).await;
    Ok(())
}

/// "412 KB", "3.1 MB".
pub fn size(bytes: i64) -> String {
    match bytes {
        b if b < 1000 => format!("{b} B"),
        b if b < 1_000_000 => format!("{} KB", (b + 500) / 1000),
        b if b < 1_000_000_000 => format!("{:.1} MB", b as f64 / 1e6),
        b => format!("{:.1} GB", b as f64 / 1e9),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_cannot_climb_out() {
        for good in [
            "by_task.png",
            "figures/by task.png",
            "a/b/c.txt",
            "diff.patch",
            "é.svg",
        ] {
            assert_eq!(clean(good).as_deref(), Some(good));
        }
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            "a//b",
            "a/",
            "a\\b",
            "a\nb",
            " x",
            "./x",
            &"x".repeat(201),
        ] {
            assert_eq!(clean(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn nothing_is_served_as_a_web_page() {
        assert_eq!(kind("plot.PNG"), "image/png");
        assert_eq!(kind("fig.svg"), "image/svg+xml");
        assert_eq!(kind("page.html"), "text/plain; charset=utf-8");
        assert_eq!(kind("diff.patch"), "text/plain; charset=utf-8");
        assert_eq!(kind("model.bin"), "application/octet-stream");
        assert_eq!(kind("noending"), "application/octet-stream");
        assert_eq!(
            (size(412), size(412_000), size(3_140_000)),
            ("412 B".into(), "412 KB".into(), "3.1 MB".into())
        );
    }
}
