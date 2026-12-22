//! The screens, as plain HTML from the server. No script is needed to read them.

use crate::assets;
use crate::chart::{self, Line};
use crate::model::{self, Around, Ask, Experiment, Listed, Variant};
use crate::skin::{self, BoardView, Font, Skin};
use crate::stats::{ago, duration, natural, num, plus_minus, signed, Column, Stat};
use maud::{html, Markup, PreEscaped, DOCTYPE};
use serde_json::Value;
use std::collections::BTreeMap;

/// What every screen has around it.
pub struct Frame {
    pub title: String,
    /// The path in the top bar: words, and where they lead.
    pub path: Vec<(String, String)>,
    /// Running and silent runs, everywhere.
    pub live: (i64, i64),
    /// Something on this screen is still running: the screen brings itself up to date every
    /// few seconds, in place. Without scripts it reloads every 30 s.
    pub refresh: bool,
    /// The screen has charts: offer the hover script.
    pub hover: bool,
    /// Colour skin from the browser's cookies.
    pub skin: Skin,
    /// Typeface from the browser's cookies.
    pub font: Font,
    /// Home-board layout from the browser's cookies.
    pub board: BoardView,
    /// Current request path (and query), so the look menu returns here.
    pub here: String,
}

/// How often a screen with something running asks for itself again, in seconds.
const LIVE: u32 = 5;

/// Pure-HTML menu in the top bar for picking a colour skin and typeface.
/// The gear that opens the look menu, a 16px outline that takes its colour from the text.
const GEAR: &str = r#"<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1 0 2.83 2 2 0 0 1-2.83 0l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-2 2 2 2 0 0 1-2-2v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83 0 2 2 0 0 1 0-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1-2-2 2 2 0 0 1 2-2h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 0-2.83 2 2 0 0 1 2.83 0l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 2-2 2 2 0 0 1 2 2v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 0 2 2 0 0 1 0 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 2 2 2 2 0 0 1-2 2h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg>"#;

fn look_menu(frame: &Frame) -> Markup {
    let back = enc(skin::safe_back(Some(&frame.here)));
    let custom = frame.skin != Skin::Classic
        || frame.font != Font::Classic
        || frame.board != BoardView::Cards;
    html! {
        details.menu.icon {
            summary.on[custom] aria-label="Look: colour skin, font and board layout" {
                (PreEscaped(GEAR))
            }
            div {
                span.small { "Skin" }
                @for s in Skin::ALL {
                    @let on = frame.skin == s;
                    a.tog.on[on]
                        href=(format!("/skin?skin={}&back={back}", s.as_str()))
                        aria-current=[on.then_some("true")] {
                        i {} span { (s.label()) }
                    }
                }
                span.small { "Font" }
                @for f in Font::ALL {
                    @let on = frame.font == f;
                    a.tog.on[on]
                        href=(format!("/skin?font={}&back={back}", f.as_str()))
                        aria-current=[on.then_some("true")] {
                        i {} span { (f.label()) }
                    }
                }
                span.small { "Board" }
                @for b in BoardView::ALL {
                    @let on = frame.board == b;
                    a.tog.on[on]
                        href=(format!("/skin?board={}&back={back}", b.as_str()))
                        aria-current=[on.then_some("true")] {
                        i {} span { (b.label()) }
                    }
                }
            }
        }
    }
}

pub fn page(frame: &Frame, body: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" data-skin=(frame.skin.as_str()) data-font=(frame.font.as_str()) {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (frame.title) " · alsoran" }
                link rel="icon" type="image/svg+xml" href="/favicon.svg";
                link rel="manifest" href="/manifest.webmanifest";
                link rel="apple-touch-icon" href="/a/icon-180.png";
                meta name="apple-mobile-web-app-title" content="alsoran";
                @match frame.skin {
                    Skin::Classic => {
                        meta name="theme-color" content="#f9fbfe" media="(prefers-color-scheme: light)";
                        meta name="theme-color" content="#12436f" media="(prefers-color-scheme: dark)";
                    }
                    Skin::Light => {
                        meta name="theme-color" content="#f5f5f5";
                    }
                    Skin::Dark => {
                        meta name="theme-color" content="#161616";
                    }
                }
                link rel="stylesheet" href=(assets::CSS_HREF.as_str());
                @if frame.refresh { noscript { meta http-equiv="refresh" content="30"; } }
                @if frame.hover || frame.refresh { script src=(assets::HOVER_HREF.as_str()) defer {} }
            }
            body data-live=[frame.refresh.then_some(LIVE)] {
                header.bar {
                    a.wm href="/" aria-label="alsoran: all experiments" { (PreEscaped(assets::WORDMARK)) }
                    i.rule {}
                    nav.path {
                        @for (i, (words, href)) in frame.path.iter().enumerate() {
                            @if i > 0 { span { "/" } }
                            @if i + 1 == frame.path.len() { span.here { (words) } } @else { a href=(href) { (words) } }
                        }
                    }
                    span.grow {}
                    @if frame.live.0 > 0 { span.st { (mark("running", 10)) (frame.live.0) b { " running" } } }
                    @if frame.live.1 > 0 { span.st.bad { (mark("silent", 10)) (frame.live.1) b { " silent" } } }
                    (look_menu(frame))
                    a.st href="/storage" { "storage" }
                }
                (body)
            }
        }
    }
}

/// The state of a run as a small shape: shape and colour both tell it.
pub fn mark(kind: &str, size: u32) -> Markup {
    let shape = match kind {
        "running" => r#"<circle cx="5" cy="5" r="4.5"/>"#,
        "finished" => r#"<rect x=".5" y=".5" width="9" height="9"/>"#,
        "failed" => r#"<path d="M1.5 1.5L8.5 8.5M8.5 1.5L1.5 8.5"/>"#,
        "silent" => r#"<circle cx="5" cy="5" r="3.6"/>"#,
        "replaced" => r#"<rect x="1" y="1" width="8" height="8"/>"#,
        _ => r#"<path d="M1.5 5H8.5"/>"#,
    };
    let class = if matches!(
        kind,
        "running" | "finished" | "failed" | "silent" | "replaced"
    ) {
        kind
    } else {
        "aside"
    };
    PreEscaped(format!(
        r#"<svg class="m m-{class}" width="{size}" height="{size}" viewBox="0 0 10 10" aria-hidden="true">{shape}</svg>"#
    ))
}

fn marks(runs: i64, running: i64, failed: i64, silent: i64) -> Markup {
    html! {
        span.marks {
            span { (runs) @if runs == 1 { " run" } @else { " runs" } }
            @if running > 0 { span.st title="running" { (mark("running", 10)) (running) } }
            @if failed > 0 { span.st.bad title="failed" { (mark("failed", 10)) (failed) } }
            @if silent > 0 { span.st.bad title="silent" { (mark("silent", 10)) (silent) } }
        }
    }
}

pub(crate) fn swatch(colour: Option<usize>) -> Markup {
    let (class, dashed) = chart::class(colour);
    html! { i.sw.(class).dash[dashed] {} }
}

pub(crate) fn panel(title: &str, hint: &str, body: Markup) -> Markup {
    html! {
        section.panel {
            header { h2 { (title) } span.hint { (hint) } }
            (body)
        }
    }
}

/// The run's link into Grafana, when the pattern is set.
fn charts(run: &Value) -> Option<String> {
    crate::grafana_link(
        crate::GRAFANA_URL.get()?,
        text(run, "host"),
        run["started"].as_f64()?,
        run["ended"].as_f64(),
    )
}

/// A command or a path that may break after a slash, so a long one wraps between its parts.
fn by_slash(text: &str) -> Markup {
    html! {
        @for (at, part) in text.split_inclusive('/').enumerate() {
            @if at > 0 { wbr; }
            (part)
        }
    }
}

