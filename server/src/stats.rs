//! Small arithmetic and the way numbers are written. Nothing here knows about the database.

use std::cmp::Ordering;

/// The mean and the sample standard deviation of some values.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Stat {
    pub mean: f64,
    /// None when there is one value: one run shows no spread.
    pub sd: Option<f64>,
    pub n: usize,
}

pub fn stat(values: &[f64]) -> Option<Stat> {
    let n = values.len();
    if n == 0 {
        return None;
    }
    let mean = values.iter().sum::<f64>() / n as f64;
    let sd = (n > 1).then(|| {
        let squares: f64 = values.iter().map(|v| (v - mean).powi(2)).sum();
        (squares / (n - 1) as f64).sqrt()
    });
    Some(Stat { mean, sd, n })
}

/// Orders names the way a person reads them: "lookahead 2" before "lookahead 10".
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = 0u128;
                    while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                        n = n.saturating_mul(10).saturating_add(u128::from(d));
                        it.next();
                    }
                    n
                };
                match take(&mut a).cmp(&take(&mut b)) {
                    Ordering::Equal => {}
                    other => return other,
                }
            }
            (Some(x), Some(y)) => match x.to_lowercase().cmp(y.to_lowercase()) {
                Ordering::Equal => {
                    a.next();
                    b.next();
                }
                other => return other,
            },
        }
    }
}

/// How many decimals a value is written with: about four figures, never more than needed.
pub fn decimals(value: f64) -> usize {
    let size = value.abs();
    let most = match size {
        s if s >= 1000.0 => 0,
        s if s >= 100.0 => 1,
        s if s >= 10.0 => 2,
        s if s >= 1.0 => 3,
        _ => 4,
    };
    let text = format!("{value:.most$}");
    match text.split_once('.') {
        Some((_, tail)) => tail.trim_end_matches('0').len(),
        None => 0,
    }
}

/// A number with a fixed count of decimals, a real minus sign and commas in the thousands.
pub fn fixed(value: f64, decimals: usize) -> String {
    if !value.is_finite() {
        return "–".into();
    }
    let text = format!("{:.decimals$}", value.abs());
    let (whole, tail) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::new();
    if value < 0.0 && text.bytes().any(|b| b.is_ascii_digit() && b != b'0') {
        out.push('−');
    }
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    if !tail.is_empty() {
        out.push('.');
        out.push_str(tail);
    }
    out
}

/// A number as a person would write it. Very small values keep two figures.
pub fn num(value: f64) -> String {
    if value != 0.0 && value.abs() < 0.001 && value.is_finite() {
        return format!("{value:.1e}").replace('-', "−");
    }
    fixed(value, decimals(value))
}

/// The marks of an axis as words. Written as plainly as `num` does when that tells them
/// apart; when marks are close together, with as many more figures as it takes.
pub fn labels(marks: &[f64]) -> Vec<String> {
    let distinct = |texts: &[String]| (1..texts.len()).all(|i| !texts[..i].contains(&texts[i]));
    let plain: Vec<String> = marks.iter().map(|m| num(*m)).collect();
    if distinct(&plain) {
        return plain;
    }
    let small = marks.iter().all(|m| m.abs() < 0.001);
    (1..=8)
        .map(|places| {
            marks
                .iter()
                .map(|m| {
                    if small && *m != 0.0 {
                        format!("{m:.places$e}").replace('-', "−")
                    } else {
                        fixed(*m, places)
                    }
                })
                .collect::<Vec<String>>()
        })
        .find(|texts| distinct(texts))
        .unwrap_or(plain)
}

/// "212 ± 9", "0.412 ± 0.011": the spread keeps two figures, one from 100 up, and the mean
/// is written to the same decimals.
pub fn plus_minus(stat: &Stat) -> String {
    match stat.sd {
        Some(sd) if sd > 0.0 && sd.is_finite() => {
            let places = (1.0 - sd.log10().floor()).clamp(0.0, 6.0) as usize;
            let places = if stat.mean.abs() >= 100.0 { 0 } else { places };
            format!("{} ± {}", fixed(stat.mean, places), fixed(sd, places))
        }
        Some(_) => format!("{} ± 0", num(stat.mean)),
        None => num(stat.mean),
    }
}

