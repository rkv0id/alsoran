//! Charts drawn by the server. The plot is an SVG that stretches with the screen; the words
//! around it are plain HTML at their own size, placed by percentages. No script.

use crate::stats::{num, short, ticks, Stat};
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

/// `named`: write a name and a value at the highest and the lowest end.
pub fn lines(label: &str, lines: &[Line], x: (f64, f64), y: (f64, f64), named: bool) -> Markup {
    let (y0, y1, y_marks) = ticks(y.0, y.1, 3);
    let (x0, x1) = if x.1 > x.0 { x } else { (x.0, x.0 + 1.0) };
    let x_marks: Vec<f64> = ticks(x0, x1, 4)
        .2
        .into_iter()
        .filter(|m| *m >= x0 && *m <= x1)
        .collect();
    let px = |x: f64| (x - x0) / (x1 - x0) * 100.0;
    let py = |y: f64| (y1 - y) / (y1 - y0) * 100.0;
    let at = |x: f64, y: f64| format!("{:.1} {:.1}", px(x) * 10.0, py(y) * 10.0);

    let mut svg = String::new();
    for mark in &y_marks {
        let _ = write!(
            svg,
            r#"<path class="g" d="M0 {0:.1}H1000"/>"#,
            py(*mark) * 10.0
        );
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
        div.chart data-r=(format!("{x0} {x1} {y0} {y1}")) {
            (PreEscaped(format!(r#"<svg viewBox="0 0 1000 1000" preserveAspectRatio="none" role="img" aria-label="{}">{svg}</svg>"#, label.replace(['"', '<', '&'], " "))))
            @for mark in &y_marks {
                span.yt style=(format!("top:{:.2}%", py(*mark))) { (num(*mark)) }
            }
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
