//! alsoran, the run side.
//!
//! A run writes numbered lines to a local file first. One background thread sends them to the
//! tracker in batches and keeps trying while the tracker is away. Nothing here waits on the
//! network, returns an error or panics into the caller: tracker trouble never fails a run.
//!
//! ```no_run
//! let run = alsoran::Run::start(alsoran::Options::new("brain", "lookahead-sweep"));
//! run.log(100.0, &[("loss", 0.92)]);
//! run.number("mistakes_after_1000", 207.0);
//! run.finish();
//! ```

mod capture;
mod send;

pub use send::{replay, Replayed};
pub use serde_json::Value;

use send::{files_dir, spool_name, waiting, Put, Sender};
use serde_json::{json, Map};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Lines wait in memory at most this long, or until this many bytes, before reaching the file.
const HOLD: Duration = Duration::from_millis(250);
const HOLD_BYTES: usize = 64 * 1024;
/// A batch goes out about this often.
const PACE: Duration = Duration::from_secs(1);
/// With nothing else to say, a run says it is alive this often.
const BEAT: Duration = Duration::from_secs(30);
/// At the end a run sends for at most this long, then leaves the rest in its file.
const LAST_WORDS: Duration = Duration::from_secs(5);
/// The shortest wait worth giving a request, and the pause between last tries.
const SLICE: Duration = Duration::from_millis(100);

// The tracker's limits, applied here too so no line is ever too big to send.
const NAME: usize = 64;
const VARIANT: usize = 80;
const TITLE: usize = 80;
const NOTE: usize = 280;
const RUN_NOTE: usize = 2000;
const REASON: usize = 200;
const COMMAND: usize = 2000;
const KEY: usize = 100;
const CONFIG_BYTES: usize = 64 * 1024;
const REPEAT_BYTES: usize = 1024;
const FILE_BYTES: u64 = 20 * 1024 * 1024;

/// How a run starts. Only project and experiment are needed.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub project: String,
    pub experiment: String,
    /// Which arm of the experiment this run is. "default" when not given.
    pub variant: Option<String>,
    /// What tells this run from its siblings of the same variant, such as a seed. A JSON object.
    pub repeat: Option<Value>,
    pub config: Option<Value>,
    /// A note on the run.
    pub note: Option<String>,
    /// A title and a note for the experiment. They fill those fields only while empty.
    pub title: Option<String>,
    pub experiment_note: Option<String>,
    /// The version of the data the run used.
    pub data: Option<String>,
    /// The tracker's address. Falls back to ALSORAN_URL. With neither, the file is all there is.
    pub url: Option<String>,
    /// Where run files live. Falls back to ALSORAN_DIR, then ~/.alsoran.
    pub dir: Option<PathBuf>,
    /// Say "alive" every 30 s when nothing else is said. On unless set to false.
    pub beats: Option<bool>,
    /// Seconds without a word before the tracker calls the run silent. The tracker's default: 300.
    pub silent_after: Option<u32>,
    /// More to record beside the hardware, such as a language version. A JSON object.
    pub env: Option<Value>,
}

impl Options {
    pub fn new(project: impl Into<String>, experiment: impl Into<String>) -> Self {
        Self {
            project: project.into(),
            experiment: experiment.into(),
            ..Self::default()
        }
    }
}

/// How a metric should be read. All optional.
#[derive(Debug, Clone, Default)]
pub struct Metric {
    pub unit: Option<String>,
    pub x_label: Option<String>,
    /// Which value of a curve stands for it in tables: "last", "min" or "max".
    pub summary: Option<String>,
    /// The x positions at which a curve is read for the tables.
    pub read_at: Option<Vec<f64>>,
    /// The chart this metric is drawn in, with every other metric that names the same one.
    pub chart: Option<String>,
}

/// The most bins a distribution is sent with.
pub const BINS: usize = 64;

