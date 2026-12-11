// Adds to the charts: a readout under the pointer, shared by the charts of a screen that run
// along the same x, and a zoom by dragging across a chart. Nothing depends on it: without
// this file every screen reads the same.
const make = (tag, cls, text) => {
  const el = document.createElement(tag);
  el.className = cls;
  if (text !== undefined) el.textContent = text;
  return el;
};
const write = (v) => {
  const a = Math.abs(v);
  const places = a >= 100 || a === 0 ? 0 : Math.min(6, Math.max(0, 2 - Math.floor(Math.log10(a))));
  return v.toLocaleString("en-US", { maximumFractionDigits: places }).replace("-", "−");
};
// A path's points, in the plot's own 0 to 1000.
const points = (path) => {
  const flat = path.getAttribute("d").replace(/^M|Z$/g, "").trim().split(/\s+/).map(Number);
  const out = [];
  for (let i = 0; i + 1 < flat.length; i += 2) out.push([flat[i], flat[i + 1]]);
  return out;
};
// Which point of a line is nearest to a place across the plot.
const nearestAt = (line, at) => {
  let low = 0, high = line.length - 1;
  while (high - low > 1) {
    const mid = (low + high) >> 1;
    if (line[mid][0] < at) low = mid; else high = mid;
  }
  return Math.abs(line[low][0] - at) <= Math.abs(line[high][0] - at) ? low : high;
};
const nearest = (line, at) => line[nearestAt(line, at)];

const charts = [];
for (const el of document.querySelectorAll(".chart[data-r]")) {
  // "x0 x1 y0 y1", and on a log axis "log" and how far down the values above zero reach.
  const range = el.dataset.r.split(" ");
  const [x0, x1, y0, y1] = range.slice(0, 4).map(Number);
  const log = range[4] === "log", above = Number(range[5] || 1000);
  // Under a smoothed line lies the line as sent, faint: the readout gives both.
  const sent = new Map([...el.querySelectorAll("path[data-of]")].map((path) => [path.dataset.of, points(path)]));
  // A band holds, for each point of its line, the highest value sent there and then, back
  // along the line, the lowest. Where it runs off the plot, the true values come as words.
  const bands = new Map([...el.querySelectorAll("path[data-band]")].map((path) => {
    const edge = points(path), half = edge.length / 2;
    const cut = new Map(path.dataset.cut.split(";").filter(Boolean).map((part) => {
      const [at, low, high] = part.split(":");
      return [Number(at), [low, high]];
    }));
    return [path.dataset.band, { high: edge.slice(0, half), low: edge.slice(half).reverse(), cut }];
  }));
  const lines = [...el.querySelectorAll("path[data-n]")].map((path) => ({
    name: path.dataset.n,
    look: path.getAttribute("class").replace("ln", "sw"),
    points: points(path),
    sent: sent.get(path.dataset.n),
    band: bands.get(path.dataset.n),
  }));
  if (!lines.length) continue;
  const rule = make("i", "rule"), tip = make("div", "tip"), pick = make("i", "pick");
  el.append(rule, tip, pick);
  charts.push({ el, by: el.dataset.x || "", x0, x1, y0, y1, log, above, lines, rule, tip, pick });
}

// A place down a plot, 0 to 1000, back into a value.
const value = (chart, down) => {
  const { y0, y1, log, above } = chart;
  if (!log) return write(y1 - (down / 1000) * (y1 - y0));
  return down > above + 0.5 ? "≤ 0" : write(10 ** (y1 - (down / above) * (y1 - y0)));
};
const hide = (chart) => { chart.rule.style.display = chart.tip.style.display = "none"; };
// The readout of one chart at a place across it, 0 to 1000.
const show = (chart, at) => {
  const snap = nearest(chart.lines[0].points, at)[0];
  const rows = chart.lines
    .map((line) => ({ line, at: nearestAt(line.points, snap) }))
    .map((row) => ({ ...row, point: row.line.points[row.at] }))
    .filter((row) => Math.abs(row.point[0] - snap) < 12)
    .sort((a, b) => a.point[1] - b.point[1]);
  if (!rows.length) return hide(chart);
  const { tip, rule, x0, x1 } = chart;
  tip.replaceChildren(make("div", "at", write(x0 + (snap / 1000) * (x1 - x0))));
  for (const { line, at, point } of rows) {
    const row = make("div", "row");
    row.append(make("i", line.look), make("span", "", line.name), make("b", "", value(chart, point[1])));
    // What was sent: the value under a smoothed line, and the lowest and highest where a
    // point stands for several.
    const was = [];
    if (line.sent) was.push("sent " + value(chart, nearest(line.sent, snap)[1]));
    if (line.band && line.band.high[at]) {
      const [low, high] = line.band.cut.get(at) || [value(chart, line.band.low[at][1]), value(chart, line.band.high[at][1])];
      if (low !== high) was.push(low + " to " + high);
    }
    if (was.length) row.append(make("span", "was", was.join(" · ")));
    tip.append(row);
  }
  rule.style.left = snap / 10 + "%";
  rule.style.display = tip.style.display = "block";
  const right = snap > 550;
  tip.style.left = right ? "auto" : `calc(${snap / 10}% + 10px)`;
  tip.style.right = right ? `calc(${100 - snap / 10}% + 10px)` : "auto";
};
// Every chart along the same x reads at the same x.
const showAll = (from, at) => {
  const x = from.x0 + (at / 1000) * (from.x1 - from.x0);
  for (const chart of charts) {
    if (chart.by !== from.by) continue;
    const there = chart === from ? at : ((x - chart.x0) / (chart.x1 - chart.x0)) * 1000;
    if (there < -1 || there > 1001) hide(chart); else show(chart, Math.min(1000, Math.max(0, there)));
  }
};
const hideAll = (from) => { for (const chart of charts) if (chart.by === from.by) hide(chart); };

for (const chart of charts) {
  const { el, pick } = chart;
  const across = (event) => {
    const box = el.getBoundingClientRect();
    return Math.min(1, Math.max(0, (event.clientX - box.left) / box.width)) * 1000;
  };
  // A drag across the chart picks a stretch of x; letting go asks for the screen zoomed to it.
  let from = null, dragging = false;
  const stop = () => { from = null; dragging = false; pick.style.display = "none"; };
  el.addEventListener("pointerdown", (event) => {
    if (event.button) return;
    from = { at: across(event), x: event.clientX };
    el.setPointerCapture(event.pointerId);
    showAll(chart, from.at);
  });
  el.addEventListener("pointermove", (event) => {
    const at = across(event);
    if (from && Math.abs(event.clientX - from.x) > 6) dragging = true;
    if (!dragging) return showAll(chart, at);
    hideAll(chart);
    pick.style.left = Math.min(from.at, at) / 10 + "%";
    pick.style.width = Math.abs(at - from.at) / 10 + "%";
    pick.style.display = "block";
  });
  el.addEventListener("pointerup", (event) => {
    if (!dragging) return stop();
    const ends = [from.at, across(event)].sort((a, b) => a - b);
    stop();
    const [low, high] = ends.map((at) => Number((chart.x0 + (at / 1000) * (chart.x1 - chart.x0)).toPrecision(6)));
    if (!(high > low)) return;
    const url = new URL(location.href);
    url.searchParams.set("x", `${low},${high}`);
    if (chart.by) url.searchParams.set("by", chart.by); else url.searchParams.delete("by");
    location.assign(url);
  });
  el.addEventListener("pointercancel", stop);
  el.addEventListener("pointerleave", () => { if (!dragging) hideAll(chart); });
}
