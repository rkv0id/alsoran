//! alsoran: a very light experiment tracker for a homelab.

/// How long a running run may say nothing before it reads as silent, in seconds: five minutes
/// unless it set its own window. With beats turned off, a day at least.
macro_rules! window_sql {
    () => {
        "(case when r.beats then coalesce(r.silent_after, 300) \
         else greatest(coalesce(r.silent_after, 0), 86400) end)::float8"
    };
}

/// A run's state as a screen shows it. Silence is never stored: it is worked out here.
macro_rules! status_sql {
    () => {
        concat!(
            "case when r.status = 'running' and now() - r.last_seen > make_interval(secs => ",
            window_sql!(),
            ") then 'silent' else r.status end"
        )
    };
}

pub mod assets;
pub mod board;
pub mod chart;
pub mod compare;
pub mod db;
pub mod dist;
pub mod edit;
pub mod files;
pub mod limits;
pub mod lines;
pub mod model;
pub mod page;
pub mod pass;
pub mod read;
pub mod search;
pub mod skin;
pub mod stats;
pub mod trash;
pub mod view;

use axum::extract::{DefaultBodyLimit, Form, Multipart, Path, Query, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use db::Db;
use edit::Outcome;
use files::{Owner, Refusal};
use lines::Error;
use model::Ask;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use view::{Field, Frame};

/// What the service runs with.
pub struct App {
    pub db: Arc<Db>,
    /// The time zone the screens write times in, as Postgres names it: "Europe/Amsterdam".
    pub zone: String,
    /// The object store for files. Without one, everything else works and files are off.
    pub store: Option<files::Store>,
}

type Shared = State<Arc<App>>;
type FormBody = Form<HashMap<String, String>>;

pub fn app(app: Arc<App>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/lines", post(post_lines))
        .route(
            "/api/p/{project}",
            patch(patch_project).delete(trash_project),
        )
        .route(
            "/api/p/{project}/{experiment}",
            patch(patch_experiment).delete(trash_experiment),
        )
        .route("/api/runs/{id}", patch(patch_run).delete(trash_run))
        .route("/api/restore/{kind}/{*rest}", post(api_restore))
        .route("/api/trash", delete(api_empty))
        .route("/storage", get(storage_screen))
        .route("/storage.json", get(storage_json))
        .route("/edit/trash/{kind}/{*rest}", post(edit_trash))
        .route("/edit/restore/{kind}/{*rest}", post(edit_restore))
        .route("/edit/empty", post(edit_empty))
        .route("/api/kit.css", get(assets::kit))
        .route("/", get(board))
        .route("/.json", get(board_json))
        .route("/p/{project}", get(project))
        .route("/p/{project}/{experiment}", get(experiment))
        .route("/r/{file}", get(run))
        .route("/compare", get(compare_screen))
        .route("/compare.json", get(compare_json))
        .route("/edit/p/{project}", get(edit_project).post(save_project))
        .route(
            "/edit/p/{project}/{experiment}",
            get(edit_experiment).post(save_experiment),
        )
        .route(
            "/edit/p/{project}/{experiment}/baseline",
            post(save_baseline),
        )
        .route("/edit/r/{id}", get(edit_run).post(save_run))
        .route("/edit/r/{id}/aside", post(save_aside))
        .route(
            "/files/{kind}/{*rest}",
            get(file_get).put(file_put).delete(file_delete),
        )
        .route(
            "/edit/files/{kind}/{*rest}",
            post(file_upload).layer(DefaultBodyLimit::max(
                limits::FILE_BYTES as usize + 1024 * 1024,
            )),
        )
        .route(
            "/edit/unfile/{kind}/{*rest}",
            get(file_unfile_ask).post(file_unfile),
        )
        .route("/a/{file}", get(assets::asset))
        .route("/skin", get(set_skin))
        .route("/favicon.svg", get(assets::favicon))
        .route("/manifest.webmanifest", get(assets::manifest))
        .fallback(|look: skin::Look| async move { missing_in(&look) })
        .layer(middleware::from_fn(own_origin))
        .layer(DefaultBodyLimit::max(limits::BATCH_BYTES))
        .layer(middleware::from_fn(mend))
        .with_state(app)
}

/// A request whose code panics answers 500, and the service goes on: the panic is caught
/// here, around each request, instead of ending the process.
pub async fn mend(request: Request, next: Next) -> Response {
    let path = request.uri().path().to_string();
    let (skin, font) = skin::read(request.headers());
    let board = skin::read_board(request.headers());
    let here = skin::safe_back(request.uri().path_and_query().map(|pq| pq.as_str())).to_string();
    match Caught(Box::pin(next.run(request))).await {
        Ok(response) => response,
        Err(_) => {
            eprintln!("alsoran: {path} broke; the service goes on");
            let words = "Something broke here. alsoran is still up.";
            if path.starts_with("/api/") {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": words })),
                )
                    .into_response()
            } else {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    view::broken_page_in(words, skin, font, board, &here),
                )
                    .into_response()
            }
        }
    }
}