/// A number at three figures, for a label on a chart: 0.512, 17.4, 2,431.
pub fn short(value: f64) -> String {
    if value == 0.0 || !value.is_finite() || value.abs() >= 100.0 {
        return fixed(value, 0);
    }
    let places = (2.0 - value.abs().log10().floor()).clamp(0.0, 6.0) as usize;
    let text = fixed(value, places);
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// A signed number: "+12", "−0.03".
pub fn signed(value: f64) -> String {
    let text = num(value);
    if value > 0.0 {
        format!("+{text}")
    } else {
        text
    }
}

/// A length of time: "38 s", "41 min", "2 h 10 min", "3 d 4 h".
pub fn duration(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    match s {
        0..90 => format!("{s} s"),
        90..5400 => format!("{} min", (s + 30) / 60),
        5400..172_800 => match ((s + 30) / 60 / 60, (s + 30) / 60 % 60) {
            (h, 0) => format!("{h} h"),
            (h, m) => format!("{h} h {m} min"),
        },
        _ => match (s / 86_400, s % 86_400 / 3600) {
            (d, 0) => format!("{d} d"),
            (d, h) => format!("{d} d {h} h"),
        },
    }
}

/// How long ago: "now", "12 min ago", "5 h ago", "2 d ago".
pub fn ago(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    match s {
        0..90 => "now".into(),
        90..5400 => format!("{} min ago", s / 60),
        5400..172_800 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86_400),
    }
}

/// Round steps for an axis: a low and a high that enclose the data, and the ticks between.
pub fn ticks(low: f64, high: f64, about: usize) -> (f64, f64, Vec<f64>) {
    if !(low.is_finite() && high.is_finite()) {
        return (0.0, 1.0, vec![0.0, 1.0]);
    }
    let (low, high) = if high > low {
        (low, high)
    } else {
        let pad = if low == 0.0 { 1.0 } else { low.abs() * 0.1 };
        (low - pad, low + pad)
    };
    let rough = (high - low) / about.max(1) as f64;
    let power = 10f64.powf(rough.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|m| m * power)
        .find(|step| *step >= rough)
        .unwrap_or(10.0 * power);
    let first = (low / step).floor() * step;
    let last = (high / step).ceil() * step;
    let count = ((last - first) / step).round() as usize;
    let marks = (0..=count).map(|i| first + step * i as f64).collect();
    (first, last, marks)
}

