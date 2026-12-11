//! What a run records about where it ran. Never environment variables.

use serde_json::{json, Map, Value};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(2);

pub struct Facts {
    pub commit: Option<String>,
    pub dirty: Option<bool>,
    pub command: String,
    pub host: Option<String>,
    pub env: Value,
}

pub fn facts(extra: Option<Value>) -> Facts {
    let commit = output("git", &["rev-parse", "HEAD"]).filter(|c| c.len() >= 7);
    // Exit code 0: tracked files match the commit. 1: they do not.
    let dirty = match commit {
        Some(_) => status("git", &["diff", "--quiet", "HEAD"]).and_then(|code| match code {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }),
        None => None,
    };
    let command = command(std::env::args());
    let host = read("/proc/sys/kernel/hostname").or_else(|| output("hostname", &[]));

    let mut env = Map::new();
    env.insert(
        "sdk".into(),
        json!(concat!("rust ", env!("CARGO_PKG_VERSION"))),
    );
    env.insert("os".into(), json!(std::env::consts::OS));
    env.insert("arch".into(), json!(std::env::consts::ARCH));
    if let Ok(cpus) = std::thread::available_parallelism() {
        env.insert("cpus".into(), json!(cpus.get()));
    }
    if let Some(cpu) = cpu() {
        env.insert("cpu".into(), json!(cpu));
    }
    if let Some(gb) = memory_gb() {
        env.insert("memory_gb".into(), json!(gb));
    }
    let gpus = gpus();
    if !gpus.is_empty() {
        env.insert("gpus".into(), json!(gpus));
    }
    if let Some(Value::Object(extra)) = extra {
        env.extend(extra);
    }
    Facts {
        commit,
        dirty,
        command,
        host,
        env: Value::Object(env),
    }
}

/// Writes what differs from the commit into a file. False if there is nothing, or too much.
pub fn diff(into: &std::path::Path) -> bool {
    let Ok(file) = std::fs::File::create(into) else {
        return false;
    };
    let child = Command::new("git")
        .args(["diff", "HEAD"])
        .stdin(Stdio::null())
        .stdout(file)
        .stderr(Stdio::null())
        .spawn();
    let done = child.is_ok_and(|mut child| {
        let deadline = Instant::now() + 2 * WAIT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    });
    let size = std::fs::metadata(into).map_or(0, |meta| meta.len());
    let keep = done && size > 0 && size <= 20 * 1024 * 1024;
    if !keep {
        let _ = std::fs::remove_file(into);
    }
    keep
}

/// The command as typed: the program by its name, without the folders it lives in, then
/// its arguments. An interpreter's own path can be long and says nothing about the run.
fn command(mut args: impl Iterator<Item = String>) -> String {
    let program = args.next().unwrap_or_default();
    let name = std::path::Path::new(&program)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or(program);
    std::iter::once(name)
        .chain(args)
        .collect::<Vec<_>>()
        .join(" ")
}

fn cpu() -> Option<String> {
    let linux = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| {
            let line = text.lines().find(|l| l.starts_with("model name"))?;
            Some(line.split_once(':')?.1.trim().to_string())
        });
    linux.or_else(|| output("sysctl", &["-n", "machdep.cpu.brand_string"]))
}

fn memory_gb() -> Option<u64> {
    let linux = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            let line = text.lines().find(|l| l.starts_with("MemTotal"))?;
            let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
            Some((kb + 524_288) / 1_048_576)
        });
    linux.or_else(|| {
        let bytes: u64 = output("sysctl", &["-n", "hw.memsize"])?.parse().ok()?;
        Some((bytes + (1 << 29)) >> 30)
    })
}

/// NVIDIA cards, read from the driver's own files. No subprocess.
fn gpus() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir("/proc/driver/nvidia/gpus") else {
        return Vec::new();
    };
    let mut names: Vec<String> = dir
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("information")).ok())
        .filter_map(|text| {
            let line = text.lines().find(|l| l.starts_with("Model"))?;
            Some(line.split_once(':')?.1.trim().to_string())
        })
        .collect();
    names.sort();
    names
}

fn read(path: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.trim().to_string()).filter(|t| !t.is_empty())
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    run(program, args, true)
        .and_then(|(code, text)| (code == 0 && !text.is_empty()).then_some(text))
}

fn status(program: &str, args: &[&str]) -> Option<i32> {
    run(program, args, false).map(|(code, _)| code)
}

/// Runs a small command and gives up after two seconds. Only for commands that print little.
fn run(program: &str, args: &[&str], want_output: bool) -> Option<(i32, String)> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(if want_output {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + WAIT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut text = String::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = std::io::Read::read_to_string(&mut out, &mut text);
                }
                return Some((status.code()?, text.trim().to_string()));
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::command;

    #[test]
    fn the_command_names_the_program_without_its_folders() {
        let typed = |words: &[&str]| command(words.iter().map(|word| word.to_string()));
        assert_eq!(
            typed(&[
                "/Library/Frameworks/Python.app/Contents/MacOS/Python",
                "train.py",
                "--data",
                "/mnt/d"
            ]),
            "Python train.py --data /mnt/d"
        );
        assert_eq!(typed(&["python", "-"]), "python -");
        assert_eq!(typed(&[]), "");
    }
}