/// What is sent of a bag of values: how they spread over equal bins between the lowest and
/// the highest, and their mean. Values that are not finite numbers are left out.
#[derive(Debug, Clone, PartialEq)]
pub struct Reduced {
    pub lo: f64,
    pub hi: f64,
    pub mean: f64,
    pub bins: Vec<u64>,
}

impl Reduced {
    /// None when no value is a finite number.
    pub fn of(values: &[f64]) -> Option<Self> {
        let (mut lo, mut hi, mut sum, mut count) = (f64::INFINITY, f64::NEG_INFINITY, 0.0, 0u64);
        for v in values.iter().filter(|v| v.is_finite()) {
            (lo, hi) = (lo.min(*v), hi.max(*v));
            sum += v;
            count += 1;
        }
        if count == 0 {
            return None;
        }
        // Everything at one value is one bin.
        let mut bins = vec![0u64; if hi > lo { BINS } else { 1 }];
        let scale = bins.len() as f64 / (hi - lo).max(f64::MIN_POSITIVE);
        let last = bins.len() - 1;
        for v in values.iter().filter(|v| v.is_finite()) {
            bins[(((v - lo) * scale) as usize).min(last)] += 1;
        }
        Some(Self {
            lo,
            hi,
            mean: sum / count as f64,
            bins,
        })
    }
}

/// Where a run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Lines the run has written.
    pub lines: i64,
    /// Lines the tracker has confirmed.
    pub sent: i64,
}

struct State {
    file: Option<File>,
    held: Vec<u8>,
    held_since: Instant,
    next: i64,
    said: Instant,
    ended: bool,
    stop: Option<Instant>,
    sent: i64,
}

