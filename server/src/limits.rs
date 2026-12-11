//! Limits from the spec. Defaults for now; they become settings with the deployment.

pub const BATCH_BYTES: usize = 1024 * 1024;
pub const RUN_ID: usize = 64;
pub const NAME: usize = 64;
pub const VARIANT: usize = 80;
pub const TITLE: usize = 80;
pub const NOTE: usize = 280;
pub const RUN_NOTE: usize = 2000;
pub const PAGE: usize = 50_000;
pub const REASON: usize = 200;
pub const COMMAND: usize = 2000;
pub const DATA_VERSION: usize = 80;
pub const KEY: usize = 100;
pub const CONFIG_BYTES: usize = 64 * 1024;
pub const ENV_BYTES: usize = 16 * 1024;
pub const REPEAT_BYTES: usize = 1024;
pub const REPEAT_KEYS: usize = 8;
pub const NUMBERS: i64 = 500;
pub const CURVES: i64 = 200;
/// Stretches kept for each doubling of a curve's length, unless ALSORAN_CURVE_DETAIL says
/// otherwise. A curve is whole up to twice this many points.
pub const CURVE_DETAIL: i64 = 1024;
/// Distributions a run may hold, the bins one snapshot is kept with, and the most it may send.
pub const DISTS: i64 = 100;
pub const BINS: usize = 64;
pub const BINS_SENT: usize = 512;
/// A point's time since its run started is dropped when it is not within ten years.
pub const SINCE_MAX: f64 = 315_360_000.0;
pub const CHUNK: usize = 256;
pub const HOST: usize = 100;
pub const COMMIT: usize = 64;
pub const UNIT: usize = 16;
/// Client times outside 1970..2100 (unix seconds) are dropped and the server's clock is used.
pub const TIME_MAX: f64 = 4_102_444_800.0;
/// Files: one file, a path, and what one run, experiment or project may hold.
pub const FILE_BYTES: u64 = 20 * 1024 * 1024;
pub const FILE_PATH: usize = 200;
pub const RUN_FILES: i64 = 200;
pub const PAGE_FILES: i64 = 100;
pub const OWNER_BYTES: i64 = 200 * 1024 * 1024;