/// Percent-encodes a query value.
fn enc(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The experiment's address with its current choices, and some of them changed.
/// The parts of an experiment's address that say what is shown.
fn asked(e: &Experiment, ask: &Ask) -> Vec<(&'static str, Option<String>)> {
    let mut parts = own_parts(e, ask);
    parts.extend(ask.view().parts());
    parts
}

/// The experiment can be read as a search: some setting differs between its runs.
fn searchable(e: &Experiment) -> bool {
    !e.columns.is_empty() && e.runs.iter().any(|run| !run.settings.is_empty())
}

/// The address asks for the search view, and there is one.
fn searching(e: &Experiment, ask: &Ask) -> bool {
    ask.view.as_deref() == Some("search") && searchable(e)
}

/// The parts that are the experiment screen's own: everything but how charts are drawn.
fn own_parts(e: &Experiment, ask: &Ask) -> Vec<(&'static str, Option<String>)> {
    vec![
        ("sort", (e.sort != "variant").then(|| e.sort.clone())),
        ("dir", e.down.then(|| "down".to_string())),
        (
            "curve",
            ask.curve
                .clone()
                .filter(|c| e.curves.iter().any(|k| k.key == *c)),
        ),
        ("split", e.split.as_ref().map(|s| s.key.clone())),
        ("runs", ask.runs.as_ref().map(|_| "1".to_string())),
        ("view", searching(e, ask).then(|| "search".to_string())),
        (
            "best",
            ask.best
                .clone()
                .filter(|b| b == "high" && searching(e, ask)),
        ),
        ("pair", ask.pair.clone().filter(|_| searching(e, ask))),
        ("keep", ask.keep.clone().filter(|_| searching(e, ask))),
    ]
}

/// A long list of choices as one drop-down instead of a wall of links. Each choice is a link
/// to the same screen with that one part changed.
fn chooser(
    e: &Experiment,
    ask: &Ask,
    part: &str,
    drop: &[&str],
    label: &str,
    options: &[(String, String)],
    on: Option<&str>,
) -> Markup {
    let items: Vec<(String, String, bool)> = options
        .iter()
        .map(|(value, words)| {
            let mut change = vec![(part, Some(value.as_str()))];
            change.extend(drop.iter().map(|name| (*name, None)));
            (
                words.clone(),
                link(e, ask, &change),
                on == Some(value.as_str()),
            )
        })
        .collect();
    chart::menu(label, true, &items)
}

/// More choices than this, and links give way to a drop-down.
const LINKS: usize = 12;

fn link(e: &Experiment, ask: &Ask, change: &[(&str, Option<&str>)]) -> String {
    let mut pairs = asked(e, ask);
    for (name, value) in change {
        if let Some(pair) = pairs.iter_mut().find(|p| p.0 == *name) {
            pair.1 = value.map(str::to_string);
        }
    }
    let query: Vec<String> = pairs
        .iter()
        .filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}={}", enc(v))))
        .collect();
    let path = format!("/p/{}/{}", e.project, e.name);
    if query.is_empty() {
        path
    } else {
        format!("{path}?{}", query.join("&"))
    }
}

/// The experiment's address with the charts drawn another way.
fn relook(e: &Experiment, ask: &Ask, look: &chart::View) -> String {
    let parts = look.parts();
    let change: Vec<(&str, Option<&str>)> = parts
        .iter()
        .map(|(name, value)| (*name, value.as_deref()))
        .collect();
    link(e, ask, &change)
}

/// A column heading that sorts: smallest first, then largest first on a second press.
fn sorter(e: &Experiment, ask: &Ask, id: &str, words: &str) -> Markup {
    let on = e.sort == id;
    let href = if on && !e.down {
        link(e, ask, &[("dir", Some("down"))])
    } else {
        link(e, ask, &[("sort", Some(id)), ("dir", None)])
    };
    html! { a href=(href) { (words) @if on { @if e.down { " ↓" } @else { " ↑" } } } }
}

fn cell(stat: Option<&Stat>) -> String {
    stat.map_or_else(|| "–".into(), plus_minus)
}

fn with_unit(words: &str, unit: Option<&String>) -> String {
    match unit.filter(|u| !u.is_empty()) {
        Some(unit) => format!("{words}, {unit}"),
        None => words.to_string(),
    }
}

/// The files of one run, experiment or project, and where they are served.
pub struct Files<'a> {
    /// "r/<run>", "e/<project>/<experiment>" or "p/<project>".
    pub address: String,
    pub files: &'a [crate::files::FileRow],
    /// A file store is set, so files can be added.
    pub store: bool,
}

impl Files<'static> {
    /// No files and no store: for a screen drawn without them.
    pub fn none() -> Self {
        Self {
            address: String::new(),
            files: &[],
            store: false,
        }
    }
}

/// The markdown that puts a file on a page: a picture is shown, anything else is linked.
/// A page's own file goes by its name. A run's file goes by its address, on any page.
pub fn page_words(address: &str, file: &crate::files::FileRow) -> String {
    let name = file.path.rsplit('/').next().unwrap_or(&file.path);
    let target = if address.starts_with("r/") {
        format!("/files/{address}/{}", crate::page::encode(&file.path))
    } else if file.path.contains([' ', '(', ')', '<', '>']) {
        format!("<{}>", file.path)
    } else {
        file.path.clone()
    };
    match file.is_image() {
        true => format!(
            "![{}]({target})",
            name.rsplit_once('.').map_or(name, |(stem, _)| stem)
        ),
        false => format!("[{name}]({target})"),
    }
}

/// Two small pictures for the copy button: two sheets, and the tick shown once it has copied.
const COPY_ICONS: &str = r#"<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><rect x="5.5" y="5.5" width="8" height="8" rx="1.5"/><path d="M10.5 5.5v-1.5a1.5 1.5 0 0 0-1.5-1.5h-5a1.5 1.5 0 0 0-1.5 1.5v5a1.5 1.5 0 0 0 1.5 1.5h1.5"/></svg><svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M3 8.5l3.2 3.2L13 4.8"/></svg>"#;

/// The files of one owner: pictures as thumbnails, every file as a link, a form to add more.
pub fn files_panel(f: &Files) -> Markup {
    let href = |path: &str| format!("/files/{}/{}", f.address, crate::page::encode(path));
    let weight: i64 = f.files.iter().map(|file| file.bytes).sum();
    let hint = if f.files.is_empty() {
        String::new()
    } else {
        let word = if f.files.len() == 1 { "file" } else { "files" };
        format!("{} {word} · {}", f.files.len(), crate::files::size(weight))
    };
    html! {
        section.panel #files {
            header { h2 { "Files" } span { (hint) } }
            @if f.files.iter().any(|file| file.is_image()) {
                div.thumbs {
                    @for file in f.files.iter().filter(|file| file.is_image()) {
                        a href=(href(&file.path)) title=(file.path) { img loading="lazy" src=(href(&file.path)) alt=(file.path); }
                    }
                }
            }
            @if !f.files.is_empty() {
                div.kv.fl.rm[f.files.iter().any(|file| !file.by_run)] {
                    @for file in f.files {
                        div {
                            a href=(href(&file.path)) title=(file.path) { (file.path) }
                            span.nw { (crate::files::size(file.bytes)) }
                            button.cp type="button" hidden data-copy=(page_words(&f.address, file)) title="Copy its words for a page" aria-label=(format!("Copy the page words for {}", file.path)) { (PreEscaped(COPY_ICONS)) }
                            @if !file.by_run {
                                a.del href=(format!("/edit/unfile/{}/{}", f.address, crate::page::encode(&file.path))) title=(format!("Remove {}", file.path)) aria-label=(format!("Remove {}", file.path)) { "×" }
                            }
                        }
                    }
                }
                details.say {
                    summary { "On a page" }
                    @if f.address.starts_with("r/") {
                        p { "This run's note, or any page, shows a file by its address: " code { "![caption](/files/r/…/name.svg)" } ". The copy button gives each file's exact words." }
                    } @else {
                        p { "This page shows its own files by name: " code { "![caption](name.svg)" } " for a picture, " code { "[words](name.pdf)" } " for a link, " code { "<my name.svg>" } " when the name has a space. The copy button gives each file's exact words." }
                    }
                }
                script src=(assets::COPY_HREF.as_str()) defer {}
            }
            @if f.store {
                // The browser's own file button is hidden behind a word. Choosing sends at once.
                form.up method="post" enctype="multipart/form-data" action=(format!("/edit/files/{}", f.address)) {
                    label.act { "Add files" input type="file" name="file" multiple required onchange="this.form.submit()"; }
                    noscript { button.link { "Send" } }
                }
            } @else if f.files.is_empty() {
                p.small { "No file store is set." }
            }
        }
    }
}

/// A plain page for a form that was refused.
/// The second click before a file added by hand goes: it does not pass through the trash.
pub fn remove_file(path: &str, action: &str, back: &str) -> Markup {
    html! {
        main.list {
            h1 { "Remove this file?" }
            p { b { (path) } " goes at once and for good. Files do not pass through the trash." }
            form.totrash method="post" action=(action) { button.link.del { "Remove for good" } a href=(back) { "Keep it" } }
        }
    }
}

pub fn notice(words: &str, back: &str) -> Markup {
    html! { main.list { h1 { "Not saved" } p.refused { (words) "." } p { a href=(back) { "Back" } } } }
}