struct Shared {
    id: String,
    pid: u32,
    /// When the run started: every point says how long after this it was logged.
    born: Instant,
    state: Mutex<State>,
    wake: Condvar,
    /// Where this run's files wait to be sent, and how many wait.
    spool: PathBuf,
    queued: AtomicUsize,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// One run. Cheap to call from a hot loop: a log call copies a line into memory.
pub struct Run {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Run {
    /// Starts a run. Never fails: if no file can be written, the run does nothing, quietly.
    pub fn start(options: Options) -> Self {
        let id = new_id();
        let url = options
            .url
            .clone()
            .or_else(|| std::env::var("ALSORAN_URL").ok())
            .map(|url| url.trim().to_string())
            .filter(|url| !url.is_empty());
        let dir = options.dir.clone().unwrap_or_else(default_dir);
        let path = dir.join(format!("{id}.ndjson"));
        // The file is made under another name, locked, then given its real name: a replay
        // elsewhere only ever sees run files that are already held.
        let part = dir.join(format!("{id}.part"));
        let file = std::fs::create_dir_all(&dir)
            .and_then(|()| OpenOptions::new().append(true).create_new(true).open(&part))
            .and_then(|file| {
                let _ = file.try_lock();
                std::fs::rename(&part, &path).map(|()| file)
            })
            .ok();
        if file.is_none() {
            eprintln!(
                "alsoran: cannot write {}; this run is not recorded",
                path.display()
            );
        }
        let now = Instant::now();
        let shared = Arc::new(Shared {
            id,
            pid: std::process::id(),
            born: now,
            state: Mutex::new(State {
                file,
                held: Vec::new(),
                held_since: now,
                next: 0,
                said: now,
                ended: false,
                stop: None,
                sent: 0,
            }),
            wake: Condvar::new(),
            spool: files_dir(&path),
            queued: AtomicUsize::new(0),
        });
        let run = Self {
            shared: shared.clone(),
            worker: Mutex::new(None),
        };
        if shared.state().file.is_none() {
            return run;
        }
        let facts = capture::facts(options.env.clone());
        run.line("start", |line| start_fields(line, &options, &facts));
        flush(&mut shared.state());
        // A dirty tree: what differs from the commit goes along as a file.
        if facts.dirty == Some(true)
            && std::fs::create_dir_all(&shared.spool).is_ok()
            && capture::diff(&shared.spool.join("diff.patch"))
        {
            shared.queued.fetch_add(1, Ordering::Relaxed);
        }

        let beats = options.beats.unwrap_or(true) && url.is_some();
        let worker = std::thread::Builder::new()
            .name("alsoran".into())
            .spawn(move || {
                // A fault in here must never reach the program that is being tracked.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(&shared, url.as_deref(), &dir, &path, beats);
                }));
            })
            .ok();
        *run.worker.lock().unwrap_or_else(|p| p.into_inner()) = worker;
        run
    }

    /// The run's id: 26 characters that sort by time.
    pub fn id(&self) -> &str {
        &self.shared.id
    }

    /// One point on one curve.
    pub fn point(&self, key: &str, x: f64, y: f64) {
        self.log(x, &[(key, y)]);
    }

    /// One x, and a value on each of several curves. Each point also says how many seconds
    /// after the run's start it was logged, so the tracker can draw it against time.
    pub fn log(&self, x: f64, values: &[(&str, f64)]) {
        let at = self.since();
        for (key, y) in values {
            self.line("point", |line| {
                text(line, "key", key, KEY);
                number(line, "x", x);
                number(line, "y", *y);
                number(line, "at", at);
            });
        }
    }

    /// A distribution at one step: weights, gradients, the losses of single examples. The
    /// values are reduced here to at most 64 equal bins between their lowest and highest;
    /// the values themselves are never sent. Without an `x`, snapshots count 0, 1, 2.
    pub fn histogram(&self, key: &str, values: &[f64], x: Option<f64>) {
        let Some(reduced) = Reduced::of(values) else {
            return;
        };
        let at = self.since();
        self.line("hist", |line| {
            text(line, "key", key, KEY);
            if let Some(x) = x {
                number(line, "x", x);
            }
            number(line, "at", at);
            number(line, "lo", reduced.lo);
            number(line, "hi", reduced.hi);
            number(line, "mean", reduced.mean);
            field(line, "bins", &json!(reduced.bins));
        });
    }

    /// Seconds since the run started, to the millisecond.
    fn since(&self) -> f64 {
        (self.shared.born.elapsed().as_secs_f64() * 1000.0).round() / 1000.0
    }

    /// A single number for the run, such as a final score. Sending a key again replaces it.
    pub fn number(&self, key: &str, value: f64) {
        self.line("number", |line| {
            text(line, "key", key, KEY);
            number(line, "value", value);
        });
    }

    /// A note on the run. It fills the note only while it is empty.
    pub fn note(&self, note: &str) {
        self.line("note", |line| text(line, "text", note, RUN_NOTE));
    }

    /// Says how a metric should be read.
    pub fn metric(&self, key: &str, how: &Metric) {
        self.line("metric", |line| {
            text(line, "key", key, KEY);
            for (name, value) in [
                ("unit", &how.unit),
                ("x_label", &how.x_label),
                ("summary", &how.summary),
            ] {
                if let Some(value) = value {
                    text(line, name, value, KEY);
                }
            }
            if let Some(at) = &how.read_at {
                field(line, "read_at", &json!(at));
            }
            if let Some(chart) = &how.chart {
                text(line, "chart", chart, KEY);
            }
        });
    }

    /// Sends a file with the run: a figure, a table, a log. It is copied aside at once, so the
    /// original may change or go; the copy is sent in the background. `name` is what the
    /// tracker calls it, the file's own name unless given. At most 20 MB.
    pub fn file(&self, path: &Path, name: Option<&str>) {
        if std::process::id() != self.shared.pid {
            return;
        }
        let recording = {
            let state = self.shared.state();
            !state.ended && state.file.is_some()
        };
        let name = name.map(str::to_string).or_else(|| {
            path.file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
        });
        let (true, Some(name)) = (recording, name) else {
            return;
        };
        let size = std::fs::metadata(path).map_or(u64::MAX, |meta| meta.len());
        if size > FILE_BYTES {
            eprintln!(
                "alsoran: {} is not sent: missing, or over 20 MB",
                path.display()
            );
            return;
        }
        let copied = std::fs::create_dir_all(&self.shared.spool)
            .and_then(|()| std::fs::copy(path, self.shared.spool.join(spool_name(&name))));
        if copied.is_ok() {
            self.shared.queued.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Ends the run as finished, and sends for at most five seconds.
    pub fn finish(&self) {
        self.end("finished", None);
    }

    /// Ends the run as failed, with one line saying why.
    pub fn fail(&self, reason: &str) {
        self.end("failed", Some(reason.lines().next().unwrap_or("")));
    }

    pub fn stats(&self) -> Stats {
        let state = self.shared.state();
        Stats {
            lines: state.next,
            sent: state.sent,
        }
    }

    fn end(&self, status: &str, reason: Option<&str>) {
        if std::process::id() != self.shared.pid {
            return;
        }
        {
            let mut state = self.shared.state();
            if state.ended {
                return;
            }
            drop(state);
            self.line("end", |line| {
                text(line, "status", status, 16);
                if let Some(reason) = reason {
                    text(line, "reason", reason, REASON);
                }
                number(line, "ended", now_seconds());
            });
            state = self.shared.state();
            state.ended = true;
            state.stop = Some(Instant::now());
            flush(&mut state);
        }
        self.shared.wake.notify_all();
        let worker = self.worker.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }

    /// Appends one numbered line. This is all a log call does.
    fn line(&self, kind: &str, fields: impl FnOnce(&mut Vec<u8>)) {
        // A forked child has no sending thread. Its lines would only pile up.
        if std::process::id() != self.shared.pid {
            return;
        }
        let mut state = self.shared.state();
        if state.ended || state.file.is_none() {
            return;
        }
        if state.held.is_empty() {
            state.held_since = Instant::now();
        }
        let n = state.next;
        let line = &mut state.held;
        let _ = write!(
            line,
            "{{\"run\":\"{}\",\"n\":{n},\"t\":\"{kind}\"",
            self.shared.id
        );
        fields(line);
        line.extend_from_slice(b"}\n");
        state.next += 1;
        state.said = Instant::now();
        if state.held.len() >= HOLD_BYTES || state.held_since.elapsed() >= HOLD {
            flush(&mut state);
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.fail("panic");
        } else {
            self.finish();
        }
    }
}

/// Moves held lines into the file. If the disk refuses, the run stops recording.
fn flush(state: &mut State) {
    if state.held.is_empty() {
        return;
    }
    if let Some(file) = &mut state.file {
        if file.write_all(&state.held).is_err() {
            eprintln!("alsoran: the run file cannot be written; this run stops recording");
            state.file = None;
        }
    }
    state.held.clear();
}

/// The background thread: keeps the file fresh, sends it, beats, and says a last word.
fn work(shared: &Shared, url: Option<&str>, dir: &Path, path: &Path, beats: bool) {
    let mut sender = url.and_then(|url| Sender::new(url, &shared.id, path).ok());
    if let (Some(url), true) = (url, sender.is_some()) {
        let (url, dir) = (url.to_string(), dir.to_path_buf());
        // What earlier runs left behind goes out on its own thread, so this run is not held up.
        let _ = std::thread::Builder::new()
            .name("alsoran-replay".into())
            .spawn(move || {
                let _ = std::panic::catch_unwind(|| replay(&url, &dir));
            });
    }
    let mut next_try = Instant::now();
    let mut failures = 0u32;
    loop {
        let (written, stop) = {
            let mut state = shared.state();
            if beats && !state.ended && state.said.elapsed() >= BEAT {
                let n = state.next;
                let _ = writeln!(
                    state.held,
                    "{{\"run\":\"{}\",\"n\":{n},\"t\":\"beat\"}}",
                    shared.id
                );
                state.next += 1;
                state.said = Instant::now();
            }
            flush(&mut state);
            (state.next, state.stop)
        };
        let deadline = stop.map(|at| at + LAST_WORDS);
        let mut more = false;
        if let Some(sender) = &mut sender {
            let due = stop.is_some() || Instant::now() >= next_try;
            if due && sender.acked < written {
                let wait = match deadline {
                    Some(deadline) => deadline.saturating_duration_since(Instant::now()),
                    None => Duration::from_secs(10),
                };
                if sender.step(wait) == Ok(true) {
                    failures = 0;
                    more = sender.acked < written;
                    next_try = Instant::now() + if more { Duration::ZERO } else { PACE };
                } else {
                    failures = (failures + 1).min(5);
                    next_try = Instant::now()
                        + Duration::from_secs(1 << failures).min(Duration::from_secs(30));
                }
                shared.state().sent = sender.acked;
            }
        }
        // Files go once the tracker knows the run, one per turn, between batches of lines.
        let queued = shared.queued.load(Ordering::Relaxed);
        if let (Some(sender), true) = (&sender, queued > 0 && !more) {
            let due = stop.is_some() || Instant::now() >= next_try || failures == 0;
            if due && sender.acked > 0 {
                let wait = match deadline {
                    Some(deadline) => deadline.saturating_duration_since(Instant::now()),
                    None => Duration::from_secs(120),
                };
                match waiting(&shared.spool).first() {
                    Some(spooled) => match sender.put_file(spooled, wait) {
                        Put::Away => {
                            failures = (failures + 1).min(5);
                            next_try = Instant::now()
                                + Duration::from_secs(1 << failures).min(Duration::from_secs(30));
                        }
                        _ => {
                            let _ = std::fs::remove_file(spooled);
                            shared.queued.fetch_sub(1, Ordering::Relaxed);
                            more = shared.queued.load(Ordering::Relaxed) > 0;
                        }
                    },
                    None => shared.queued.store(0, Ordering::Relaxed),
                }
            }
        }
        let all_sent = sender
            .as_ref()
            .is_some_and(|sender| sender.acked >= written)
            && shared.queued.load(Ordering::Relaxed) == 0;
        if let Some(deadline) = deadline {
            // Too little time left for another try counts as none.
            if all_sent || sender.is_none() || Instant::now() + SLICE >= deadline {
                let mut state = shared.state();
                state.file = None; // lets go of the file, so a later replay may take it
                if all_sent {
                    let _ = std::fs::remove_dir(&shared.spool);
                    let _ = std::fs::remove_file(path);
                }
                return;
            }
        }
        if !more {
            let state = shared.state();
            if state.stop.is_none() {
                let _ = shared.wake.wait_timeout(state, HOLD);
            } else if stop.is_some() {
                drop(state);
                std::thread::sleep(SLICE); // ending, and the tracker did not take it: try again soon
            }
        }
    }
}

fn start_fields(line: &mut Vec<u8>, options: &Options, facts: &capture::Facts) {
    text(line, "project", &options.project, NAME);
    text(line, "experiment", &options.experiment, NAME);
    if let Some(variant) = &options.variant {
        text(line, "variant", variant, VARIANT);
    }
    for (name, value, limit) in [
        ("repeat", &options.repeat, REPEAT_BYTES),
        ("config", &options.config, CONFIG_BYTES),
    ] {
        // Too big for the tracker: say so in its place, rather than send a line it would refuse.
        match value {
            Some(value) if value.to_string().len() <= limit => field(line, name, value),
            Some(_) => field(line, name, &json!("not sent: over the size limit")),
            None => {}
        }
    }
    number(line, "started", now_seconds());
    for (name, value, limit) in [
        ("note", &options.note, RUN_NOTE),
        ("title", &options.title, TITLE),
        ("experiment_note", &options.experiment_note, NOTE),
        ("data", &options.data, VARIANT),
        ("commit", &facts.commit, NAME),
        ("host", &facts.host, KEY),
    ] {
        if let Some(value) = value {
            text(line, name, value, limit);
        }
    }
    text(line, "command", &facts.command, COMMAND);
    if let Some(dirty) = facts.dirty {
        field(line, "dirty", &json!(dirty));
    }
    field(line, "env", &facts.env);
    if let Some(seconds) = options.silent_after {
        field(line, "silent_after", &json!(seconds));
    }
    if options.beats == Some(false) {
        field(line, "beats", &json!(false));
    }
}

fn field(line: &mut Vec<u8>, name: &str, value: &Value) {
    let _ = write!(line, ",\"{name}\":");
    let _ = serde_json::to_writer(line, value);
}

/// A text field, cut at the tracker's limit.
fn text(line: &mut Vec<u8>, name: &str, value: &str, limit: usize) {
    let end = value
        .char_indices()
        .nth(limit)
        .map_or(value.len(), |(at, _)| at);
    let _ = write!(line, ",\"{name}\":");
    let _ = serde_json::to_writer(line, &value[..end]);
}

/// A number field. What is not a finite number is sent as null.
fn number(line: &mut Vec<u8>, name: &str, value: f64) {
    let _ = write!(line, ",\"{name}\":");
    let _ = serde_json::to_writer(line, &value);
}

fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}

