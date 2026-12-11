//! Times a run against an address that never answers. `cargo run --release --example away`
use alsoran::{Options, Run};
use std::time::Instant;

fn main() {
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "http://10.255.255.1".into());
    let dir = std::env::temp_dir().join(format!("alsoran-away-{}", std::process::id()));
    let started = Instant::now();
    let run = Run::start(Options {
        url: Some(url.clone()),
        dir: Some(dir.clone()),
        ..Options::new("tests", "away")
    });
    println!(
        "start      {:>8.1} ms",
        started.elapsed().as_secs_f64() * 1e3
    );
    let logging = Instant::now();
    for step in 0..1_000_000 {
        run.point("loss", f64::from(step), 0.5);
    }
    println!(
        "1M points  {:>8.1} ms",
        logging.elapsed().as_secs_f64() * 1e3
    );
    let ending = Instant::now();
    run.finish();
    println!(
        "finish     {:>8.1} ms  (tracker at {url})",
        ending.elapsed().as_secs_f64() * 1e3
    );
    println!("left in    {}", dir.display());
}
