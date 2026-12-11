//! Charts drawn by the server. The plot is an SVG that stretches with the screen; the words
//! around it are plain HTML at their own size, placed by percentages. No script.

use crate::stats::{log_ticks, num, short, ticks, Stat};
use maud::{html, Markup, PreEscaped};
use std::fmt::Write;

pub struct Line {
    pub name: String,
    /// "c0" to "c3", or "cg" for grey.
    pub class: &'static str,
    pub dashed: bool,
    /// x, y, spread.
    pub points: Vec<(f64, f64, Option<f64>)>,
    /// Extra thin lines in the same colour: runs still running.
    pub thin: Vec<Vec<(f64, f64)>>,
}

/// Four hues, then the same four dashed, then grey.
pub fn class(colour: Option<usize>) -> (&'static str, bool) {
    match colour {
        Some(i) if i < 8 => (["c0", "c1", "c2", "c3"][i % 4], i >= 4),
        _ => ("cg", false),
    }
}

/// How much of a log plot's height holds the values above zero, when some are not: the rest
/// is a strip at the bottom where everything at or below zero sits.
const ABOVE: f64 = 92.0;

/// The curves an address asks to see on a log axis: the value of its `log` part.
pub fn logs(asked: Option<&str>) -> Vec<String> {
    asked
        .into_iter()
        .flat_map(|list| list.split(','))
        .filter(|key| !key.is_empty())
        .map(|key| key.replace("%2C", ",").replace("%25", "%"))
        .collect()
}

/// The `log` part of an address for these curves; none, and the address has no such part.
pub fn listed(logs: &[String]) -> Option<String> {
    let list: Vec<String> = logs
        .iter()
        .map(|key| key.replace('%', "%25").replace(',', "%2C"))
        .collect();
    (!list.is_empty()).then(|| list.join(","))
}

/// The `log` part of an address with one curve switched: on if it was off, off if it was on.
pub fn switched(logs: &[String], key: &str) -> Option<String> {
    let mut keys: Vec<String> = logs.iter().filter(|k| *k != key).cloned().collect();
    if keys.len() == logs.len() {
        keys.push(key.to_string());
    }
    listed(&keys)
}

/// The link beside a chart that switches its axis. `href` is the same screen with the switch made.
pub fn scale_link(href: &str, log: bool) -> Markup {
    html! { a.scale href=(href) { @if log { "linear scale" } @else { "log scale" } } }
}

