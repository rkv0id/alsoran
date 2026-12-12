# alsoran for Rust

The run side of [alsoran](https://github.com/rkv0id/alsoran), a very light experiment tracker.
A run is written to a local file first and sent in the background. A log call copies a line into
memory; nothing waits on the network, and nothing fails because the tracker is away.

```rust
use alsoran::{Options, Run};

let run = Run::start(Options {
    variant: Some("lookahead-4".into()),
    ..Options::new("brain", "lookahead-sweep")
});
for step in 0..1000 {
    run.log(step as f64, &[("loss", 1.0 / (step as f64 + 1.0))]);
}
run.number("mistakes_after_1000", 12.0);
run.histogram("weights", &weights, Some(1000.0));
run.finish();
```

`histogram` reduces the values to 64 bins before anything is sent. A metric can name the chart
it is drawn in, so several curves share one.

The tracker's address comes from `Options::url` or `ALSORAN_URL`. With neither, the run only
writes its file under `~/.alsoran` (or `ALSORAN_DIR`). Plain HTTP is built in; turn the `tls`
feature on for an `https://` address.