/// A future whose panic comes back as an error instead of unwinding further.
pub struct Caught<'a, T>(pub std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>);

impl<T> std::future::Future for Caught<'_, T> {
    type Output = std::thread::Result<T>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        use std::task::Poll;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.0.as_mut().poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(value)) => Poll::Ready(Ok(value)),
            Err(panic) => Poll::Ready(Err(panic)),
        }
    }
}

/// A browser says where a request comes from. A change is taken only when that is alsoran
/// itself, so no other site a browser has open can write here. Clients that are not browsers
/// send no origin and pass.
async fn own_origin(request: Request, next: Next) -> Response {
    let foreign = {
        let header = |name| {
            request
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
        };
        foreign_for(
            request.method(),
            header(header::ORIGIN),
            header(header::HOST),
            OWN_URL.get().map(String::as_str),
        )
    };
    if foreign {
        return (
            StatusCode::FORBIDDEN,
            "refused: this request comes from another site\n",
        )
            .into_response();
    }
    next.run(request).await
}

/// alsoran's own address, when it is set (ALSORAN_OWN_URL). Behind a proxy the Host a request
/// carries may not be the name the browser used; the own address is.
pub static OWN_URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The Grafana address pattern, when it is set (ALSORAN_GRAFANA_URL). A run links to it with
/// `{host}`, `{from}` and `{to}` filled in.
pub static GRAFANA_URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// A run's link into Grafana: the pattern with the run's host and its time window, a minute
/// wider on each side, in milliseconds as Grafana reads them. A run still going ends at `now`.
/// None when the pattern asks for a host the run did not send.
pub fn grafana_link(
    pattern: &str,
    host: Option<&str>,
    started: f64,
    ended: Option<f64>,
) -> Option<String> {
    if pattern.contains("{host}") && host.is_none_or(str::is_empty) {
        return None;
    }
    let from = ((started - 60.0) * 1000.0).max(0.0) as u64;
    let to = match ended {
        Some(ended) => (((ended + 60.0) * 1000.0) as u64).to_string(),
        None => "now".to_string(),
    };
    Some(
        pattern
            .replace(
                "{host}",
                &page::encode(host.unwrap_or_default()).replace('/', "%2F"),
            )
            .replace("{from}", &from.to_string())
            .replace("{to}", &to),
    )
}

/// True for a request that changes something and says it comes from somewhere else.
pub fn foreign(method: &Method, origin: Option<&str>, host: Option<&str>) -> bool {
    foreign_for(method, origin, host, None)
}

/// The same, with alsoran's own address counted as home too.
pub fn foreign_for(
    method: &Method,
    origin: Option<&str>,
    host: Option<&str>,
    own: Option<&str>,
) -> bool {
    let changes = !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS);
    let name = |url: &str| -> String {
        let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
        rest.split('/').next().unwrap_or(rest).to_string()
    };
    let origin = origin.map(name);
    let home = origin == host.map(str::to_string) || (own.is_some() && origin == own.map(name));
    changes && origin.is_some() && !home
}

async fn post_lines(State(app): Shared, body: String) -> Response {
    match lines::apply_batch(&app.db, &body).await {
        Ok(answer) => Json(answer).into_response(),
        Err(error) => unavailable(&*error),
    }
}

// ---- changes over the API

fn answered(outcome: Result<Outcome, Error>) -> Response {
    match outcome {
        Ok(Outcome::Done) => Json(json!({"ok": true})).into_response(),
        Ok(Outcome::Missing) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "nothing by that name"})),
        )
            .into_response(),
        Ok(Outcome::Refused(words)) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": words})),
        )
            .into_response(),
        Err(error) => unavailable(&*error),
    }
}

fn fields(body: Value) -> Result<serde_json::Map<String, Value>, Response> {
    match body {
        Value::Object(fields) => Ok(fields),
        _ => Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": "send a JSON object of fields"})),
        )
            .into_response()),
    }
}

async fn patch_project(
    State(app): Shared,
    Path(project): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    match fields(body) {
        Ok(body) => answered(edit::project(&app.db, &project, &body).await),
        Err(refusal) => refusal,
    }
}