/// `named`: write a name and a value at the highest and the lowest end.
/// `log`: a log axis for the values. Everything at or below zero then sits on a strip at the
/// bottom, so nothing that was sent leaves the plot.
pub fn lines(
    label: &str,
    lines: &[Line],
    x: (f64, f64),
    y: (f64, f64),
    named: bool,
    log: bool,
) -> Markup {
    // The values a log axis has to hold: the lines themselves, not their bands.
    let values = || {
        lines.iter().flat_map(|l| {
            l.points
                .iter()
                .map(|p| p.1)
                .chain(l.thin.iter().flatten().map(|p| p.1))
        })
    };
    let positive = values()
        .filter(|v| *v > 0.0 && v.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |a, v| {
            (a.0.min(v), a.1.max(v))
        });
    let log = log && positive.0.is_finite();
    let strip = log && values().any(|v| v <= 0.0);
    let (y0, y1, mut y_marks) = if log {
        log_ticks(positive.0, positive.1)
    } else {
        ticks(y.0, y.1, 3)
    };
    // Above the strip, a lowest mark that is no power of ten would crowd the strip's own.
    if strip && y_marks.len() > 2 && y_marks[0].log10().fract().abs() > 1e-9 {
        y_marks.remove(0);
    }
    let (x0, x1) = if x.1 > x.0 { x } else { (x.0, x.0 + 1.0) };
    let x_marks: Vec<f64> = ticks(x0, x1, 4)
        .2
        .into_iter()
        .filter(|m| *m >= x0 && *m <= x1)
        .collect();
    let above = if strip { ABOVE } else { 100.0 };
    let px = |x: f64| (x - x0) / (x1 - x0) * 100.0;
    let py = |y: f64| {
        if !log {
            (y1 - y) / (y1 - y0) * 100.0
        } else if y > 0.0 {
            // A band may reach above or below the axis: it stops at the edge.
            ((y1 - y.log10()) / (y1 - y0) * above).clamp(0.0, above)
        } else {
            100.0
        }
    };
    let at = |x: f64, y: f64| format!("{:.1} {:.1}", px(x) * 10.0, py(y) * 10.0);

    let mut svg = String::new();
    for mark in &y_marks {
        let _ = write!(
            svg,
            r#"<path class="g" d="M0 {0:.1}H1000"/>"#,
            py(*mark) * 10.0
        );
    }
    if strip {
        svg.push_str(r#"<path class="g" d="M0 1000H1000"/>"#);
    }
    // Grey first and the first row last, so the rows a reader looks at first lie on top.
    let order = || {
        lines
            .iter()
            .rev()
            .filter(|l| l.class == "cg")
            .chain(lines.iter().rev().filter(|l| l.class != "cg"))
    };
    for line in order().filter(|l| l.points.iter().any(|p| p.2.is_some())) {
        let up = line
            .points
            .iter()
            .map(|p| at(p.0, p.1 + p.2.unwrap_or(0.0)));
        let down = line
            .points
            .iter()
            .rev()
            .map(|p| at(p.0, p.1 - p.2.unwrap_or(0.0)));
        let d: Vec<String> = up.chain(down).collect();
        let _ = write!(
            svg,
            r#"<path class="bd {}" d="M{}Z"/>"#,
            line.class,
            d.join(" ")
        );
    }
    for line in order() {
        let dash = if line.dashed { " dash" } else { "" };
        for thin in line.thin.iter().filter(|t| !t.is_empty()) {
            let d: Vec<String> = thin.iter().map(|p| at(p.0, p.1)).collect();
            let _ = write!(
                svg,
                r#"<path class="ln thin {}{dash}" d="M{}"/>"#,
                line.class,
                d.join(" ")
            );
        }
        if !line.points.is_empty() {
            let d: Vec<String> = line.points.iter().map(|p| at(p.0, p.1)).collect();
            let name = line
                .name
                .replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;");
            let _ = write!(
                svg,
                r#"<path class="ln {}{dash}" data-n="{name}" d="M{}"/>"#,
                line.class,
                d.join(" ")
            );
        }
    }

    // Where each coloured line ends: a dot, and a name on the highest and the lowest.
    let ends: Vec<(&Line, f64, f64)> = lines
        .iter()
        .filter(|l| l.class != "cg")
        .filter_map(|l| l.points.last().map(|p| (l, p.0, p.1)))
        .collect();
    let top = ends
        .iter()
        .max_by(|a, b| a.2.total_cmp(&b.2))
        .map(|e| e.0.name.as_str());
    let bottom = ends
        .iter()
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|e| e.0.name.as_str())
        .filter(|_| ends.len() > 1);
    html! {
        // The ranges let the hover script turn a place on the plot back into values.
        // On a log axis the two ends are powers of ten, and the last number is how far down
        // the plot the values above zero reach.
        @let range = if log { format!("{x0} {x1} {y0} {y1} log {}", above * 10.0) } else { format!("{x0} {x1} {y0} {y1}") };
        div.chart data-r=(range) {
            (PreEscaped(format!(r#"<svg viewBox="0 0 1000 1000" preserveAspectRatio="none" role="img" aria-label="{}">{svg}</svg>"#, label.replace(['"', '<', '&'], " "))))
            @for mark in &y_marks {
                span.yt style=(format!("top:{:.2}%", py(*mark))) { (num(*mark)) }
            }
            @if strip { span.yt style="top:100%" { "≤ 0" } }
            @for mark in &x_marks {
                @let place = px(*mark);
                span.xt.first[place < 0.5].last[place > 99.5] style=(format!("left:{place:.2}%")) { (num(*mark)) }
            }
            @for (line, x, y) in &ends {
                @let (left, down) = (px(*x), py(*y));
                i.end.(line.class) style=(format!("left:{left:.2}%;top:{down:.2}%")) title=(format!("{}: {}", line.name, short(*y))) {}
                @let name = Some(line.name.as_str());
                @if named && (name == top || name == bottom) {
                    // Above the highest end and below the lowest, unless that would leave the plot.
                    @let above = if name == top { down > 9.0 } else { down > 91.0 };
                    span.lab.up[above].dn[!above] style=(format!("right:{:.2}%;top:{down:.2}%", 100.0 - left)) {
                        (line.name) " " (short(*y))
                    }
                }
            }
        }
    }
}

/// One row's mean and spread on a shared scale, with the baseline's mean as a dashed line.
/// Plain boxes placed by percentages, so the plot takes whatever width the table has to spare.
pub fn whisker(stat: Option<&Stat>, scale: (f64, f64), baseline: Option<f64>) -> Markup {
    let at = |v: f64| ((v - scale.0) / (scale.1 - scale.0) * 100.0).clamp(0.0, 100.0);
    html! {
        div.rp {
            @if let Some(base) = baseline { i.b style=(format!("left:{:.2}%", at(base))) {} }
            @if let Some(stat) = stat {
                @if let Some(sd) = stat.sd {
                    @let (from, to) = (at(stat.mean - sd), at(stat.mean + sd));
                    i.w style=(format!("left:{from:.2}%;width:{:.2}%", to - from)) {}
                }
                i.d style=(format!("left:{:.2}%", at(stat.mean))) title=(crate::stats::plus_minus(stat)) {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[(f64, f64)]) -> Line {
        Line {
            name: "a".into(),
            class: "c0",
            dashed: false,
            points: points.iter().map(|p| (p.0, p.1, None)).collect(),
            thin: Vec::new(),
        }
    }

    #[test]
    fn the_log_part_of_an_address_names_curves_whatever_their_names() {
        let none: Vec<String> = Vec::new();
        assert_eq!(switched(&none, "loss").as_deref(), Some("loss"));
        let both = logs(switched(&logs(Some("loss")), "a,b 100%").as_deref());
        assert_eq!(both, ["loss", "a,b 100%"]);
        assert_eq!(switched(&both, "loss").as_deref(), Some("a%2Cb 100%25"));
        assert_eq!(switched(&logs(Some("loss")), "loss"), None);
        assert!(logs(Some("")).is_empty() && logs(None).is_empty());
    }

    #[test]
    fn a_log_axis_places_decades_evenly() {
        let drawn = lines(
            "loss",
            &[line(&[(0.0, 100.0), (1.0, 10.0), (2.0, 1.0)])],
            (0.0, 2.0),
            (1.0, 100.0),
            false,
            true,
        )
        .into_string();
        // 100, 10 and 1 sit at the top, the middle and the bottom.
        assert!(
            drawn.contains(r#"d="M0.0 0.0 500.0 500.0 1000.0 1000.0""#),
            "{drawn}"
        );
        assert!(drawn.contains(r#"data-r="0 2 0 2 log 1000""#));
        // The same points on a linear axis: 10 sits near the bottom.
        let linear = lines(
            "loss",
            &[line(&[(0.0, 100.0), (1.0, 10.0), (2.0, 1.0)])],
            (0.0, 2.0),
            (1.0, 100.0),
            false,
            false,
        )
        .into_string();
        assert!(linear.contains("500.0 900.0") && !linear.contains("log"));
    }

    #[test]
    fn values_at_or_below_zero_stay_on_a_log_plot_in_a_strip() {
        let drawn = lines(
            "left",
            &[line(&[(0.0, 10.0), (1.0, 1.0), (2.0, 0.0), (3.0, -4.0)])],
            (0.0, 3.0),
            (-4.0, 10.0),
            false,
            true,
        )
        .into_string();
        // 10 at the top, 1 where the values above zero end, zero and less on the bottom line.
        assert!(
            drawn.contains("0.0 0.0 333.3 920.0 666.7 1000.0 1000.0 1000.0"),
            "{drawn}"
        );
        assert!(drawn.contains("≤ 0") && drawn.contains("log 920"));
        // Nothing above zero: a log axis has nothing to hold, so the plot stays linear.
        let flat = lines(
            "left",
            &[line(&[(0.0, 0.0), (1.0, -1.0)])],
            (0.0, 1.0),
            (-1.0, 0.0),
            false,
            true,
        )
        .into_string();
        assert!(!flat.contains("log"));
    }
}
