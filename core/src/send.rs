//! Sending a run's file to the tracker, and replaying files that earlier runs left behind.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The most one request carries. The tracker takes 1 MB.
const BATCH: u64 = 512 * 1024;

/// What became of a file sent to the tracker.
#[derive(Debug, PartialEq)]
pub(crate) enum Put {
    Taken,
    /// The tracker will never take it (too big, too many, no file store): stop trying.
    Refused,
    /// The tracker did not answer: try again later.
    Away,
}

/// Where a run's files wait: a folder beside its line file.
pub(crate) fn files_dir(lines: &Path) -> PathBuf {
    lines.with_extension("files")
}

/// A file's name as one safe folder entry: everything but letters, digits, dot, dash and
/// underscore is percent-encoded, slashes included.
pub(crate) fn spool_name(name: &str) -> String {
    let mut out = String::new();
    for byte in name.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The files waiting in a folder, oldest name first.
pub(crate) fn waiting(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

pub(crate) struct Sender {
    agent: ureq::Agent,
    url: String,
    base: String,
    id: String,
    file: File,
    /// Where the first line the tracker has not confirmed starts in the file.
    off: u64,
    /// The number of that line. Line k of the file carries number k.
    pub acked: i64,
}

impl Sender {
    pub fn new(base: &str, id: &str, path: &Path) -> std::io::Result<Self> {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .proxy(None) // the tracker is on the private network: never through a proxy
            .build()
            .into();
        Ok(Self {
            agent,
            url: format!("{}/api/lines", base.trim_end_matches('/')),
            base: base.trim_end_matches('/').to_string(),
            id: id.to_string(),
            file: File::open(path)?,
            off: 0,
            acked: 0,
        })
    }

    /// Sends one batch. Ok(true): the tracker took lines. Ok(false): nothing to send.
    pub fn step(&mut self, wait: Duration) -> Result<bool, ()> {
        let mut chunk = Vec::new();
        self.file.seek(SeekFrom::Start(self.off)).map_err(drop)?;
        (&self.file)
            .take(BATCH)
            .read_to_end(&mut chunk)
            .map_err(drop)?;
        let Some(end) = chunk.iter().rposition(|b| *b == b'\n') else {
            return Ok(false);
        };
        chunk.truncate(end + 1);
        let next = self.post(&chunk, wait)?;
        let gained = next - self.acked;
        if gained == 0 {
            return Err(()); // the tracker is stuck on our next line: wait, then try again
        }
        let mut seen = 0;
        let cut = chunk.iter().position(|b| {
            seen += i64::from(*b == b'\n');
            seen == gained
        });
        match cut {
            Some(cut) if gained > 0 => {
                self.off += cut as u64 + 1;
                self.acked = next;
            }
            _ => self.seek_line(next).map_err(drop)?, // the tracker is somewhere else
        }
        Ok(true)
    }

    /// Sends one waiting file to the run's own address.
    pub fn put_file(&self, spooled: &Path, wait: Duration) -> Put {
        let Some(name) = spooled.file_name().and_then(|name| name.to_str()) else {
            return Put::Refused;
        };
        let Ok(file) = File::open(spooled) else {
            return Put::Refused;
        };
        let length = file.metadata().map_or(0, |meta| meta.len());
        // The spooled name is already percent-encoded; only its slashes go back to being slashes.
        let url = format!(
            "{}/files/r/{}/{}",
            self.base,
            self.id,
            name.replace("%2F", "/")
        );
        let answer = self
            .agent
            .put(&url)
            .header("content-length", length.to_string())
            .config()
            .timeout_global(Some(wait.max(Duration::from_millis(50))))
            .build()
            .send(file);
        match answer.map(|answer| answer.status().as_u16()) {
            Ok(200) => Put::Taken,
            Ok(400..=499 | 503) => Put::Refused,
            _ => Put::Away,
        }
    }

    /// Asks the tracker which line it expects, without sending any, and goes there.
    pub fn probe(&mut self, wait: Duration) -> Result<(), ()> {
        let ask = format!(
            "{{\"run\":\"{}\",\"n\":{},\"t\":\"beat\"}}\n",
            self.id,
            i64::MAX / 2
        );
        let next = self.post(ask.as_bytes(), wait)?;
        self.seek_line(next).map_err(drop)
    }

    fn post(&self, body: &[u8], wait: Duration) -> Result<i64, ()> {
        let mut answer = self
            .agent
            .post(&self.url)
            .config()
            .timeout_global(Some(wait.max(Duration::from_millis(50))))
            .build()
            .send(body)
            .map_err(drop)?;
        if answer.status().as_u16() != 200 {
            return Err(());
        }
        let text = answer.body_mut().read_to_string().map_err(drop)?;
        let json: serde_json::Value = serde_json::from_str(&text).map_err(drop)?;
        json["next"][&self.id].as_i64().ok_or(())
    }

    fn seek_line(&mut self, line: i64) -> std::io::Result<()> {
        self.file.seek(SeekFrom::Start(0))?;
        let (mut off, mut seen) = (0u64, 0i64);
        let mut block = [0u8; 64 * 1024];
        'scan: while seen < line {
            let got = self.file.read(&mut block)?;
            if got == 0 {
                break;
            }
            for (i, byte) in block[..got].iter().enumerate() {
                if *byte == b'\n' {
                    seen += 1;
                    if seen == line {
                        off += i as u64 + 1;
                        break 'scan;
                    }
                }
            }
            off += got as u64;
        }
        self.off = off;
        self.acked = line;
        Ok(())
    }
}

/// What a replay did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Replayed {
    /// Files fully taken by the tracker, and removed.
    pub files: usize,
    /// Lines the tracker took.
    pub lines: i64,
    /// Files still waiting.
    pub left: usize,
}