async fn patch_experiment(
    State(app): Shared,
    Path((project, experiment)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Response {
    match fields(body) {
        Ok(body) => answered(edit::experiment(&app.db, &project, &experiment, &body).await),
        Err(refusal) => refusal,
    }
}

async fn patch_run(
    State(app): Shared,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    match fields(body) {
        Ok(body) => answered(edit::run(&app.db, &id, &body).await),
        Err(refusal) => refusal,
    }
}

async fn trash_project(State(app): Shared, Path(project): Path<String>) -> Response {
    answered(trash::trash(&app.db, &trash::Item::Project(&project)).await)
}

async fn trash_experiment(
    State(app): Shared,
    Path((project, experiment)): Path<(String, String)>,
) -> Response {
    answered(trash::trash(&app.db, &trash::Item::Experiment(&project, &experiment)).await)
}

async fn trash_run(State(app): Shared, Path(id): Path<String>) -> Response {
    answered(trash::trash(&app.db, &trash::Item::Run(&id)).await)
}

async fn api_restore(State(app): Shared, Path((kind, rest)): Path<(String, String)>) -> Response {
    let parts: Vec<&str> = rest.split('/').collect();
    match trash::Item::from(&kind, &parts) {
        Some(item) => answered(trash::restore(&app.db, &item).await),
        None => answered(Ok(Outcome::Missing)),
    }
}

async fn api_empty(State(app): Shared) -> Response {
    shown(
        trash::empty(&app.db, app.store.as_ref())
            .await
            .map(|gone| Json(gone).into_response()),
    )
}

async fn set_skin(Query(choice): Query<skin::Choice>) -> Response {
    skin::respond(&choice)
}

async fn storage_screen(State(app): Shared, look: skin::Look) -> Response {
    let found = async {
        let stored = trash::storage(&app.db).await?;
        let path = vec![("storage".to_string(), String::new())];
        let frame = frame(&app, &look, "Storage", path, false, false).await?;
        Ok(view::page(&frame, trash::view(&stored)).into_response())
    };
    shown(found.await)
}

async fn storage_json(State(app): Shared) -> Response {
    shown(
        trash::storage(&app.db)
            .await
            .map(|stored| Json(stored).into_response()),
    )
}

/// The trash button of an editor. It leads back to where the thing was listed.
async fn edit_trash(
    State(app): Shared,
    Path((kind, rest)): Path<(String, String)>,
    look: skin::Look,
) -> Response {
    let work = async {
        let parts: Vec<&str> = rest.split('/').collect();
        let Some(item) = trash::Item::from(&kind, &parts) else {
            return Ok(missing_in(&look));
        };
        let back = match &item {
            trash::Item::Project(_) => "/".to_string(),
            trash::Item::Experiment(project, _) => format!("/p/{project}"),
            trash::Item::Run(id) => match read::run_json(&app.db, id).await? {
                Some(run) => format!(
                    "/p/{}/{}",
                    run["project"].as_str().unwrap_or_default(),
                    run["experiment"].as_str().unwrap_or_default()
                ),
                None => return Ok(missing_in(&look)),
            },
        };
        Ok(match trash::trash(&app.db, &item).await? {
            Outcome::Missing => missing_in(&look),
            _ => Redirect::to(&back).into_response(),
        })
    };
    shown(work.await)
}

async fn edit_restore(
    State(app): Shared,
    Path((kind, rest)): Path<(String, String)>,
    mut look: skin::Look,
) -> Response {
    look.here = "/storage".into();
    let work = async {
        let parts: Vec<&str> = rest.split('/').collect();
        let Some(item) = trash::Item::from(&kind, &parts) else {
            return Ok(missing_in(&look));
        };
        Ok(match trash::restore(&app.db, &item).await? {
            Outcome::Done => Redirect::to("/storage").into_response(),
            Outcome::Missing => missing_in(&look),
            Outcome::Refused(words) => {
                let frame = frame(&app, &look, "Not restored", Vec::new(), false, false).await?;
                let body = view::page(&frame, view::notice(&words, "/storage"));
                (StatusCode::UNPROCESSABLE_ENTITY, body).into_response()
            }
        })
    };
    shown(work.await)
}

async fn edit_empty(State(app): Shared) -> Response {
    shown(
        trash::empty(&app.db, app.store.as_ref())
            .await
            .map(|_| Redirect::to("/storage").into_response()),
    )
}

// ---- screens

async fn frame(
    app: &App,
    look: &skin::Look,
    title: &str,
    path: Vec<(String, String)>,
    refresh: bool,
    hover: bool,
) -> Result<Frame, Error> {
    Ok(Frame {
        title: title.to_string(),
        path,
        live: model::live(&app.db).await?,
        refresh,
        hover,
        skin: look.skin,
        font: look.font,
        board: look.board,
        here: look.here.clone(),
    })
}

async fn board(State(app): Shared, look: skin::Look) -> Response {
    let found = async {
        let mut board = board::board(&app.db).await?;
        board.stored_bytes = trash::total(&app.db).await?;
        let frame = frame(
            &app,
            &look,
            "Board",
            Vec::new(),
            !board.live.is_empty(),
            false,
        )
        .await?;
        Ok(view::page(&frame, view::board_in(&board, look.board)).into_response())
    };
    shown(found.await)
}

async fn board_json(State(app): Shared) -> Response {
    shown(
        board::board(&app.db)
            .await
            .map(|board| Json(board).into_response()),
    )
}

async fn project(State(app): Shared, Path(file): Path<String>, look: skin::Look) -> Response {
    let (name, json) = file
        .strip_suffix(".json")
        .map_or((file.as_str(), false), |n| (n, true));
    let found = async {
        let Some(found) = board::project(&app.db, name).await? else {
            return Ok(missing_in(&look));
        };
        let held = files_of(&app, "p", &[name]).await?;
        if json {
            let mut found = serde_json::to_value(&found)?;
            found["files"] = json!(held);
            return Ok(Json(found).into_response());
        }
        let files = view::Files {
            address: format!("p/{name}"),
            files: &held,
            store: app.store.is_some(),
        };
        let running = found.experiments.iter().any(|e| e.running > 0);
        let frame = frame(
            &app,
            &look,
            name,
            vec![(name.to_string(), format!("/p/{name}"))],
            running,
            false,
        )
        .await?;
        Ok(view::page(&frame, view::project(&found, &files)).into_response())
    };
    shown(found.await)
}

async fn experiment(
    State(app): Shared,
    Path((project, file)): Path<(String, String)>,
    Query(ask): Query<Ask>,
    look: skin::Look,
) -> Response {
    let (name, kind) = match (file.strip_suffix(".json"), file.strip_suffix(".md")) {
        (Some(name), _) => (name, "json"),
        (_, Some(name)) => (name, "md"),
        _ => (file.as_str(), "html"),
    };
    let found = async {
        let Some(found) = model::experiment(&app.db, &app.zone, &project, name, &ask).await? else {
            return Ok(missing_in(&look));
        };
        let held = files_of(&app, "e", &[&project, name]).await?;
        match kind {
            "json" => {
                let mut found = serde_json::to_value(&found)?;
                found["files"] = json!(held);
                return Ok(Json(found).into_response());
            }
            "md" => {
                let headers = [(header::CONTENT_TYPE, "text/markdown; charset=utf-8")];
                return Ok((headers, view::markdown(&found)).into_response());
            }
            _ => {}
        }
        let title = found
            .title
            .clone()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| found.name.clone());
        let path = vec![
            (project.clone(), format!("/p/{project}")),
            (found.name.clone(), format!("/p/{project}/{name}")),
        ];
        let frame = frame(
            &app,
            &look,
            &title,
            path,
            found.counts.running > 0,
            found.chart.is_some() || found.runs.iter().any(|run| !run.settings.is_empty()),
        )
        .await?;
        let files = view::Files {
            address: format!("e/{project}/{name}"),
            files: &held,
            store: app.store.is_some(),
        };
        Ok(view::page(&frame, view::experiment(&found, &ask, &files)).into_response())
    };
    shown(found.await)
}

/// A run's place in the top bar: its project, its experiment, then its own words.
fn run_path(found: &Value, id: &str) -> (String, Vec<(String, String)>) {
    let text = |key: &str| found[key].as_str().unwrap_or_default().to_string();
    let (project, experiment) = (text("project"), text("experiment"));
    let label = [
        text("variant"),
        model::words(Some(&found["repeat"]).filter(|r| !r.is_null())),
    ];
    let label = label
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let path = vec![
        (project.clone(), format!("/p/{project}")),
        (experiment.clone(), format!("/p/{project}/{experiment}")),
        (label.clone(), format!("/r/{id}")),
    ];
    (label, path)
}

async fn run(
    State(app): Shared,
    Path(file): Path<String>,
    Query(pairs): Query<Vec<(String, String)>>,
    prefs: skin::Look,
) -> Response {
    let (id, json) = file
        .strip_suffix(".json")
        .map_or((file.as_str(), false), |id| (id, true));
    let asked = |name: &str| {
        pairs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    let with_points = !json || asked("points") == Some("1");
    let found = async {
        let Some(mut found) = read::run_json(&app.db, id).await? else {
            return Ok(missing_in(&prefs));
        };
        let held = files_of(&app, "r", &[id]).await?;
        found["files"] = json!(held);
        let points = if with_points {
            read::points(&app.db, id).await?
        } else {
            read::Points::default()
        };
        if json && with_points {
            let headers = [(header::CONTENT_TYPE, "application/json")];
            return Ok((headers, read::whole(&found, &points)?).into_response());
        }
        if json {
            return Ok(Json(found).into_response());
        }
        let Some(around) = model::around(&app.db, &app.zone, id).await? else {
            return Ok(missing_in(&prefs));
        };
        let (label, path) = run_path(&found, id);
        let frame = frame(
            &app,
            &prefs,
            &label,
            path,
            found["status"] == "running",
            true,
        )
        .await?;
        let files = view::Files {
            address: format!("r/{id}"),
            files: &held,
            store: app.store.is_some(),
        };
        let look = chart::View::read(&|part| asked(part).map(str::to_string));
        Ok(view::page(&frame, view::run(&found, &points, &around, &files, &look)).into_response())
    };
    shown(found.await)
}

async fn compare_screen(
    State(app): Shared,
    Query(pairs): Query<Vec<(String, String)>>,
    prefs: skin::Look,
) -> Response {
    shown(compared(&app, &pairs, Some(&prefs)).await)
}

async fn compare_json(State(app): Shared, Query(pairs): Query<Vec<(String, String)>>) -> Response {
    shown(compared(&app, &pairs, None).await)
}

/// Up to six runs side by side, from any experiments.
async fn compared(
    app: &App,
    pairs: &[(String, String)],
    prefs: Option<&skin::Look>,
) -> Result<Response, Error> {
    let json = prefs.is_none();
    let ids = compare::ids(pairs);
    let curve = pairs
        .iter()
        .find(|(name, _)| name == "curve")
        .map(|(_, value)| value.as_str());
    let path = vec![("compare".to_string(), String::new())];
    if ids.is_empty() || ids.len() > compare::MOST {
        let words = if ids.is_empty() {
            "Tick the runs to compare in an experiment's run list"
        } else {
            "A comparison holds up to 6 runs"
        };
        if json {
            return Ok((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"error": words})),
            )
                .into_response());
        }
        let frame = frame(app, prefs.unwrap(), "Compare", path, false, false).await?;
        let body = view::page(&frame, compare::refused(words));
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, body).into_response());
    }
    let (mut runs, mut absent) = (Vec::new(), Vec::new());
    for id in &ids {
        match read::run_json(&app.db, id).await? {
            Some(run) => runs.push(compare::Run {
                // The rows need no points; the chart does.
                points: if json {
                    read::Points::default()
                } else {
                    read::points(&app.db, id).await?
                },
                json: run,
                files: files_of(app, "r", &[id]).await?,
            }),
            None => absent.push(id.clone()),
        }
    }
    if runs.is_empty() {
        return Ok(prefs.map(missing_in).unwrap_or_else(missing));
    }
    let rows = compare::rows(&runs);
    if json {
        return Ok(Json(compare::answer(&runs, &rows, &absent)).into_response());
    }
    let live = runs.iter().any(|run| run.json["status"] == "running");
    let frame = frame(app, prefs.unwrap(), "Compare", path, live, true).await?;
    let look = chart::View::read(&|part| {
        pairs
            .iter()
            .find(|(name, _)| name == part)
            .map(|(_, value)| value.clone())
    });
    let offset = model::offset(&app.db, &app.zone).await?;
    Ok(view::page(
        &frame,
        compare::view(&runs, &rows, &absent, curve, &look, offset),
    )
    .into_response())
}