/// Marks for a log axis over positive values: the two ends as powers of ten, and the values to
/// mark between them. Inside one decade the marks are plain round steps. Up to a few decades
/// the ends sit on 1, 2 or 5 so the plot stays tight around the data, and the powers of ten
/// between them are marked. Beyond that, ends and marks are powers of ten.
pub fn log_ticks(low: f64, high: f64) -> (f64, f64, Vec<f64>) {
    if !(low.is_finite() && high.is_finite() && low > 0.0 && high > 0.0) {
        return (0.0, 1.0, vec![1.0, 10.0]);
    }
    let (low, high) = if high > low {
        (low, high)
    } else {
        (low / 1.25, low * 1.25)
    };
    let decades = (high / low).log10();
    if decades < 1.0 {
        // Finer steps than a linear axis takes: on a log axis a wide first step is mostly empty.
        let (first, last, marks) = ticks(low, high, 5);
        let first = if first > 0.0 { first } else { low };
        let marks = marks.into_iter().filter(|m| *m >= first).collect();
        return (first.log10(), last.log10(), marks);
    }
    let tight = decades <= 2.5;
    // Past eight decades a mark on every power of ten is too many.
    let every = (decades / 8.0).ceil().max(1.0) as i32;
    let (from, to) = (
        low.log10().floor() as i32 - 1,
        high.log10().ceil() as i32 + 1,
    );
    let powers: Vec<f64> = (from..=to)
        .filter(|power| power.rem_euclid(every) == 0)
        .map(|power| 10f64.powi(power))
        .collect();
    let ends: Vec<f64> = if tight {
        (from..=to)
            .flat_map(|power| [1.0, 2.0, 5.0].map(|m| m * 10f64.powi(power)))
            .collect()
    } else {
        powers.clone()
    };
    // A hair of slack, so a value that is a mark up to rounding counts as on it.
    let first = ends
        .iter()
        .copied()
        .rfind(|m| *m <= low * (1.0 + 1e-9))
        .unwrap_or(low);
    let last = ends
        .iter()
        .copied()
        .find(|m| *m >= high * (1.0 - 1e-9))
        .unwrap_or(high);
    let mut marks = vec![first];
    marks.extend(
        powers
            .into_iter()
            .filter(|m| *m > first * 1.5 && *m < last / 1.5),
    );
    marks.push(last);
    (first.log10(), last.log10(), marks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_value_has_no_spread() {
        assert_eq!(stat(&[]), None);
        assert_eq!(stat(&[3.0]).unwrap().sd, None);
        let s = stat(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]).unwrap();
        assert_eq!(s.mean, 5.0);
        assert!((s.sd.unwrap() - 2.138).abs() < 0.001);
    }

    #[test]
    fn names_sort_as_read() {
        let mut names = vec!["lookahead 10", "no lookahead", "lookahead 2", "Lookahead 4"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(
            names,
            ["lookahead 2", "Lookahead 4", "lookahead 10", "no lookahead"]
        );
    }

    #[test]
    fn a_log_axis_marks_decades_or_one_two_five() {
        // Many decades: powers of ten only.
        let (lo, hi, marks) = log_ticks(0.0004, 3.2);
        assert_eq!((lo, hi), (-4.0, 1.0));
        assert_eq!(marks.len(), 6);
        // A few decades: the ends on 1, 2 or 5, the powers of ten marked between.
        let (lo, hi, marks) = log_ticks(0.4, 37.0);
        assert!((lo - 0.2f64.log10()).abs() < 1e-9 && (hi - 50f64.log10()).abs() < 1e-9);
        assert_eq!(marks.len(), 4);
        assert!((marks[1] - 1.0).abs() < 1e-9 && (marks[2] - 10.0).abs() < 1e-9);
        // Inside one decade: round steps, as on a linear axis.
        let (lo, hi, marks) = log_ticks(0.41, 0.58);
        assert!((10f64.powf(lo) - 0.4).abs() < 1e-9 && (10f64.powf(hi) - 0.6).abs() < 1e-9);
        assert_eq!(marks.len(), 5);
        // One value, and nonsense: still an axis.
        assert!(log_ticks(5.0, 5.0).2.iter().any(|m| (*m - 5.0).abs() < 1.5));
        assert_eq!(log_ticks(-1.0, 0.0).2.len(), 2);
        // Twenty decades stay readable.
        assert!(log_ticks(1e-10, 1e10).2.len() <= 9);
    }

    #[test]
    fn marks_that_are_close_are_still_told_apart() {
        assert_eq!(labels(&[0.0, 0.5, 1.0]), ["0", "0.5", "1"]);
        assert_eq!(
            labels(&[2.5e-4, 2.55e-4, 2.6e-4, 2.65e-4]),
            ["2.50e−4", "2.55e−4", "2.60e−4", "2.65e−4"]
        );
        assert_eq!(labels(&[429.0, 429.5, 430.0]), ["429", "429.5", "430"]);
        assert_eq!(labels(&[2431.2, 2431.4]), ["2,431.2", "2,431.4"]);
        assert_eq!(labels(&[1e-4, 2e-4, 3e-4]), ["1.0e−4", "2.0e−4", "3.0e−4"]);
    }

    #[test]
    fn numbers_are_written_plainly() {
        assert_eq!(num(207.0), "207");
        assert_eq!(num(2431.4), "2,431");
        assert_eq!(num(212.46), "212.5");
        assert_eq!(num(16.94), "16.94");
        assert_eq!(num(0.41234), "0.4123");
        assert_eq!(num(-0.5), "−0.5");
        assert_eq!(num(0.000032), "3.2e−5");
        assert_eq!(num(1_234_567.0), "1,234,567");
        assert_eq!(num(-0.00001 * 0.0), "0");
        assert_eq!(signed(12.0), "+12");
        let s = Stat {
            mean: 0.412,
            sd: Some(0.0112),
            n: 12,
        };
        assert_eq!(plus_minus(&s), "0.412 ± 0.011");
        assert_eq!(
            plus_minus(&Stat {
                mean: 212.4,
                sd: Some(9.3),
                n: 12
            }),
            "212 ± 9"
        );
        assert_eq!(
            plus_minus(&Stat {
                mean: 17.37,
                sd: Some(0.68),
                n: 12
            }),
            "17.37 ± 0.68"
        );
        assert_eq!(
            plus_minus(&Stat {
                mean: 2487.2,
                sd: Some(87.4),
                n: 12
            }),
            "2,487 ± 87"
        );
        assert_eq!(
            plus_minus(&Stat {
                mean: 3.0,
                sd: None,
                n: 1
            }),
            "3"
        );
        assert_eq!(
            (short(0.5121), short(17.37), short(2431.4), short(5.0)),
            ("0.512".into(), "17.4".into(), "2,431".into(), "5".into())
        );
    }

    #[test]
    fn times_are_written_plainly() {
        assert_eq!(duration(38.0), "38 s");
        assert_eq!(duration(2460.0), "41 min");
        assert_eq!(duration(7800.0), "2 h 10 min");
        assert_eq!(duration(7200.0), "2 h");
        assert_eq!(duration(273_600.0), "3 d 4 h");
        assert_eq!(ago(10.0), "now");
        assert_eq!(ago(200_000.0), "2 d ago");
    }

    #[test]
    fn axes_get_round_steps() {
        assert_eq!(
            ticks(14.2, 39.0, 3),
            (10.0, 40.0, vec![10.0, 20.0, 30.0, 40.0])
        );
        assert_eq!(ticks(0.21, 1.66, 3).2, vec![0.0, 0.5, 1.0, 1.5, 2.0]);
        let (low, high, _) = ticks(5.0, 5.0, 3);
        assert!(low < 5.0 && high > 5.0);
    }
}