/// Sends what earlier runs left in `dir`. A file a live run still holds is left alone.
pub fn replay(url: &str, dir: &Path) -> Replayed {
    let mut done = Replayed::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return done;
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "ndjson"))
        .collect();
    paths.sort();
    let mut reachable = true;
    for path in paths {
        let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Ok(file) = File::open(&path) else {
            continue;
        };
        if file.try_lock().is_err() {
            continue; // a live run owns it
        }
        let total = count_lines(&file);
        let taken = reachable && send_all(url, id, &path, total, &mut done).is_ok();
        if taken {
            let _ = std::fs::remove_dir(files_dir(&path));
            let _ = std::fs::remove_file(&path);
            done.files += 1;
        } else {
            reachable = false; // do not hammer a tracker that is away
            done.left += 1;
        }
    }
    done
}

fn send_all(url: &str, id: &str, path: &Path, total: i64, done: &mut Replayed) -> Result<(), ()> {
    let wait = Duration::from_secs(10);
    let mut sender = Sender::new(url, id, path).map_err(drop)?;
    sender.probe(wait)?;
    while sender.acked < total {
        let before = sender.acked;
        let moved = sender.step(wait);
        done.lines += (sender.acked - before).max(0);
        if moved != Ok(true) {
            return Err(());
        }
    }
    // Then the files the run meant to send. One the tracker refuses is given up.
    for spooled in waiting(&files_dir(path)) {
        match sender.put_file(&spooled, Duration::from_secs(120)) {
            Put::Away => return Err(()),
            _ => drop(std::fs::remove_file(&spooled)),
        }
    }
    Ok(())
}

/// Whole lines in a file. A torn last line, from a run that was killed, does not count.
fn count_lines(mut file: &File) -> i64 {
    let mut block = [0u8; 64 * 1024];
    let mut lines = 0;
    let _ = file.seek(SeekFrom::Start(0));
    while let Ok(got) = file.read(&mut block) {
        if got == 0 {
            break;
        }
        lines += block[..got].iter().filter(|b| **b == b'\n').count() as i64;
    }
    lines
}