/// Where run files live when a run is not told: ALSORAN_DIR, else ~/.alsoran.
pub fn default_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ALSORAN_DIR").filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir);
    }
    match std::env::var_os("HOME").filter(|home| !home.is_empty()) {
        Some(home) => PathBuf::from(home).join(".alsoran"),
        None => std::env::temp_dir().join("alsoran"),
    }
}

/// A ULID: 48 bits of milliseconds, then 80 random bits, as 26 characters that sort by time.
fn new_id() -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    let mut random = [0u8; 10];
    let read = File::open("/dev/urandom")
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut random));
    if read.is_err() {
        // No random device: the standard library's own per-process random keys will do.
        use std::hash::{BuildHasher, Hasher};
        for (i, chunk) in random.chunks_mut(5).enumerate() {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u128(millis + i as u128);
            hasher.write_u32(std::process::id());
            chunk.copy_from_slice(&hasher.finish().to_be_bytes()[..5]);
        }
    }
    let bits = (millis << 80)
        | random
            .iter()
            .fold(0u128, |all, byte| (all << 8) | u128::from(*byte));
    (0..26)
        .map(|i| ALPHABET[((bits >> (125 - 5 * i)) & 31) as usize] as char)
        .collect()
}

/// A config or repeat from pairs, for callers that have no JSON at hand.
pub fn object<'a>(pairs: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect::<Map<_, _>>(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_26_characters_and_sort_by_time() {
        let first = new_id();
        std::thread::sleep(Duration::from_millis(3));
        let second = new_id();
        assert_eq!(first.len(), 26);
        assert!(first < second);
        assert!(first
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase()));
    }

    #[test]
    fn a_bag_of_values_becomes_equal_bins_between_its_lowest_and_highest() {
        let values: Vec<f64> = (0..640).map(f64::from).collect();
        let reduced = Reduced::of(&values).unwrap();
        assert_eq!((reduced.lo, reduced.hi, reduced.mean), (0.0, 639.0, 319.5));
        assert_eq!(reduced.bins.len(), BINS);
        // The highest value falls in the last bin, not past it.
        assert_eq!(reduced.bins.iter().sum::<u64>(), 640);
        assert!(reduced.bins.iter().all(|count| (9..=11).contains(count)));
        // What is not a finite number is left out; nothing left is nothing to send.
        let some = Reduced::of(&[f64::NAN, 2.0, f64::INFINITY, 2.0]).unwrap();
        assert_eq!((some.lo, some.hi, some.bins), (2.0, 2.0, vec![2]));
        assert_eq!(Reduced::of(&[f64::NAN]), None);
        assert_eq!(Reduced::of(&[]), None);
    }

    #[test]
    fn text_is_cut_and_numbers_that_are_not_finite_become_null() {
        let mut line = Vec::new();
        text(&mut line, "a", "héllo \"x\"", 3);
        number(&mut line, "b", f64::NAN);
        number(&mut line, "c", 0.5);
        assert_eq!(
            String::from_utf8(line).unwrap(),
            ",\"a\":\"hél\",\"b\":null,\"c\":0.5"
        );
    }
}