pub fn experiment(e: &Experiment, ask: &Ask, files: &Files) -> Markup {
    let c = &e.counts;
    html! {
        main.exp {
            div.main {
                div.head {
                    div.row {
                        div.ttl {
                            h1 { (e.title.as_deref().filter(|t| !t.is_empty()).unwrap_or(&e.name)) }
                            a href=(format!("/edit/p/{}/{}", e.project, e.name)) { "Edit" }
                        }
                        @if searchable(e) {
                            span.opts.ways {
                                a.on[!searching(e, ask)] href=(link(e, ask, &[("view", None), ("runs", None)])) { "variants" }
                                a.on[searching(e, ask)] href=(link(e, ask, &[("view", Some("search")), ("runs", None)])) { "search" }
                            }
                        }
                        (marks(c.runs as i64, c.running as i64, c.failed as i64, c.silent as i64))
                    }
                    @if let Some(note) = e.note.as_deref().filter(|n| !n.is_empty()) { p.soft { (note) } }
                    @if let Some(conclusion) = e.conclusion.as_deref().filter(|n| !n.is_empty()) {
                        p.concl { b { "Conclusion" } (conclusion) }
                    }
                }
                @if e.variants.is_empty() {
                    section.panel { p.empty { "No runs yet." } }
                } @else if searching(e, ask) {
                    @match crate::search::read(e, ask) {
                        Some(search) => (crate::search::view(e, ask, &search, &|change| link(e, ask, change))),
                        None => section.panel { p.empty { "No finished run has a result yet." } },
                    }
                } @else {
                    (table(e, ask))
                    @if let Some(chart) = &e.chart {
                        @let look = ask.view();
                        @let on = if look.on == chart::On::Elapsed && chart.timed { chart::On::Elapsed } else { chart::On::Own };
                        @let by = on.by(chart.x_label.as_deref());
                        @let (log, logx) = (look.log(&chart.key), look.log_x());
                        @let here = |look: &chart::View| relook(e, ask, look);
                        @let hidden: Vec<(&str, String)> = own_parts(e, ask).into_iter().filter_map(|(name, value)| Some((name, value?))).collect();
                        section.panel {
                            header.wide {
                                h2 { (with_unit(&chart.key, chart.unit.as_ref())) }
                                (chart::strip(&look, &format!("/p/{}/{}", e.project, e.name), &hidden, &here, chart::Strip {
                                    ons: if chart.timed { &[chart::On::Own, chart::On::Elapsed] } else { &[] },
                                    own: chart.x_label.as_deref().unwrap_or(""),
                                    live: e.counts.running > 0,
                                    chart: Some(chart::switches(&look, &chart.key, false, &here)),
                                    hint: false,
                                }))
                            }
                            (chart::lines(&chart.key, &chart.series.iter().map(|s| {
                                let (class, dashed) = chart::class(s.colour);
                                // Smoothed, the mean moves and the spread around it stays as it was.
                                let (xs, means): (Vec<f64>, Vec<f64>) = s.points.iter().map(|p| (p.0, p.1)).unzip();
                                let smooth = chart::smoothed(&xs, &means, look.smooth, logx);
                                Line {
                                    name: s.variant.clone(), class, dashed,
                                    points: s.points.iter().zip(&smooth).map(|(p, y)| (p.0, *y, p.2)).collect(),
                                    thin: s.live.clone(),
                                    range: Vec::new(),
                                    raw: if look.smooth.on() && s.points.len() >= 3 { s.points.iter().map(|p| (p.0, p.1)).collect() } else { Vec::new() },
                                    own: None,
                                    bare: false,
                                }
                            }).collect::<Vec<_>>(), chart.x, chart.y, chart::Look { named: true, log, logx, on, offset: 0.0, by, cells: &[] }))
                            div.legend {
                                @for s in chart.series.iter().filter(|s| s.colour.is_some()) {
                                    span { (swatch(s.colour)) (s.variant) }
                                }
                                @let grey = chart.series.iter().filter(|s| s.colour.is_none()).count();
                                @if grey > 0 { span { (swatch(None)) (grey) " more" } }
                                span { "line: mean · band: spread over repeats" @if chart.series.iter().any(|s| !s.live.is_empty()) { " · thin: still running" } }
                                span.grow {}
                                span { @if on == chart::On::Elapsed { "time since each start" } @else { (chart.x_label.as_deref().filter(|x| !x.is_empty()).unwrap_or("steps")) } }
                            }
                        }
                    }
                    details.panel.tight.runs #runs open[ask.runs.is_some()] {
                        summary { (c.runs) @if c.runs == 1 { " run" } @else { " runs" } ", one by one" }
                        (run_list(e))
                    }
                    @if let Some(page) = e.page.as_deref().filter(|p| !p.is_empty()) {
                        section.panel #page {
                            header { h2 { "Page" } span { a href=(format!("/edit/p/{}/{}", e.project, e.name)) { "Edit" } } }
                            div.md { (PreEscaped(crate::page::render(page, &format!("/files/e/{}/{}/", e.project, e.name)))) }
                        }
                    }
                }
            }
            @if !e.variants.is_empty() {
                aside.side {
                    @if !e.curves.is_empty() && !searching(e, ask) {
                        (panel("Chart", "one curve at a time", html! {
                            @if e.curves.len() > LINKS {
                                @let options: Vec<(String, String)> = e.curves.iter().map(|c| {
                                    let by = c.x_label.as_deref().filter(|x| !x.is_empty()).map(|x| format!(" · by {x}")).unwrap_or_default();
                                    (c.key.clone(), format!("{}{by}", with_unit(&c.key, c.unit.as_ref())))
                                }).collect();
                                (chooser(e, ask, "curve", &[], "Curve", &options, e.chart.as_ref().map(|c| c.key.as_str())))
                            } @else { div.pick {
                                @for curve in &e.curves {
                                    @let on = e.chart.as_ref().is_some_and(|c| c.key == curve.key);
                                    a.on[on] href=(link(e, ask, &[("curve", Some(&curve.key))])) {
                                        b { (with_unit(&curve.key, curve.unit.as_ref())) }
                                        @if let Some(x) = curve.x_label.as_deref().filter(|x| !x.is_empty()) { span { "by " (x) } }
                                    }
                                }
                            } }
                        }))
                    }
                    (panel("Runs", "variant × repeat", html! {
                        (grid(e))
                        a href=(format!("{}#runs", link(e, ask, &[("runs", Some("1"))]))) { "List the runs" }
                    }))
                    (panel("What differs", &format!("across {} run{}", c.runs, if c.runs == 1 { "" } else { "s" }), differs(e)))
                    (files_panel(files))
                }
            }
        }
    }
}