// ---- the editor: one form for the words of a project, an experiment or a run

const PROJECT_FIELDS: [(&str, &str, usize); 3] = [
    ("title", "Title", limits::TITLE),
    ("note", "Note", limits::NOTE),
    ("page", "Page", limits::PAGE),
];
const EXPERIMENT_FIELDS: [(&str, &str, usize); 4] = [
    ("title", "Title", limits::TITLE),
    ("note", "Note", limits::NOTE),
    ("conclusion", "Conclusion", limits::NOTE),
    ("page", "Page", limits::PAGE),
];
const RUN_FIELDS: [(&str, &str, usize); 1] = [("note", "Note", limits::RUN_NOTE)];

/// The editor's fields, holding what the form sent if there is one, else what is stored.
fn filled(
    spec: &[(&'static str, &'static str, usize)],
    stored: &Value,
    form: Option<&HashMap<String, String>>,
) -> Vec<Field> {
    spec.iter()
        .map(|(name, label, limit)| Field {
            name,
            label,
            limit: *limit,
            value: match form {
                Some(form) => form.get(*name).cloned().unwrap_or_default(),
                None => stored[*name].as_str().unwrap_or_default().to_string(),
            },
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn editor(
    app: &App,
    look: &skin::Look,
    what: &str,
    back: &str,
    path: Vec<(String, String)>,
    fields: Vec<Field>,
    charts: &[(String, String)],
    refused: Option<String>,
) -> Result<Response, Error> {
    let mut path = path;
    path.push(("edit".into(), String::new()));
    let frame = frame(app, look, &format!("Edit {what}"), path, false, false).await?;
    let status = if refused.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    let body = view::editor(what, back, &fields, charts, refused.as_deref());
    Ok((status, view::page(&frame, body)).into_response())
}

/// After a form: back to the screen, or the editor again with what was typed and why not.
fn saved(outcome: Outcome, back: &str, look: &skin::Look) -> Result<Option<String>, Response> {
    match outcome {
        Outcome::Done => Err(Redirect::to(back).into_response()),
        Outcome::Missing => Err(missing_in(look)),
        Outcome::Refused(words) => Ok(Some(words)),
    }
}

async fn project_editor(
    app: &App,
    look: &skin::Look,
    project: &str,
    form: Option<&HashMap<String, String>>,
    refused: Option<String>,
) -> Result<Response, Error> {
    let Some(found) = board::project(&app.db, project).await? else {
        return Ok(missing_in(look));
    };
    let stored = json!({"title": found.title, "note": found.note, "page": found.page});
    let back = format!("/p/{project}");
    let path = vec![(project.to_string(), back.clone())];
    editor(
        app,
        look,
        project,
        &back,
        path,
        filled(&PROJECT_FIELDS, &stored, form),
        &[],
        refused,
    )
    .await
}

async fn edit_project(
    State(app): Shared,
    Path(project): Path<String>,
    look: skin::Look,
) -> Response {
    shown(project_editor(&app, &look, &project, None, None).await)
}

async fn save_project(
    State(app): Shared,
    Path(project): Path<String>,
    look: skin::Look,
    Form(form): FormBody,
) -> Response {
    let work = async {
        let body = edit::from_form(&form, &["title", "note", "page"]);
        match saved(
            edit::project(&app.db, &project, &body).await?,
            &format!("/p/{project}"),
            &look,
        ) {
            Ok(refused) => project_editor(&app, &look, &project, Some(&form), refused).await,
            Err(response) => Ok(response),
        }
    };
    shown(work.await)
}

async fn experiment_editor(
    app: &App,
    look: &skin::Look,
    project: &str,
    name: &str,
    form: Option<&HashMap<String, String>>,
    refused: Option<String>,
) -> Result<Response, Error> {
    let Some(found) = model::experiment(&app.db, &app.zone, project, name, &Ask::default()).await?
    else {
        return Ok(missing_in(look));
    };
    let stored = json!({"title": found.title, "note": found.note, "conclusion": found.conclusion, "page": found.page});
    // Each curve's chart: what the form sent if there is one, else what is stored.
    let charts: Vec<(String, String)> = edit::charted(&app.db, project, name)
        .await?
        .into_iter()
        .map(|(key, chart)| {
            let typed = form.and_then(|form| form.get(&format!("chart:{key}")).cloned());
            (key, typed.or(chart).unwrap_or_default())
        })
        .collect();
    let back = format!("/p/{project}/{name}");
    let path = vec![
        (project.to_string(), format!("/p/{project}")),
        (name.to_string(), back.clone()),
    ];
    editor(
        app,
        look,
        name,
        &back,
        path,
        filled(&EXPERIMENT_FIELDS, &stored, form),
        &charts,
        refused,
    )
    .await
}

async fn edit_experiment(
    State(app): Shared,
    Path((project, name)): Path<(String, String)>,
    look: skin::Look,
) -> Response {
    shown(experiment_editor(&app, &look, &project, &name, None, None).await)
}

async fn save_experiment(
    State(app): Shared,
    Path((project, name)): Path<(String, String)>,
    look: skin::Look,
    Form(form): FormBody,
) -> Response {
    let work = async {
        let mut body = edit::from_form(&form, &["title", "note", "conclusion", "page"]);
        // Only a chart the form changed is set: saving the rest leaves them to the runs.
        let changed: serde_json::Map<String, Value> = edit::charted(&app.db, &project, &name)
            .await?
            .into_iter()
            .filter_map(|(key, stored)| {
                let typed = form.get(&format!("chart:{key}"))?.trim();
                (typed != stored.as_deref().unwrap_or_default()).then(|| {
                    (
                        key,
                        if typed.is_empty() {
                            Value::Null
                        } else {
                            json!(typed)
                        },
                    )
                })
            })
            .collect();
        if !changed.is_empty() {
            body.insert("charts".into(), Value::Object(changed));
        }
        let outcome = edit::experiment(&app.db, &project, &name, &body).await?;
        match saved(outcome, &format!("/p/{project}/{name}"), &look) {
            Ok(refused) => {
                experiment_editor(&app, &look, &project, &name, Some(&form), refused).await
            }
            Err(response) => Ok(response),
        }
    };
    shown(work.await)
}

/// One click on a variant row: it becomes the baseline, or the baseline is dropped.
async fn save_baseline(
    State(app): Shared,
    Path((project, name)): Path<(String, String)>,
    look: skin::Look,
    Form(form): FormBody,
) -> Response {
    let work = async {
        let baseline = form
            .get("baseline")
            .filter(|b| !b.is_empty())
            .map_or(Value::Null, |b| json!(b));
        let body = json!({ "baseline": baseline });
        let outcome =
            edit::experiment(&app.db, &project, &name, body.as_object().expect("object")).await?;
        // Back to where the click was, sort and all, but never to another site.
        let here = format!("/p/{project}/{name}");
        let back = form
            .get("back")
            .filter(|b| b.starts_with(&here))
            .unwrap_or(&here);
        Ok(match outcome {
            Outcome::Missing => missing_in(&look),
            _ => Redirect::to(back).into_response(),
        })
    };
    shown(work.await)
}

async fn run_editor(
    app: &App,
    look: &skin::Look,
    id: &str,
    form: Option<&HashMap<String, String>>,
    refused: Option<String>,
) -> Result<Response, Error> {
    let Some(found) = read::run_json(&app.db, id).await? else {
        return Ok(missing_in(look));
    };
    let (label, path) = run_path(&found, id);
    editor(
        app,
        look,
        &label,
        &format!("/r/{id}"),
        path,
        filled(&RUN_FIELDS, &found, form),
        &[],
        refused,
    )
    .await
}

async fn edit_run(State(app): Shared, Path(id): Path<String>, look: skin::Look) -> Response {
    shown(run_editor(&app, &look, &id, None, None).await)
}

async fn save_run(
    State(app): Shared,
    Path(id): Path<String>,
    look: skin::Look,
    Form(form): FormBody,
) -> Response {
    let work = async {
        let body = edit::from_form(&form, &["note"]);
        match saved(
            edit::run(&app.db, &id, &body).await?,
            &format!("/r/{id}"),
            &look,
        ) {
            Ok(refused) => run_editor(&app, &look, &id, Some(&form), refused).await,
            Err(response) => Ok(response),
        }
    };
    shown(work.await)
}

async fn save_aside(
    State(app): Shared,
    Path(id): Path<String>,
    look: skin::Look,
    Form(form): FormBody,
) -> Response {
    let work = async {
        let body = json!({ "set_aside": form.get("aside").is_some_and(|a| a == "1") });
        Ok(
            match edit::run(&app.db, &id, body.as_object().expect("object")).await? {
                Outcome::Missing => missing_in(&look),
                _ => Redirect::to(&format!("/r/{id}")).into_response(),
            },
        )
    };
    shown(work.await)
}

// ---- files: one address per file. PUT stores it, GET reads it, DELETE removes it.

/// Splits "run/figures/a.png" into who owns the file and its path there.
fn file_address<'a>(kind: &str, rest: &'a str, with_path: bool) -> Option<(Vec<&'a str>, &'a str)> {
    let owners = if kind == "e" { 2 } else { 1 };
    let mut parts: Vec<&str> = rest.splitn(owners + 1, '/').collect();
    let path = if with_path && parts.len() == owners + 1 {
        parts.pop()?
    } else {
        ""
    };
    (parts.len() == owners && with_path != path.is_empty()).then_some((parts, path))
}

async fn file_owner(
    app: &App,
    kind: &str,
    rest: &str,
    with_path: bool,
) -> Result<(Owner, String), Refusal> {
    let (parts, path) = file_address(kind, rest, with_path).ok_or(Refusal::Missing)?;
    let owner = files::owner(&app.db, kind, &parts)
        .await
        .map_err(|error| Refusal::Store(error.to_string()))?;
    Ok((owner.ok_or(Refusal::Missing)?, path.to_string()))
}

fn refused(refusal: Refusal) -> Response {
    let (status, words) = match refusal {
        Refusal::Missing => (StatusCode::NOT_FOUND, "nothing by that name".to_string()),
        Refusal::Rule(status, words) => (status, words),
        Refusal::Store(words) => (StatusCode::SERVICE_UNAVAILABLE, words),
    };
    (status, Json(json!({ "error": words }))).into_response()
}

async fn file_put(
    State(app): Shared,
    Path((kind, rest)): Path<(String, String)>,
    request: Request,
) -> Response {
    let length = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    let work = async {
        let (owner, path) = file_owner(&app, &kind, &rest, true).await?;
        // A file put at a run's address is the run's own. The browser's form marks its files as by hand.
        let by_run = matches!(owner, Owner::Run(_));
        files::put(
            &app.db,
            app.store.as_ref(),
            &owner,
            &path,
            length,
            request.into_body(),
            by_run,
        )
        .await
    };
    match work.await {
        Ok(file) => Json(file).into_response(),
        Err(refusal) => refused(refusal),
    }
}

async fn file_get(State(app): Shared, Path((kind, rest)): Path<(String, String)>) -> Response {
    let work = async {
        let (owner, path) = file_owner(&app, &kind, &rest, true).await?;
        files::get(&app.db, app.store.as_ref(), &owner, &path).await
    };
    work.await.unwrap_or_else(refused)
}

async fn file_delete(State(app): Shared, Path((kind, rest)): Path<(String, String)>) -> Response {
    let work = async {
        let (owner, path) = file_owner(&app, &kind, &rest, true).await?;
        files::remove(&app.db, app.store.as_ref(), &owner, &path).await
    };
    match work.await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(refusal) => refused(refusal),
    }
}

/// Where a file's owner is shown.
fn file_screen(kind: &str, rest: &str) -> String {
    let owner = file_address(kind, rest, true)
        .or_else(|| file_address(kind, rest, false))
        .map(|(parts, _)| parts.join("/"));
    match (kind, owner) {
        ("r", Some(id)) => format!("/r/{id}#files"),
        (_, Some(path)) => format!("/p/{path}#files"),
        _ => "/".into(),
    }
}

/// After a form about files: back to the screen, or a plain page that says why not.
async fn file_done(
    app: &App,
    look: &skin::Look,
    done: Result<(), Refusal>,
    back: &str,
) -> Response {
    let words = match done {
        Ok(()) => return Redirect::to(back).into_response(),
        Err(Refusal::Missing) => return missing_in(look),
        Err(Refusal::Rule(_, words) | Refusal::Store(words)) => words,
    };
    let frame = frame(app, look, "Not saved", Vec::new(), false, false).await;
    match frame {
        Ok(frame) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            view::page(&frame, view::notice(&words, back)),
        )
            .into_response(),
        Err(error) => unavailable(&*error),
    }
}

/// The browser's form: one or more files, added by hand.
async fn file_upload(
    State(app): Shared,
    Path((kind, rest)): Path<(String, String)>,
    mut look: skin::Look,
    mut form: Multipart,
) -> Response {
    let work = async {
        let (owner, _) = file_owner(&app, &kind, &rest, false).await?;
        let rule = |words: String| Refusal::Rule(StatusCode::UNPROCESSABLE_ENTITY, words);
        while let Some(field) = form
            .next_field()
            .await
            .map_err(|error| rule(error.body_text()))?
        {
            let Some(name) = field
                .file_name()
                .map(|name| name.rsplit(['/', '\\']).next().unwrap_or(name).to_string())
            else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            // A form does not say how long a file is, so this one is held in memory: 20 MB at most.
            let bytes = field
                .bytes()
                .await
                .map_err(|error| rule(format!("{name}: {}", error.body_text())))?;
            let length = Some(bytes.len() as u64);
            files::put(
                &app.db,
                app.store.as_ref(),
                &owner,
                &name,
                length,
                bytes.into(),
                false,
            )
            .await?;
        }
        Ok(())
    };
    let done = work.await;
    let back = file_screen(&kind, &rest);
    look.here = back.clone();
    file_done(&app, &look, done, &back).await
}

/// The × of a file added by hand leads here first: removal is at once and for good, so it
/// takes a second click.
async fn file_unfile_ask(
    State(app): Shared,
    Path((kind, rest)): Path<(String, String)>,
    look: skin::Look,
) -> Response {
    let back = file_screen(&kind, &rest);
    let work = async {
        let (owner, path) = file_owner(&app, &kind, &rest, true).await?;
        let held = files::list(&app.db, &owner)
            .await
            .map_err(|e| Refusal::Store(e.to_string()))?;
        match held.iter().find(|file| file.path == path) {
            None => Err(Refusal::Missing),
            Some(file) if file.by_run => Err(Refusal::Rule(
                StatusCode::CONFLICT,
                "a file a run sent goes only with its run".into(),
            )),
            Some(_) => Ok(path),
        }
    };
    match work.await {
        Ok(path) => {
            let found = async {
                let frame = frame(&app, &look, "Remove a file", Vec::new(), false, false).await?;
                let action = format!("/edit/unfile/{kind}/{rest}");
                Ok(view::page(&frame, view::remove_file(&path, &action, &back)).into_response())
            };
            shown(found.await)
        }
        Err(refusal) => file_done(&app, &look, Err(refusal), &back).await,
    }
}