fn table(e: &Experiment, ask: &Ask) -> Markup {
    let focus = e.focus;
    let has_base = e.variants.iter().any(|v| v.baseline);
    let pick = has_base || e.variants.len() > 1;
    // The shared scale of the little plots: every row's mean and spread fits.
    let reach = |v: &Variant, sign: f64| {
        focus
            .and_then(|f| v.cells[f].as_ref())
            .map(|s| s.mean + sign * s.sd.unwrap_or(0.0))
    };
    let low = e
        .variants
        .iter()
        .filter_map(|v| reach(v, -1.0))
        .fold(f64::INFINITY, f64::min);
    let high = e
        .variants
        .iter()
        .filter_map(|v| reach(v, 1.0))
        .fold(f64::NEG_INFINITY, f64::max);
    let (from, to, _) = crate::stats::ticks(low, high, 4);
    let scale = (from, to);
    let base = e
        .variants
        .iter()
        .find(|v| v.baseline)
        .and_then(|v| focus.and_then(|f| v.cells[f].as_ref()))
        .map(|s| s.mean);
    let others: Vec<usize> = (0..e.columns.len())
        .filter(|i| Some(*i) != focus)
        .take(5)
        .collect();
    html! {
        section.panel.tight {
            div.ctl {
                span { "mean ± spread over repeats · finished runs only" }
                span {
                    @if !e.repeat_keys.is_empty() {
                        "split by "
                        @for (i, key) in e.repeat_keys.iter().enumerate() {
                            @if i > 0 { " · " }
                            @if e.split.as_ref().is_some_and(|s| s.key == *key) {
                                b { (key) } " " a href=(link(e, ask, &[("split", None)])) { "off" }
                            } @else {
                                a href=(link(e, ask, &[("split", Some(key))])) { (key) }
                            }
                        }
                    }
                    @if let Some(baseline) = &e.baseline {
                        @if !e.repeat_keys.is_empty() { " · " }
                        "baseline: " b { (baseline) }
                    }
                }
            }
            form.scroll method="post" action=(format!("/edit/p/{}/{}/baseline", e.project, e.name)) {
                input type="hidden" name="back" value=(link(e, ask, &[]));
                table {
                thead { tr {
                    th.l { (sorter(e, ask, "variant", "variant")) }
                    @if let Some(split) = &e.split {
                        @for value in split.values.iter().take(12) { th { (split.key) " " (value) } }
                        @if split.values.len() > 12 { th { "+" (split.values.len() - 12) } }
                    } @else {
                        @if let Some(f) = focus {
                            th.plot { div { span { (num(scale.0)) } span { (num(scale.1)) } } }
                            th.on { (sorter(e, ask, &e.columns[f].id, &with_unit(&e.columns[f].label, e.columns[f].unit.as_ref()))) }
                            @if pick { th { @if has_base { "vs baseline" } @else { "baseline" } } }
                        }
                        @for (place, i) in others.iter().enumerate() {
                            th.x.(format!("x{}", place + 1)) { (sorter(e, ask, &e.columns[*i].id, &with_unit(&e.columns[*i].label, e.columns[*i].unit.as_ref()))) }
                        }
                    }
                    th.on[e.sort == "n"] { (sorter(e, ask, "n", "n")) }
                    th.time.on[e.sort == "time"] { (sorter(e, ask, "time", "time")) }
                } }
                tbody {
                    @for v in &e.variants { tr {
                        td.l.name title=(v.name) { (swatch(v.colour)) (v.name) }
                        @if let Some(split) = &e.split {
                            @for (i, _) in split.values.iter().enumerate().take(12) { td { (cell(v.split.get(i).and_then(|s| s.as_ref()))) } }
                            @if split.values.len() > 12 { td {} }
                        } @else {
                            @if let Some(f) = focus {
                                td.plot { (chart::whisker(v.cells[f].as_ref(), scale, base)) }
                                td.on { (cell(v.cells[f].as_ref())) }
                                @if pick {
                                    td.soft {
                                        @if v.baseline { "baseline" }
                                        @else if let Some(diff) = v.diffs.get(f).and_then(|d| d.as_ref()) {
                                            @match diff.percent {
                                                Some(p) => { span title=(signed(diff.value)) { (signed(if p.abs() >= 10.0 { p.round() } else { (p * 10.0).round() / 10.0 })) "%" } },
                                                None => { (signed(diff.value)) },
                                            }
                                        } @else if has_base { "–" }
                                        // One click: this row becomes the baseline, or the baseline is dropped.
                                        button.base.on[v.baseline] name="baseline" value=(if v.baseline { "" } else { v.name.as_str() })
                                            title=(if v.baseline { "No baseline" } else { "Use as the baseline" })
                                            aria-label=(if v.baseline { "No baseline".to_string() } else { format!("Use {} as the baseline", v.name) }) {
                                            (PreEscaped(r#"<svg width="11" height="11" viewBox="0 0 11 11" aria-hidden="true"><circle cx="5.5" cy="5.5" r="4.5"/></svg>"#))
                                        }
                                    }
                                }
                            }
                            @for (place, i) in others.iter().enumerate() {
                                td.x.(format!("x{}", place + 1)) { (cell(v.cells[*i].as_ref())) }
                            }
                        }
                        td.soft { (v.counted) @if v.counted != v.slots { " of " (v.slots) } }
                        td.soft.time { (v.seconds.map_or_else(|| "–".into(), duration)) }
                    } }
                }
            } }
            @if e.columns.len() > 1 {
                // Columns a narrow screen hides stay within reach as links.
                div.more.phone[others.len() <= 2].narrow[(3..=5).contains(&others.len())] {
                    span { @if e.split.is_some() { "showing" } @else { "sort by" } }
                    @if e.columns.len() > LINKS {
                        @let options: Vec<(String, String)> = e.columns.iter().map(|c| (c.id.clone(), c.label.clone())).collect();
                        (chooser(e, ask, "sort", &["dir"], "Sort by", &options, focus.map(|f| e.columns[f].id.as_str())))
                    } @else {
                        @for column in &e.columns {
                            @let on = focus.is_some_and(|f| e.columns[f].id == column.id);
                            a.on[on] href=(link(e, ask, &[("sort", Some(&column.id)), ("dir", None)])) { (column.label) }
                        }
                    }
                }
            }
        }
    }
}

fn mark_words(mark: &str) -> &str {
    match mark {
        "finished" => "counts",
        "replaced" => "replaced by a rerun",
        "aside" => "set aside",
        other => other,
    }
}

/// Every run as a mark, a row per variant.
fn grid(e: &Experiment) -> Markup {
    let c = &e.counts;
    let all_failed = e.runs.iter().filter(|r| r.mark == "failed").count();
    let all_silent = e.runs.iter().filter(|r| r.mark == "silent").count();
    let legend = [
        ("finished", c.counted, "done"),
        ("running", c.running, "running"),
        ("failed", all_failed, "failed"),
        ("silent", all_silent, "silent"),
        (
            "replaced",
            c.replaced,
            if c.replaced == 1 { "rerun" } else { "reruns" },
        ),
        ("aside", c.aside, "set aside"),
    ];
    html! {
        div.grid {
            @for v in &e.variants {
                div title=(v.name) {
                    (swatch(v.colour))
                    div.cells {
                        @for run in runs_of(e, &v.name) {
                            a href=(format!("/r/{}", run.id)) title=(format!("{} · {}", if run.label.is_empty() { &run.variant } else { &run.label }, mark_words(run.mark))) { (mark(run.mark, 14)) }
                        }
                    }
                }
            }
        }
        div.legend {
            @for (kind, count, words) in legend {
                @if count > 0 { span { (mark(kind, 9)) (count) " " (words) } }
            }
        }
    }
}

/// A variant's runs, by repeat and then by start.
fn runs_of<'a>(e: &'a Experiment, variant: &str) -> Vec<&'a model::RunRow> {
    let mut own: Vec<_> = e.runs.iter().filter(|r| r.variant == variant).collect();
    own.sort_by(|a, b| {
        natural(&a.label, &b.label).then(
            a.started
                .partial_cmp(&b.started)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    own
}

fn differs(e: &Experiment) -> Markup {
    let d = &e.differs;
    let list = |keys: &[String]| {
        if keys.is_empty() {
            "nothing".to_string()
        } else {
            keys.join(", ")
        }
    };
    html! {
        div.kv {
            div { span { "between variants" } span.hot[!d.between.is_empty()] { (list(&d.between)) } }
            div { span { "inside a variant" } span.hot[!d.inside.is_empty()] { (list(&d.inside)) } }
            div {
                span { "commit" }
                @match d.commits.as_slice() {
                    [] => { span.soft { "not recorded" } },
                    [one] => { span { (one) @if d.dirty == 0 { ", clean" } @else { b { ", " (d.dirty) " dirty" } } } },
                    many => { b { "mixed: " (many.join(", ")) @if d.dirty > 0 { ", " (d.dirty) " dirty" } } },
                }
            }
            @match d.data.as_slice() {
                [] => {},
                [one] => { div { span { "data" } span { (one) } } },
                many => { div { span { "data" } b { "mixed: " (many.join(", ")) } } },
            }
            div {
                span { "the same" }
                span { (d.same) @if d.same == 1 { " setting" } @else { " settings" } @if !d.hosts.is_empty() { ", " (d.hosts.len()) @if d.hosts.len() == 1 { " host" } @else { " hosts" } } }
            }
        }
    }
}

fn run_list(e: &Experiment) -> Markup {
    let place: BTreeMap<&str, usize> = e
        .variants
        .iter()
        .enumerate()
        .map(|(i, v)| (v.name.as_str(), i))
        .collect();
    let mut runs: Vec<_> = e.runs.iter().collect();
    runs.sort_by(|a, b| {
        place[a.variant.as_str()]
            .cmp(&place[b.variant.as_str()])
            .then_with(|| natural(&a.label, &b.label))
            .then(
                a.started
                    .partial_cmp(&b.started)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    // The sorted metric first, then the others, as in the table above.
    let columns: Vec<usize> = e
        .focus
        .into_iter()
        .chain((0..e.columns.len()).filter(|i| Some(*i) != e.focus))
        .take(5)
        .collect();
    // One way of writing per column, so the figures line up.
    let places: Vec<Column> = columns
        .iter()
        .map(|i| Column::of(e.runs.iter().filter_map(|r| r.values[*i])))
        .collect();
    html! {
        form method="get" action="/compare" {
        div.scroll { table {
            thead { tr {
                th.mk {} th.l { "run" } th.l { "repeat" }
                @for (place, i) in columns.iter().enumerate() { th.x[place > 0] { (e.columns[*i].label) } }
                th.when { "started" } th { "time" } th.l.x { "state" } th.ck { "compare" }
            } }
            tbody {
                @for run in runs { tr.dim[matches!(run.mark, "replaced" | "aside")] {
                    td.mk title=(mark_words(run.mark)) { (mark(run.mark, 10)) }
                    td.l.id { a href=(format!("/r/{}", run.id)) { (run.variant) } }
                    td.l { (run.label) }
                    @for (place, i) in columns.iter().enumerate() { td.x[place > 0] { (run.values[*i].map_or_else(|| "–".into(), |v| places[place].words(v))) } }
                    td.when { (run.when.as_deref().unwrap_or("–")) }
                    td { (run.seconds.map_or_else(|| "–".into(), duration)) }
                    td.l.x { (mark_words(run.mark)) }
                    td.ck { input type="checkbox" name="runs" value=(run.id) aria-label=(format!("Compare {} {}", run.variant, run.label)); }
                } }
            }
        } }
        div.act { span.soft { "up to 6, side by side" } button.link { "Compare the ticked runs" } }
        }
    }
}

fn text<'a>(run: &'a Value, key: &str) -> Option<&'a str> {
    run[key].as_str().filter(|t| !t.is_empty())
}

/// `look`: what the address asks of the charts.
pub fn run(
    run: &Value,
    points: &crate::read::Points,
    around: &Around,
    files: &Files,
    look: &chart::View,
) -> Markup {
    let status = text(run, "status").unwrap_or("running");
    let repeat = model::words(Some(&run["repeat"]).filter(|r| !r.is_null()));
    let variant = text(run, "variant").unwrap_or("default");
    let seconds = run["started"]
        .as_f64()
        .zip(run["ended"].as_f64())
        .map(|(s, e)| e - s);
    let late = run["ended"]
        .as_f64()
        .zip(run["last_seen"].as_f64())
        .is_some_and(|(ended, seen)| seen - ended > 60.0);
    let env = &run["env"];
    let hardware: Vec<String> = [
        env["gpus"]
            .as_array()
            .and_then(|g| g.first())
            .and_then(Value::as_str)
            .map(str::to_string),
        env["gpus"]
            .as_array()
            .is_none()
            .then(|| env["cpu"].as_str().map(str::to_string))
            .flatten(),
        env["memory_gb"]
            .as_f64()
            .map(|gb| format!("{}\u{a0}GB", num(gb))),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut config = BTreeMap::new();
    if !run["config"].is_null() {
        model::flatten("", &run["config"], &mut config, 0);
    }
    let vary = config
        .keys()
        .filter(|k| around.varying.contains(*k))
        .count();
    let empty = serde_json::Map::new();
    let numbers = run["numbers"].as_object().unwrap_or(&empty);
    let curves = run["curves"].as_object().unwrap_or(&empty);
    let id = text(run, "id").unwrap_or("");
    html! {
        main.run {
            div.title {
                div {
                    h1 { (variant) @if !repeat.is_empty() { " · " (repeat) } }
                    span.soft { "run " (id.chars().take(10).collect::<String>()) @if !around.when.is_empty() { " · " (around.when) } }
                }
                div.chips {
                    @if let Some(seconds) = seconds { span.chip { (duration(seconds)) } }
                    @if run["set_aside"] == true { span.chip { "set aside" } }
                    span.chip.solid.bad[matches!(status, "failed" | "silent")] { (status) }
                }
            }
            div.col {
                (panel("Provenance", "for the record", html! {
                    div.kv {
                        @if let Some(commit) = text(run, "commit") {
                            div { span { "commit" } span { (commit.chars().take(7).collect::<String>()) @match run["dirty"].as_bool() { Some(true) => { b { ", dirty" } }, Some(false) => { ", clean" }, None => {} } } }
                        }
                        @if let Some(data) = text(run, "data") { div { span { "data" } span { (data) } } }
                        @if let Some(host) = text(run, "host") { div { span { "host" } span { (host) } } }
                        @if let Some(href) = charts(run) { div { span { "Grafana" } span { a href=(href) rel="noreferrer" { "over this run" } } } }
                        @if !hardware.is_empty() { div { span { "hardware" } span { (hardware.join(" · ")) } } }
                        @if let Some(hash) = text(run, "config_hash") { div { span { "config hash" } span { (hash.chars().take(8).collect::<String>()) } } }
                        @if let Some(sdk) = env["sdk"].as_str() { div { span { "sdk" } span { (sdk) } } }
                        div {
                            span { "lines" }
                            span { (num(run["lines"].as_f64().unwrap_or(0.0))) " received" @if let Some(refused) = run["refused"].as_i64().filter(|r| *r > 0) { b { ", " (refused) " refused" } } }
                        }
                        div {
                            span { "ended" }
                            span {
                                @match status {
                                    "running" => { "not yet" },
                                    "silent" => { "no word since " (ago(seconds_since(run))) },
                                    said => { "said " (said) @if late { ", arrived late" } @else { ", on time" } },
                                }
                            }
                        }
                    }
                    @if let Some(reason) = text(run, "reason") { div.cmd { (reason) } }
                    @if let Some(command) = text(run, "command") { div.cmd { (by_slash(command)) } }
                }))
                (panel("Note", "from the run or from you", html! {
                    @match text(run, "note") {
                        Some(note) => { div.md { (PreEscaped(crate::page::note(note, &format!("/files/r/{id}/")))) } },
                        None => { p.small { "No note." } },
                    }
                    form.acts method="post" action=(format!("/edit/r/{id}/aside")) {
                        a href=(format!("/edit/r/{id}")) { "Edit" }
                        @let aside = run["set_aside"] == true;
                        button.link name="aside" value=(if aside { "0" } else { "1" }) title="A run set aside is shown and not counted" {
                            @if aside { "Count it again" } @else { "Set aside" }
                        }
                    }
                }))
            }
            div.col {
                section.panel.tight.nums {
                    table {
                        thead { tr { th.l { "number or curve" } th { "last" } th { "min" } th { "max" } } }
                        tbody {
                            @for (key, value) in numbers {
                                tr { td.l { (key) } td.v { (value.as_f64().map_or_else(|| "–".into(), num)) } td {} td {} }
                            }
                            @for (key, curve) in curves {
                                tr {
                                    td.l { (key) }
                                    td.v { (curve["last"].as_f64().map_or_else(|| "–".into(), num)) }
                                    td.soft { (curve["min"].as_f64().map_or_else(|| "–".into(), num)) }
                                    td.soft { (curve["max"].as_f64().map_or_else(|| "–".into(), num)) }
                                }
                            }
                            @if numbers.is_empty() && curves.is_empty() { tr { td.l.soft colspan="4" { "Nothing sent yet." } } }
                        }
                    }
                }
                (run_charts(id, run, points, around, look))
                (run_dists(id, run, points, around, look))

            }
            div.col {
                (files_panel(files))
                (panel("Config", &if config.is_empty() { String::new() } else { format!("{vary} of {} vary", config.len()) }, html! {
                    @if config.is_empty() { p.small { "No config sent." } } @else {
                        div.kv {
                            @for (key, value) in &config {
                                div { span { (key) } span.hot[around.varying.contains(key)] { (value) } }
                            }
                        }
                        @if vary > 0 { span.small { "Bright: varies inside this experiment." } }
                    }
                }))
            }
        }
    }
}

/// One chart of a run: the curves that name the same chart and run along the same x. A
/// curve that names no chart has one of its own.
struct Group<'a> {
    name: &'a str,
    by: Option<&'a str>,
    keys: Vec<&'a str>,
    shared: bool,
}

fn groups<'a>(points: &'a crate::read::Points, around: &'a Around) -> Vec<Group<'a>> {
    // In the order the experiment first saw them, then whatever it has no word on.
    let mut keys: Vec<&str> = around
        .curves
        .iter()
        .map(|c| c.key.as_str())
        .filter(|key| points.curves.contains_key(*key))
        .collect();
    for key in points.curves.keys() {
        if !keys.contains(&key.as_str()) {
            keys.push(key);
        }
    }
    let mut out: Vec<Group> = Vec::new();
    for key in keys {
        let meta = around.curves.iter().find(|c| c.key == key);
        let by = meta
            .and_then(|m| m.x_label.as_deref())
            .filter(|x| !x.is_empty());
        let chart = meta
            .and_then(|m| m.chart.as_deref())
            .filter(|c| !c.is_empty());
        let home = chart.and_then(|chart| {
            out.iter_mut()
                .find(|g| g.shared && g.name == chart && g.by == by)
        });
        match home {
            Some(group) => group.keys.push(key),
            None => out.push(Group {
                name: chart.unwrap_or(key),
                by,
                keys: vec![key],
                shared: chart.is_some(),
            }),
        }
    }
    out
}

/// The most charts a run's screen draws, and the most distributions.
const CHARTS: usize = 12;

/// Some curve or distribution has its points' times: the screen can run along time.
fn timed(points: &crate::read::Points) -> bool {
    points.curves.values().any(|c| !c.ts.is_empty())
        || points.dists.values().any(|d| !d.ts.is_empty())
}

/// The distributions of a run: what it logged as histograms, each read the way the line of
/// choices above them says.
fn run_dists(
    id: &str,
    run: &Value,
    points: &crate::read::Points,
    around: &Around,
    look: &chart::View,
) -> Markup {
    use chart::{On, Shape};
    if points.dists.is_empty() {
        return html! {};
    }
    let here = |look: &chart::View| {
        let query = look.query();
        if query.is_empty() {
            format!("/r/{id}")
        } else {
            format!("/r/{id}?{query}")
        }
    };
    let started = run["started"].as_f64().unwrap_or(0.0);
    let on = if timed(points) { look.on } else { On::Own };
    let by = on.by(None);
    let drawn: Vec<(&String, bool, Option<crate::dist::Drawn>)> = points
        .dists
        .iter()
        .take(CHARTS)
        .map(|(key, dist)| {
            let xs = match on {
                On::Own => Some(std::borrow::Cow::Borrowed(dist.xs.as_slice())),
                _ if dist.ts.is_empty() => None,
                On::Elapsed => Some(std::borrow::Cow::Borrowed(dist.ts.as_slice())),
                On::Clock => Some(std::borrow::Cow::Owned(
                    dist.ts.iter().map(|t| started + t).collect(),
                )),
            };
            let drawn = xs.as_ref().and_then(|xs| {
                crate::dist::draw(key, dist, xs, look, on, around.offset, by, &here)
            });
            (key, xs.is_some(), drawn)
        })
        .collect();
    let over_steps = points.dists.values().any(|d| d.xs.len() > 1);
    let counted = drawn
        .iter()
        .any(|d| d.2.as_ref().is_some_and(|d| d.counted));
    html! {
        div.strip {
            div.view {
                span.opts {
                    span { "distributions" }
                    @if over_steps {
                        @for (shape, _, words) in Shape::ALL {
                            a.on[look.shape == shape] href=(here(&chart::View { shape, ..look.clone() })) aria-current=[(look.shape == shape).then_some("true")] { (words) }
                        }
                    }
                }
                @if counted {
                    (chart::switch("log counts", look.logc, &here(&chart::View { logc: !look.logc, ..look.clone() }), "How much lies in each bin, on a log scale"))
                }
            }
        }
        div.two {
            @for (key, timed, drawn) in &drawn {
                section.panel {
                    header {
                        h2 { (key) }
                        span.togs {
                            (chart::switch("log y", look.log(key), &here(&look.switched(key)), "The values on a log axis"))
                            @if drawn.as_ref().is_some_and(|d| d.tails) || look.whole_y(key) {
                                (chart::switch("tails", look.whole_y(key), &here(&look.switched_all(key)), "Stretch the axis to every value, instead of the middle 90%"))
                            }
                        }
                    }
                    @match drawn {
                        Some(drawn) => {
                            (drawn.plot)
                            div.foot {
                                div.legend { (drawn.legend) }
                                span.by { @if !drawn.alone { @match on { On::Own => "steps", On::Elapsed => "time since the start", On::Clock => "time of day" } } }
                            }
                        }
                        None => p.small { @if *timed { "Nothing in this stretch." } @else { "No times: these were sent without them." } },
                    }
                }
            }
        }
        @if points.dists.len() > CHARTS { p.small { "The first " (CHARTS) " distributions are drawn." } }
    }
}

/// The charts of a run under the strip that changes them all.
fn run_charts(
    id: &str,
    run: &Value,
    points: &crate::read::Points,
    around: &Around,
    look: &chart::View,
) -> Markup {
    use chart::On;
    let here = |look: &chart::View| {
        let query = look.query();
        if query.is_empty() {
            format!("/r/{id}")
        } else {
            format!("/r/{id}?{query}")
        }
    };
    let groups = groups(points, around);
    let started = run["started"].as_f64().unwrap_or(0.0);
    let timed = timed(points);
    let on = if timed { look.on } else { On::Own };
    // What the metrics' own x is called on the strip: its name when they agree on one.
    let mut names: Vec<&str> = groups.iter().filter_map(|g| g.by).collect();
    names.dedup();
    let own = match names.as_slice() {
        [one] if groups.iter().all(|g| g.by.is_some()) => one,
        [] => "steps",
        _ => "as sent",
    };
    let unit = |key: &str| {
        around
            .curves
            .iter()
            .find(|c| c.key == key)
            .and_then(|m| m.unit.as_ref())
    };
    html! {
        @if !groups.is_empty() || !points.dists.is_empty() {
            (chart::strip(look, &format!("/r/{id}"), &[], &here, chart::Strip {
                ons: if timed { &On::ALL } else { &[] },
                own,
                live: text(run, "status") == Some("running"),
                chart: None,
                hint: true,
            }))
        }
        div.two {
            @for group in groups.iter().take(CHARTS) {
                @let by = on.by(group.by);
                // Each curve along the x the screen runs on. One sent without times has no
                // place on a time axis.
                @let across: Vec<(usize, &str, &crate::read::Curve, std::borrow::Cow<[f64]>)> = group.keys.iter().enumerate().filter_map(|(at, key)| {
                    let curve = points.curves.get(*key)?;
                    let xs = match on {
                        On::Own => std::borrow::Cow::Borrowed(curve.xs.as_slice()),
                        _ if curve.ts.is_empty() => return None,
                        On::Elapsed => std::borrow::Cow::Borrowed(curve.ts.as_slice()),
                        On::Clock => std::borrow::Cow::Owned(curve.ts.iter().map(|t| started + t).collect()),
                    };
                    Some((at, *key, curve, xs))
                }).collect();
                @let extent = across.iter().flat_map(|a| a.3.iter().copied()).filter(|x| x.is_finite())
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |a, x| (a.0.min(x), a.1.max(x)));
                @let range = look.range(by, extent.0.is_finite().then_some(extent));
                @let logx = look.log_x();
                // The curve the y-axis is read for: the one asked for, else the first.
                @let read = group.keys.iter().copied().find(|key| look.read.iter().any(|r| r == key)).unwrap_or(group.keys[0]);
                @let drawn: Vec<(&str, Line)> = across.iter().map(|(at, key, curve, xs)| {
                    let kept = chart::Kept { xs, ys: &curve.ys, lo: &curve.lo, hi: &curve.hi, counts: &curve.counts };
                    let places = chart::place(kept, look.smooth, range, logx, chart::DRAWN);
                    let (class, dashed) = chart::class(Some(*at));
                    let name = if group.keys.len() == 1 { "this run" } else { key };
                    (*key, Line::of(name.to_string(), class, dashed, &places, look.smooth.on()))
                }).filter(|(_, line)| !line.points.is_empty()).collect();
                // Which curves the y-axis shown can be read for: the one asked for and those
                // like it. The others keep their shape alone, each against an axis of its own.
                @let units = |key: &str| unit(key).map(String::as_str);
                @let host = drawn.iter().position(|(key, _)| *key == read).unwrap_or(0);
                @let fits: Vec<bool> = drawn.iter().map(|(key, line)| drawn.get(host).is_some_and(|(to, like)| chart::alike(line, units(key), like, units(to)))).collect();
                @let guests: Vec<&str> = drawn.iter().zip(&fits).filter(|(_, fits)| !**fits).map(|((key, _), _)| *key).collect();
                @let lines: Vec<Line> = drawn.into_iter().zip(&fits).map(|((_, line), fits)| if *fits { line } else { line.fitted() }).collect();
                section.panel {
                    header {
                        h2 { (with_unit(group.name, unit(read))) }
                        (chart::switches(look, read, chart::spikes(&lines), &here))
                    }
                    @if lines.is_empty() {
                        p.small { @if across.is_empty() { "No times: these points were sent without them." } @else { "Nothing in this stretch." } }
                    } @else {
                        @let (xs, ys) = chart::span(&lines, look.whole_y(read));
                        (chart::lines(group.name, &lines, range.unwrap_or(xs), ys, chart::Look {
                            named: false, log: look.log(read), logx, on, offset: around.offset, by, cells: &[],
                        }))
                    }
                    @let words = match on { On::Own => group.by.unwrap_or(""), On::Elapsed => "time since the start", On::Clock => "time of day" };
                    @if group.keys.len() > 1 || !words.is_empty() {
                        div.foot {
                            div.legend {
                                @if group.keys.len() > 1 {
                                    @for (at, key) in group.keys.iter().enumerate() {
                                        @let other = guests.contains(key);
                                        a.on[*key == read].off[other] href=(here(&look.reading(key, &group.keys)))
                                            title=(if other { "Read the axis for this curve" } else { "On the axis shown" }) {
                                            (swatch(Some(at))) (with_unit(key, unit(key)))
                                        }
                                    }
                                }
                            }
                            span.by { (words) }
                        }
                    }
                }
            }
        }
        @if groups.len() > CHARTS { p.small { "The first " (CHARTS) " charts are drawn. Every curve is in the table." } }
    }
}

fn seconds_since(run: &Value) -> f64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    run["last_seen"].as_f64().map_or(0.0, |seen| now - seen)
}

/// Experiments, the latest first.
pub fn list(heading: &str, rows: &[Listed], with_project: bool) -> Markup {
    html! {
        main.list {
            h1 { (heading) }
            @if rows.is_empty() {
                section.panel {
                    p { "Nothing here yet. A first run takes four lines:" }
                    pre { "import alsoran\n\nrun = alsoran.start(project=\"scratch\", experiment=\"first\")\nrun.log(1, loss=0.5)\nrun.finish()" }
                }
            } @else {
                section.panel.rows { div { (listed(rows, with_project)) } }
            }
        }
    }
}

/// What a page that broke answers with.
pub fn broken_page(words: &str) -> Markup {
    broken_page_in(words, Skin::Classic, Font::Classic, BoardView::Cards, "/")
}

pub fn broken_page_in(words: &str, skin: Skin, font: Font, board: BoardView, here: &str) -> Markup {
    let frame = Frame {
        title: "Broken".into(),
        path: Vec::new(),
        live: (0, 0),
        refresh: false,
        hover: false,
        skin,
        font,
        board,
        here: here.into(),
    };
    page(
        &frame,
        html! { main.list { h1 { "This page broke" } p { (words) " " a href="/" { "All experiments" } } } },
    )
}

pub fn missing_page() -> Markup {
    missing_page_in(Skin::Classic, Font::Classic, BoardView::Cards, "/")
}

pub fn missing_page_in(skin: Skin, font: Font, board: BoardView, here: &str) -> Markup {
    let frame = Frame {
        title: "Nothing here".into(),
        path: Vec::new(),
        live: (0, 0),
        refresh: false,
        hover: false,
        skin,
        font,
        board,
        here: here.into(),
    };
    page(
        &frame,
        html! { main.list { h1 { "Nothing at this address" } p { a href="/" { "All experiments" } } } },
    )
}

fn title_or<'a>(title: Option<&'a String>, name: &'a str) -> &'a str {
    title
        .map(String::as_str)
        .filter(|t| !t.is_empty())
        .unwrap_or(name)
}

fn listed(rows: &[Listed], with_project: bool) -> Markup {
    html! {
        div.cap { span { "title, then the conclusion or the note" } span {} span { "active" } }
        @for row in rows {
            a href=(format!("/p/{}/{}", row.project, row.name)) {
                div {
                    div.t { b title=(title_or(row.title.as_ref(), &row.name)) { (title_or(row.title.as_ref(), &row.name)) } @if with_project { span { (row.project) } } }
                    div.s {
                        @let conclusion = row.conclusion.as_deref().filter(|c| !c.is_empty());
                        @if conclusion.is_none() { span.open { "open" } }
                        @match (conclusion, row.note.as_deref().filter(|n| !n.is_empty())) {
                            (Some(conclusion), _) => { span { (conclusion) } },
                            (None, Some(note)) => { span.soft { (note) } },
                            _ => { span.soft { "No note, no conclusion yet." } },
                        }
                    }
                }
                (marks(row.runs, row.running, row.failed, row.silent))
                span.ago { (row.quiet.map_or_else(String::new, ago)) }
            }
        }
    }
}

/// Cards revealed per batch on the home board: 4 columns × 4 rows.
pub const CARDS_BATCH: usize = 16;
/// Projects shown in the home-board sidebar before the "Load more" disclosure.
pub const PROJECTS_SHOWN: usize = 10;

fn card(row: &Listed) -> Markup {
    let title = title_or(row.title.as_ref(), &row.name);
    let conclusion = row.conclusion.as_deref().filter(|c| !c.is_empty());
    let note = row.note.as_deref().filter(|n| !n.is_empty());
    let live = row.running > 0;
    let bad = !live && (row.failed > 0 || row.silent > 0);
    html! {
        a.card.card-live[live].card-bad[bad] href=(format!("/p/{}/{}", row.project, row.name)) {
            div.card-top {
                span.card-proj { (row.project) }
                @if let Some(quiet) = row.quiet {
                    span.card-ago { (ago(quiet)) }
                }
            }
            b.card-title title=(title) { (title) }
            @match (conclusion, note) {
                (Some(conclusion), _) => { p.card-body { (conclusion) } }
                (None, Some(note)) => { p.card-body.soft { (note) } }
                _ => { p.card-body.soft { "No note, no conclusion yet." } }
            }
            div.card-foot {
                (marks(row.runs, row.running, row.failed, row.silent))
                @if conclusion.is_none() { span.open { "open" } }
            }
        }
    }
}

fn card_batches(rows: &[Listed]) -> Markup {
    if rows.is_empty() {
        return html! { p.empty { "No experiments yet." } };
    }
    let (shown, rest) = if rows.len() > CARDS_BATCH {
        rows.split_at(CARDS_BATCH)
    } else {
        (rows, &[][..])
    };
    html! {
        div.cards {
            @for row in shown { (card(row)) }
        }
        @if !rest.is_empty() {
            details.reveal {
                summary { "Show more" span { (rest.len()) " more" } }
                (card_batches(rest))
            }
        }
    }
}

fn project_row(p: &crate::board::ProjectRow) -> Markup {
    html! {
        a href=(format!("/p/{}", p.name)) {
            div.t { b { (title_or(p.title.as_ref(), &p.name)) } span { (p.quiet.map_or_else(String::new, ago)) } }
            span {
                (p.experiments) @if p.experiments == 1 { " experiment" } @else { " experiments" }
                " · " (p.runs) @if p.runs == 1 { " run" } @else { " runs" }
                @if let Some(note) = p.note.as_deref().filter(|n| !n.is_empty()) { " · " (note) }
            }
        }
    }
}

/// The board: what is running, what needs a look, what was learned lately.
pub fn board(b: &crate::board::Board) -> Markup {
    board_in(b, BoardView::default())
}

/// The board rendered with the chosen experiments layout (cards or list).
pub fn board_in(b: &crate::board::Board, layout: BoardView) -> Markup {
    if b.projects.is_empty() {
        return list("Experiments", &[], true);
    }
    let (shown_projects, more_projects) = if b.projects.len() > PROJECTS_SHOWN {
        b.projects.split_at(PROJECTS_SHOWN)
    } else {
        (b.projects.as_slice(), &[][..])
    };
    html! {
        main.board {
            div {
                @if !b.live.is_empty() {
                    (panel("Running now", "kept up to date", html! {
                        div.live {
                            @for l in &b.live {
                                a href=(format!("/p/{}/{}", l.project, l.name)) {
                                    div style="min-width:0" {
                                        div.t { b { (title_or(l.title.as_ref(), &l.name)) } span.small { (l.project) } }
                                        @if let Some(note) = l.note.as_deref().filter(|n| !n.is_empty()) { div.n { (note) } }
                                        div.h {
                                            @if !l.hosts.is_empty() { (l.hosts.join(", ")) " · " }
                                            (duration(l.seconds)) " · last word " (ago(l.beat))
                                            @if let Some(quiet) = l.quiet { " · " b { "one run last heard " (ago(quiet)) } }
                                        }
                                    }
                                    div.sq {
                                        div { @for m in &l.marks { (mark(m, 14)) } }
                                        span.small {
                                            @for (i, kind) in ["finished", "running", "silent", "failed"].iter().enumerate().filter(|(_, k)| l.marks.iter().any(|m| m == *k)) {
                                                @if i > 0 && l.marks.iter().any(|m| m == "finished" || (i > 1 && m == "running")) { " · " }
                                                (l.marks.iter().filter(|m| m == kind).count()) " " (kind)
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }))
                }
                @match layout {
                    BoardView::Cards => {
                        section.panel {
                            header { h2 { "Experiments" } span { "latest first" } }
                            (card_batches(&b.experiments))
                        }
                    }
                    BoardView::List => {
                        section.panel.rows {
                            header { h2 { "Experiments" } span { "latest first" } }
                            div { (listed(&b.experiments, true)) }
                        }
                    }
                }
            }
            div {
                @if !b.looks.is_empty() {
                    (panel("Needs a look", "silent or failed", html! {
                        div.looks {
                            @for l in &b.looks {
                                a href=(format!("/r/{}", l.id)) {
                                    (mark(&l.status, 12))
                                    div style="min-width:0" {
                                        b { (l.variant) @if !l.label.is_empty() { " · " (l.label) } }
                                        span { (l.project) " / " (l.experiment) @if let Some(host) = &l.host { " · " span { (host) } } }
                                        span.bad {
                                            @if l.status == "silent" { "last heard " (ago(l.since)) }
                                            @else { "failed " (ago(l.since)) @if let Some(reason) = l.reason.as_deref().filter(|r| !r.is_empty()) { ": " (reason) } }
                                        }
                                    }
                                }
                            }
                        }
                    }))
                }
                (crate::trash::bar(b.stored_bytes))
                (panel("Projects", "", html! {
                    div.projects {
                        @for p in shown_projects { (project_row(p)) }
                        @if !more_projects.is_empty() {
                            details.reveal {
                                summary { "Load more" span { (more_projects.len()) " more" } }
                                @for p in more_projects { (project_row(p)) }
                            }
                        }
                    }
                }))
            }
        }
    }
}

/// A project: its note, its page, its experiments.
pub fn project(p: &crate::board::Project, files: &Files) -> Markup {
    let edit = format!("/edit/p/{}", p.name);
    html! {
        main.proj {
            div.title {
                div {
                    h1 { (title_or(p.title.as_ref(), &p.name)) }
                    @if let Some(note) = p.note.as_deref().filter(|n| !n.is_empty()) { span.soft { (note) } }
                    a href=(edit) { "Edit" }
                }
                div.chips {
                    span.chip { (p.experiments.len()) @if p.experiments.len() == 1 { " experiment" } @else { " experiments" } }
                    span.chip { (p.runs) @if p.runs == 1 { " run" } @else { " runs" } }
                }
            }
            section.panel.rows {
                header { h2 { "Experiments" } span { "latest first" } }
                @if p.experiments.is_empty() { p.empty { "No experiments yet." } } @else { div { (listed(&p.experiments, false)) } }
            }
            div.col {
                section.panel {
                    header { h2 { "Page" } span { a href=(edit) { "Edit" } } }
                    @match p.page.as_deref().filter(|page| !page.is_empty()) {
                        Some(page) => { div.md { (PreEscaped(crate::page::render(page, &format!("/files/p/{}/", p.name)))) } },
                        None => { p.small { "No page yet. A page holds what the project is for and what was learned." } },
                    }
                }
                (files_panel(files))
            }
        }
    }
}

/// One field of the editor.
pub struct Field {
    pub name: &'static str,
    pub label: &'static str,
    pub limit: usize,
    pub value: String,
}

/// The editor: one form for the words of a project, an experiment or a run. It never reloads.
pub fn editor(
    what: &str,
    back: &str,
    fields: &[Field],
    charts: &[(String, String)],
    refused: Option<&str>,
) -> Markup {
    let mut named: Vec<&str> = charts
        .iter()
        .map(|c| c.1.as_str())
        .filter(|c| !c.is_empty())
        .collect();
    named.sort_unstable();
    named.dedup();
    html! {
        main.list.edit {
            h1 { "Edit " (what) }
            @if let Some(words) = refused { p.refused { "Not saved: " (words) "." } }
            form.panel method="post" {
                @for f in fields {
                    label {
                        (f.label)
                        @match f.name {
                            "title" => { input name=(f.name) value=(f.value) maxlength=(f.limit); },
                            "page" => { textarea.page name=(f.name) maxlength=(f.limit) rows="24" spellcheck="true" { (f.value) } },
                            _ => { textarea name=(f.name) maxlength=(f.limit) rows=(if f.limit > 500 { 8 } else { 3 }) { (f.value) } },
                        }
                        span {
                            "At most " (num(f.limit as f64)) " characters."
                            @if f.name == "page" { " Markdown: headings, lists, task lists, tables, links, code. A figure is a file: ![caption](name.svg). The copy button beside a file gives its exact words. HTML is shown as text." }
                            @if f.name == "note" {
                                @if back.starts_with("/r/") { " Markdown, with line breaks kept. The copy button beside a file gives its exact words." }
                                @else { " Plain words, as lists show them. Links and figures go on the page." }
                            }
                        }
                    }
                }
                @if !charts.is_empty() {
                    fieldset.charts {
                        legend { "Charts" }
                        span { "Curves that name the same chart are drawn together on a run's screen. Empty: wherever the run puts it." }
                        div {
                            @for (key, chart) in charts {
                                label { span { (key) } input name=(format!("chart:{key}")) value=(chart) maxlength=(crate::limits::KEY) list="charts" placeholder="its own chart" autocomplete="off"; }
                            }
                        }
                        datalist id="charts" { @for name in &named { option value=(name) {} } }
                    }
                }
                div.act { button.go { "Save" } a href=(back) { "Cancel" } }
            }
            @let address = match back.strip_prefix("/r/") {
                Some(id) => format!("r/{id}"),
                None => {
                    let rest = back.trim_start_matches("/p/");
                    format!("{}/{rest}", if rest.contains('/') { "e" } else { "p" })
                }
            };
            form.totrash method="post" action=(format!("/edit/trash/{address}")) {
                button.link.del { "Move to the trash" }
                span.soft { "It stays there " (crate::trash::DAYS) " days and can be restored from Storage." }
            }
        }
    }
}

/// An experiment as markdown, for a person's notes or an agent's context.
pub fn markdown(e: &Experiment) -> String {
    use std::fmt::Write;
    let mut out = format!("# {}\n\n", title_or(e.title.as_ref(), &e.name));
    let _ = writeln!(out, "Experiment `{}` of project `{}`.", e.name, e.project);
    for (label, words) in [("Note", &e.note), ("Conclusion", &e.conclusion)] {
        if let Some(words) = words.as_deref().filter(|w| !w.is_empty()) {
            let _ = writeln!(out, "\n**{label}.** {words}");
        }
    }
    let c = &e.counts;
    let _ = writeln!(out, "\n{} runs: {} counted, {} running, {} failed, {} silent, {} replaced by a rerun, {} set aside.", c.runs, c.counted, c.running, c.failed, c.silent, c.replaced, c.aside);
    if !e.variants.is_empty() {
        let _ = writeln!(
            out,
            "\nMean ± spread over repeats, finished runs only.{}\n",
            e.baseline
                .as_ref()
                .map(|b| format!(" Baseline: {b}."))
                .unwrap_or_default()
        );
        let _ = writeln!(
            out,
            "| variant | {} | n | time |",
            e.columns
                .iter()
                .map(|c| with_unit(&c.label, c.unit.as_ref()))
                .collect::<Vec<_>>()
                .join(" | ")
        );
        let _ = writeln!(out, "|---|{}---|---|", "---|".repeat(e.columns.len()));
        for v in &e.variants {
            let cells: Vec<String> = v.cells.iter().map(|s| cell(s.as_ref())).collect();
            let n = if v.counted == v.slots {
                v.counted.to_string()
            } else {
                format!("{} of {}", v.counted, v.slots)
            };
            let _ = writeln!(
                out,
                "| {} | {} | {n} | {} |",
                v.name.replace('|', "/"),
                cells.join(" | "),
                v.seconds.map_or_else(|| "–".into(), duration)
            );
        }
    }
    let d = &e.differs;
    let list = |keys: &[String]| {
        if keys.is_empty() {
            "nothing".to_string()
        } else {
            keys.join(", ")
        }
    };
    let _ = writeln!(
        out,
        "\nWhat differs between variants: {}. Inside a variant: {}. Commits: {}{}. Data: {}.",
        list(&d.between),
        list(&d.inside),
        list(&d.commits),
        if d.dirty > 0 {
            format!(" ({} runs from a dirty tree)", d.dirty)
        } else {
            String::new()
        },
        list(&d.data)
    );
    if let Some(page) = e.page.as_deref().filter(|p| !p.is_empty()) {
        let _ = write!(out, "\n---\n\n{page}\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Board, ProjectRow};

    fn sample_experiment(i: usize) -> Listed {
        Listed {
            project: format!("proj-{}", i % 3),
            name: format!("exp-{i:02}"),
            title: i.is_multiple_of(2).then(|| format!("Experiment Title {i}")),
            note: (i % 3 == 1).then(|| format!("Note for experiment {i}")),
            conclusion: i
                .is_multiple_of(3)
                .then(|| format!("Concluded finding {i}")),
            runs: (i as i64) + 1,
            running: if i == 0 { 2 } else { 0 },
            failed: if i == 1 { 1 } else { 0 },
            silent: 0,
            quiet: Some(120.0),
        }
    }

    fn sample_project(i: usize) -> ProjectRow {
        ProjectRow {
            name: format!("project-{i:02}"),
            title: (i == 0).then(|| "Primary Project".into()),
            note: Some(format!("Project note {i}")),
            experiments: 2,
            runs: 5,
            quiet: Some(300.0),
        }
    }

    fn sample_board(exps: usize, projs: usize) -> Board {
        Board {
            live: Vec::new(),
            looks: Vec::new(),
            experiments: (0..exps).map(sample_experiment).collect(),
            projects: (0..projs).map(sample_project).collect(),
            stored_bytes: 0,
        }
    }

    #[test]
    fn board_cards_renders_teaser_fields_and_status_accents() {
        let b = sample_board(3, 1);
        let html = board_in(&b, BoardView::Cards).into_string();

        assert!(html.contains(r#"<div class="cards">"#));
        assert!(!html.contains(r#"<details class="reveal">"#));
        assert!(!html.contains("Show more"));

        // Card 0: explicit title, conclusion, running accent, no "open" tag.
        assert!(html.contains(r#"class="card card-live" href="/p/proj-0/exp-00""#));
        assert!(html.contains("Experiment Title 0"));
        assert!(html.contains("Concluded finding 0"));
        assert!(html.contains("1 run"));

        // Card 1: falls back to name via title_or, note teaser, failed accent, open badge.
        assert!(html.contains(r#"class="card card-bad" href="/p/proj-1/exp-01""#));
        assert!(html.contains(r#"title="exp-01">exp-01</b>"#));
        assert!(html.contains("Note for experiment 1"));
        assert!(html.contains("2 runs"));
        assert!(html.contains(r#"<span class="open">open</span>"#));

        // Card 2: neither conclusion nor note -> fallback copy.
        assert!(html.contains("No note, no conclusion yet."));
    }

    #[test]
    fn board_cards_paginates_in_batches_of_sixteen() {
        // Exactly 16 cards: 1 grid, no "Show more".
        let exact = board_in(&sample_board(CARDS_BATCH, 1), BoardView::Cards).into_string();
        assert_eq!(exact.matches(r#"<div class="cards">"#).count(), 1);
        assert_eq!(exact.matches(r#"<details class="reveal">"#).count(), 0);

        // 40 cards: 16 visible, then Show more (24 more) -> 16 cards, then Show more (8 more) -> 8 cards.
        let many = board_in(&sample_board(40, 1), BoardView::Cards).into_string();
        assert_eq!(many.matches(r#"<div class="cards">"#).count(), 3);
        assert_eq!(many.matches(r#"<details class="reveal">"#).count(), 2);
        assert!(many.contains("<summary>Show more<span>24 more</span></summary>"));
        assert!(many.contains("<summary>Show more<span>8 more</span></summary>"));
        assert_eq!(many.matches(r#"href="/p/proj-"#).count(), 40);
    }

    #[test]
    fn board_list_mode_renders_classic_rows() {
        let html = board_in(&sample_board(20, 2), BoardView::List).into_string();
        assert!(html.contains(r#"<section class="panel rows">"#));
        assert!(html.contains(r#"<div class="cap">"#));
        assert!(!html.contains(r#"<div class="cards">"#));
        assert!(!html.contains("Show more"));
    }

    #[test]
    fn board_projects_sidebar_shows_ten_then_load_more() {
        // Exactly 10 projects: no disclosure.
        let exact = board_in(&sample_board(1, PROJECTS_SHOWN), BoardView::Cards).into_string();
        assert!(!exact.contains("Load more"));
        assert_eq!(exact.matches(r#"<details class="reveal">"#).count(), 0);

        // 14 projects: 10 visible before <details>, 4 inside with "Load more".
        let more = board_in(&sample_board(1, 14), BoardView::Cards).into_string();
        assert!(more.contains("<summary>Load more<span>4 more</span></summary>"));
        assert_eq!(more.matches(r#"<details class="reveal">"#).count(), 1);
        let (before, after) = more.split_once(r#"<details class="reveal">"#).unwrap();
        assert_eq!(
            before.matches(r#"href="/p/project-"#).count(),
            PROJECTS_SHOWN
        );
        assert_eq!(after.matches(r#"href="/p/project-"#).count(), 4);
    }
}