async fn file_unfile(
    State(app): Shared,
    Path((kind, rest)): Path<(String, String)>,
    mut look: skin::Look,
) -> Response {
    let work = async {
        let (owner, path) = file_owner(&app, &kind, &rest, true).await?;
        files::remove(&app.db, app.store.as_ref(), &owner, &path).await
    };
    let done = work.await;
    let back = file_screen(&kind, &rest);
    look.here = back.clone();
    file_done(&app, &look, done, &back).await
}

/// The files of a run, an experiment or a project, for its screen.
async fn files_of(app: &App, kind: &str, parts: &[&str]) -> Result<Vec<files::FileRow>, Error> {
    match files::owner(&app.db, kind, parts).await? {
        Some(owner) => files::list(&app.db, &owner).await,
        None => Ok(Vec::new()),
    }
}

fn missing() -> Response {
    (StatusCode::NOT_FOUND, view::missing_page()).into_response()
}

fn missing_in(look: &skin::Look) -> Response {
    (
        StatusCode::NOT_FOUND,
        view::missing_page_in(look.skin, look.font, look.board, &look.here),
    )
        .into_response()
}

fn shown(result: Result<Response, Error>) -> Response {
    result.unwrap_or_else(|error| unavailable(&*error))
}

/// The database is away or refused the work. The client keeps its lines and tries again.
fn unavailable(error: &(dyn std::error::Error + Send + Sync)) -> Response {
    eprintln!("alsoran: {error}");
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}
