// Adds to the charts: a readout under the pointer, shared by the charts of a screen that run
// along the same x; a zoom by dragging across a chart, undone by a double-click; and the
// smoothing form asking as soon as it changes. Nothing depends on it: without this file
// every screen reads the same.
{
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
const two = (n) => String(Math.floor(n)).padStart(2, "0");
// A length of time, and a time of day in a zone `offset` seconds ahead of UTC.
const lasting = (s) => {
  if (s < 120) return write(s) + " s";
  if (s < 7200) return Math.floor(s / 60) + " min " + two(s % 60) + " s";
  if (s < 172800) return Math.floor(s / 3600) + " h " + two((s / 60) % 60) + " min";
  return Math.floor(s / 86400) + " d " + Math.floor((s / 3600) % 24) + " h";
};
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const clock = (unix, offset) => {
  const d = new Date((unix + offset) * 1000);
  return `${d.getUTCDate()} ${MONTHS[d.getUTCMonth()]} ${two(d.getUTCHours())}:${two(d.getUTCMinutes())}:${two(d.getUTCSeconds())}`;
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

// What a chart says of itself, and what the script adds to it.
const read = (el) => {
  // "x0 x1 y0 y1", and on a log axis "log" and how far down the values above zero reach.
  const range = el.dataset.r.split(" ");
  const [x0, x1, y0, y1] = range.slice(0, 4).map(Number);
  const log = range[4] === "log", above = Number(range[5] || 1000);
  // Across: "lin" or "log", how wide the strip for what is at or below zero is, what x is
  // (a number, seconds since the start, the time of day) and the zone of that time.
  const ax = (el.dataset.ax || "lin 0 n 0").split(" ");
  const across = { log: ax[0] === "log", left: Number(ax[1]), kind: ax[2], offset: Number(ax[3]) };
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
    look: path.getAttribute("class").replace("ln", "sw").replace(" guest", ""),
    points: points(path),
    sent: sent.get(path.dataset.n),
    band: bands.get(path.dataset.n),
    // A line fitted to the plot against its own axis: its lowest and highest value.
    own: path.dataset.y ? path.dataset.y.split(" ").map(Number) : null,
  }));
  if (!lines.length) return null;
  const bare = [...bands].filter(([name]) => !lines.some((line) => line.name === name));
  const rule = make("i", "rule"), tip = make("div", "tip"), pick = make("i", "pick");
  el.append(rule, tip, pick);
  return { el, by: el.dataset.x || "", x0, x1, y0, y1, log, above, across, lines, bare, rule, tip, pick };
};

// A place across a plot, 0 to 1000, as the x it stands for, and back.
const xAt = (chart, at) => {
  const { x0, x1, across } = chart;
  if (!across.log) return x0 + (at / 1000) * (x1 - x0);
  if (at < across.left) return 0;
  return 10 ** (x0 + ((at - across.left) / (1000 - across.left)) * (x1 - x0));
};
const atX = (chart, x) => {
  const { x0, x1, across } = chart;
  if (!across.log) return ((x - x0) / (x1 - x0)) * 1000;
  if (x <= 0) return 0;
  return across.left + ((Math.log10(x) - x0) / (x1 - x0)) * (1000 - across.left);
};
const xWords = (chart, at) => {
  const { kind, offset, log, left } = chart.across;
  if (log && left > 0 && at < left) return "≤ 0";
  const x = xAt(chart, at);
  return kind === "e" ? lasting(x) : kind === "c" ? clock(x, offset) : write(x);
};
// A place down a plot, 0 to 1000, back into a value.
const value = (chart, down, own) => {
  if (own) return write(own[1] - ((down - 40) / 920) * (own[1] - own[0]));
  const { y0, y1, log, above } = chart;
  if (!log) return write(y1 - (down / 1000) * (y1 - y0));
  return down > above + 0.5 ? "≤ 0" : write(10 ** (y1 - (down / above) * (y1 - y0)));
};

let charts = [];
const hide = (chart) => {
  chart.rule.style.display = chart.tip.style.display = "none";
  chart.el.dispatchEvent(new CustomEvent("unread"));
};
// The readout of one chart at a place across it, 0 to 1000.
const show = (chart, at) => {
  // The place of whichever line has a point nearest the pointer.
  const snap = chart.lines
    .map((line) => nearest(line.points, at)[0])
    .reduce((best, x) => (Math.abs(x - at) < Math.abs(best - at) ? x : best));
  const rows = chart.lines
    .map((line) => ({ line, at: nearestAt(line.points, snap) }))
    .map((row) => ({ ...row, point: row.line.points[row.at] }))
    .filter((row) => Math.abs(row.point[0] - snap) < 12)
    .sort((a, b) => a.point[1] - b.point[1]);
  if (!rows.length) return hide(chart);
  const { tip, rule } = chart;
  tip.replaceChildren(make("div", "at", xWords(chart, snap)));
  for (const { line, at, point } of rows) {
    const row = make("div", "row");
    row.append(make("i", line.look), make("span", "", line.name), make("b", "", value(chart, point[1], line.own)));
    // What was sent: the value under a smoothed line, and the lowest and highest where a
    // point stands for several.
    const was = [];
    if (line.sent) was.push("sent " + value(chart, nearest(line.sent, snap)[1], line.own));
    if (line.band && line.band.high[at]) {
      const [low, high] = line.band.cut.get(at) || [value(chart, line.band.low[at][1]), value(chart, line.band.high[at][1])];
      if (low !== high) was.push(low + " to " + high);
    }
    if (was.length) row.append(make("span", "was", was.join(" · ")));
    tip.append(row);
  }
  // A band with no line of its own says its range.
  for (const [name, band] of chart.bare) {
    const at = nearestAt(band.high, snap);
    if (Math.abs(band.high[at][0] - snap) >= 12) continue;
    const row = make("div", "row");
    row.append(make("span", "", name), make("b", "", value(chart, band.low[at][1]) + " to " + value(chart, band.high[at][1])));
    tip.append(row);
  }
  chart.el.dispatchEvent(new CustomEvent("read", { detail: { x: xAt(chart, snap), words: xWords(chart, snap) } }));
  rule.style.left = snap / 10 + "%";
  rule.style.display = tip.style.display = "block";
  const right = snap > 550;
  tip.style.left = right ? "auto" : `calc(${snap / 10}% + 10px)`;
  tip.style.right = right ? `calc(${100 - snap / 10}% + 10px)` : "auto";
};
// Every chart along the same x reads at the same x.
const showAll = (from, at) => {
  const x = xAt(from, at);
  for (const chart of charts) {
    if (chart.by !== from.by) continue;
    const there = chart === from ? at : atX(chart, x);
    if (!(there >= -1 && there <= 1001)) hide(chart); else show(chart, Math.min(1000, Math.max(0, there)));
  }
};
const hideAll = (from) => { for (const chart of charts) if (chart.by === from.by) hide(chart); };
// The screen's address with a change made to it.
const go = (change) => {
  const url = new URL(location.href);
  change(url.searchParams);
  if (url.href !== location.href) location.assign(url);
};

const listen = (chart) => {
  const { el, pick } = chart;
  const across = (event) => {
    const box = el.getBoundingClientRect();
    return Math.min(1, Math.max(0, (event.clientX - box.left) / box.width)) * 1000;
  };
  // A drag across the chart picks a stretch of x; letting go asks for the screen zoomed to it.
  let from = null, dragging = false;
  const stop = () => { from = null; dragging = false; pick.style.display = "none"; el.classList.remove("held"); };
  el.addEventListener("pointerdown", (event) => {
    if (event.button) return;
    from = { at: across(event), x: event.clientX };
    el.setPointerCapture(event.pointerId);
    showAll(chart, from.at);
  });
  el.addEventListener("pointermove", (event) => {
    const at = across(event);
    if (from && Math.abs(event.clientX - from.x) > 6) { dragging = true; el.classList.add("held"); }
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
    // On a log axis the strip stands for "from the smallest value above zero".
    const fine = chart.across.kind === "n" ? (x) => Number(x.toPrecision(6)) : (x) => Number(x.toFixed(3));
    const [low, high] = ends.map((at) => fine(xAt(chart, Math.max(at, chart.across.log ? chart.across.left : 0))));
    if (!(high > low)) return;
    go((ask) => {
      ask.set("x", `${low},${high}`);
      if (chart.by) ask.set("by", chart.by); else ask.delete("by");
      ask.delete("latest");
    });
  });
  el.addEventListener("pointercancel", stop);
  el.addEventListener("pointerleave", () => { if (!dragging) hideAll(chart); });
  el.addEventListener("dblclick", () => go((ask) => { ask.delete("x"); ask.delete("by"); ask.delete("latest"); }));
};

// A search: the marks of one trial light up together on every plot and in the list, a
// label says what it is, a click opens its run, and a drag along an axis of the parallel
// lines keeps a range.
const search = (root) => {
  const panels = [...root.querySelectorAll(".search")].filter((panel) => !panel.dataset.wired);
  if (!panels.length) return;
  // What every trial is, once for the screen; where each sits on each plot; its row and line.
  const said = JSON.parse(document.querySelector("script.trials")?.textContent || '{"names":[],"trials":[]}');
  const plots = [...document.querySelectorAll(".search .sp[data-xy]")].map((el) => ({
    el,
    places: el.dataset.xy.split(",").map((place) => (place ? place.split(" ").map(Number) : null)),
    mark: el.querySelector("i.mark") || el.appendChild(make("i", "mark")),
  }));
  const rows = new Map([...document.querySelectorAll(".trials tr[data-i]")].map((row) => [row.dataset.i, row]));
  const lines = new Map([...document.querySelectorAll(".search path.pl[data-i]")].map((line) => [line.dataset.i, line]));
  const tip = document.querySelector(".stip") || document.body.appendChild(make("div", "stip"));
  let hot = null;
  // The trial whose dot is nearest the pointer on a plot, within a few pixels.
  const nearest = (plot, event) => {
    const box = plot.el.getBoundingClientRect();
    const px = event.clientX - box.left, py = event.clientY - box.top;
    let best = null, reach = 10 * 10;
    plot.places.forEach((place, i) => {
      if (!place) return;
      const dx = (place[0] / 1000) * box.width - px, dy = (place[1] / 1000) * box.height - py;
      if (dx * dx + dy * dy <= reach) { reach = dx * dx + dy * dy; best = String(i); }
    });
    return best;
  };
  const light = (i, event) => {
    if (hot !== i) {
      for (const el of document.querySelectorAll(".search .hot")) el.classList.remove("hot");
      hot = i;
      const trial = i === null ? null : said.trials[Number(i)];
      for (const plot of plots) {
        const place = trial && plot.places[Number(i)];
        plot.mark.style.display = place ? "block" : "none";
        if (place) { plot.mark.style.left = `${place[0] / 10}%`; plot.mark.style.top = `${place[1] / 10}%`; }
      }
      tip.replaceChildren();
      if (trial) {
        rows.get(i)?.classList.add("hot");
        lines.get(i)?.classList.add("hot");
        tip.append(make("b", "", trial[0]));
        said.names.forEach((name, k) => {
          const pair = make("div");
          pair.append(make("span", "", name), trial[k + 2]);
          tip.append(pair);
        });
      }
      tip.style.display = trial ? "block" : "none";
    }
    if (event && hot !== null) {
      const box = tip.getBoundingClientRect();
      const left = event.clientX + 16 + box.width > innerWidth ? event.clientX - 12 - box.width : event.clientX + 16;
      tip.style.left = `${Math.max(4, left)}px`;
      tip.style.top = `${Math.max(4, Math.min(innerHeight - box.height - 4, event.clientY + 14))}px`;
    }
  };
  for (const panel of panels) {
    panel.dataset.wired = "1";
    panel.addEventListener("pointermove", (event) => {
      const plot = plots.find((p) => p.el.contains(event.target));
      const marked = event.target.closest("[data-i]");
      light(plot ? nearest(plot, event) : marked && !event.target.closest("a") ? marked.dataset.i : null, event);
    });
    panel.addEventListener("pointerleave", () => light(null));
    // A click on a dot or a line opens its run.
    panel.addEventListener("click", (event) => {
      if (hot === null || event.target.closest("a, .axis, .view, details")) return;
      if (!event.target.closest(".sp")) return;
      location.assign(`/r/${encodeURIComponent(said.trials[Number(hot)][1])}`);
    });
  }
  const kept = () => (document.querySelector(".search[data-keep]")?.dataset.keep || "").split("|").filter(Boolean);
  const keep = (parts) => go((ask) => { parts.length ? ask.set("keep", parts.join("|")) : ask.delete("keep"); });
  for (const axis of root.querySelectorAll(".sp.par .axis")) {
    const { k, scale } = axis.dataset, lo = Number(axis.dataset.lo), hi = Number(axis.dataset.hi);
    // Where the pointer is along the axis, from 0 at its foot to 1 at its top.
    const along = (event) => {
      const box = axis.getBoundingClientRect();
      return Math.min(1, Math.max(0, ((1 - (event.clientY - box.top) / box.height) * 100 - 4) / 92));
    };
    const at = (p) => (scale === "log" ? Math.exp(Math.log(lo) + p * (Math.log(hi) - Math.log(lo))) : lo + p * (hi - lo));
    let from = null, band = null;
    axis.addEventListener("pointerdown", (event) => {
      if (event.button) return;
      from = { p: along(event), y: event.clientY };
      axis.setPointerCapture(event.pointerId);
      band = axis.appendChild(make("i", "band"));
      event.preventDefault();
    });
    axis.addEventListener("pointermove", (event) => {
      if (!from) return;
      const box = axis.getBoundingClientRect();
      const a = Math.min(from.y, event.clientY) - box.top, b = Math.max(from.y, event.clientY) - box.top;
      band.style.top = `${Math.max(0, a)}px`;
      band.style.height = `${Math.min(box.height, b) - Math.max(0, a)}px`;
    });
    const end = (event) => {
      if (!from) return;
      const moved = Math.abs(event.clientY - from.y), to = along(event);
      band.remove();
      const start = from.p;
      from = band = null;
      const others = kept().filter((part) => part.split("~").slice(0, -2).join("~") !== k);
      // A click on an axis that keeps a range lets it go.
      if (moved < 4) { if (axis.dataset.off !== undefined) keep(others); return; }
      let a = at(Math.min(start, to)), b = at(Math.max(start, to));
      if (scale === "names") {
        // The names whose columns the drag reached into.
        [a, b] = [Math.max(0, Math.round(a)), Math.min(hi - 0.5, Math.round(b))];
      } else {
        [a, b] = [Number(a.toPrecision(4)), Number(b.toPrecision(4))];
      }
      keep([...others, `${k}~${a}~${b}`]);
    };
    axis.addEventListener("pointerup", end);
    axis.addEventListener("pointercancel", () => { if (band) band.remove(); from = band = null; });
  }
};

// One step of a distribution as bars: the step under the pointer on the strip of steps
// below them, and after a click the step that was clicked.
const steps = (root) => {
  for (const hist of root.querySelectorAll(".hist[data-bars]")) {
    if (hist.dataset.wired) continue;
    hist.dataset.wired = "1";
    const snaps = hist.dataset.bars.split(";").map((part) => {
      const [x, heights] = part.split(":");
      return { x: Number(x), heights: heights.split(",").map(Number) };
    });
    const path = hist.querySelector("path.bars"), label = hist.querySelector(".steps b"), strip = hist.querySelector(".scrub .chart");
    if (!path || !label || !strip) continue;
    const pinned = { d: path.getAttribute("d"), words: label.textContent };
    let under = null;
    const draw = (heights) => {
      const width = 1000 / heights.length;
      return heights.map((h, i) => (h > 0 ? `M${(i * width + 0.6).toFixed(1)} 1000V${1000 - Math.min(1000, h)}H${((i + 1) * width - 0.6).toFixed(1)}V1000Z` : "")).join("");
    };
    strip.addEventListener("read", (event) => {
      under = snaps.reduce((best, snap) => (Math.abs(snap.x - event.detail.x) < Math.abs(best.x - event.detail.x) ? snap : best));
      path.setAttribute("d", draw(under.heights));
      label.textContent = event.detail.words;
    });
    strip.addEventListener("unread", () => {
      under = null;
      path.setAttribute("d", pinned.d);
      label.textContent = pinned.words;
    });
    strip.addEventListener("click", () => { if (under) { const x = under.x; go((ask) => ask.set("at", x)); } });
  }
};

// A name at an end of an x-axis reaches in from the edge by its whole width: where it would
// run into its neighbour, it gives way. Measured, so a wide chart keeps it.
const roomy = (root = document) => {
  const clash = (a, b) => a.getBoundingClientRect().right + 2 > b.getBoundingClientRect().left;
  for (const chart of root.querySelectorAll(".chart")) {
    const names = [...chart.querySelectorAll(":scope > .xt")];
    for (const name of names) name.style.visibility = "";
    const [first, second] = names, [before, last] = names.slice(-2);
    if (last?.classList.contains("last") && before && clash(before, last)) last.style.visibility = "hidden";
    if (first?.classList.contains("first") && second && clash(first, second)) first.style.visibility = "hidden";
  }
};
addEventListener("resize", () => requestAnimationFrame(() => roomy()));

// Reads the charts under `root` and wires them. Called again when a screen swaps its panels.
const wire = (root = document) => {
  roomy(root);
  search(root);
  steps(root);
  charts = charts.filter((chart) => chart.el.isConnected);
  for (const el of root.querySelectorAll(".chart[data-r]")) {
    if (charts.some((chart) => chart.el === el)) continue;
    const chart = read(el);
    if (chart) { charts.push(chart); listen(chart); }
  }
  // How much smoothing: letting go of the slider asks at once.
  for (const form of root.querySelectorAll("form.smooth")) {
    if (form.dataset.wired) continue;
    form.dataset.wired = "1";
    form.addEventListener("change", () => go((ask) => ask.set("strength", form.elements.strength.value)));
    form.addEventListener("submit", (event) => { event.preventDefault(); form.dispatchEvent(new Event("change")); });
  }
};
// A menu closes when something else is clicked, and on Escape.
document.addEventListener("click", (event) => {
  for (const menu of document.querySelectorAll("details.menu[open]")) if (!menu.contains(event.target)) menu.open = false;
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") for (const menu of document.querySelectorAll("details.menu[open]")) menu.open = false;
});
wire();

// A screen with something still running brings itself up to date in place: it asks for
// itself again every few seconds and swaps only the parts that changed, so the scroll, the
// zoom and the open lists stay as they were. It rests while the tab is hidden, while a drag
// is under way and while a menu is open.
const every = Number(document.body.dataset.live) * 1000;
if (every > 0) {
  // The parts of a screen: the top bar, and under `main` every panel and everything that
  // stands beside panels. What only holds panels is looked into, not swapped whole.
  const within = (el) => [...el.children].flatMap((child) =>
    (child.tagName !== "SECTION" && child.querySelector("section.panel") ? within(child) : [child]));
  const parts = (doc) => [doc.querySelector("header.bar"), ...within(doc.querySelector("main"))];
  const kind = (part) => part.tagName + "." + part.className;
  let before = null, busy = false, held = false, timer = null;
  addEventListener("pointerdown", () => { held = true; }, true);
  addEventListener("pointerup", () => { held = false; }, true);
  addEventListener("pointercancel", () => { held = false; }, true);
  const resting = () => document.hidden || held || document.querySelector("details.menu[open]") || document.activeElement?.matches?.("input, textarea");
  const swap = (old, fresh) => {
    // What a reader opened stays open.
    const open = [...old.querySelectorAll("details")].map((d) => d.open);
    const next = document.importNode(fresh, true);
    [...next.querySelectorAll("details")].forEach((d, i) => { if (open[i] !== undefined) d.open = open[i]; });
    old.replaceWith(next);
  };
  const turn = async () => {
    if (busy || resting()) return;
    busy = true;
    try {
      const answer = await fetch(location.href, { headers: { accept: "text/html" }, cache: "no-store" });
      if (!answer.ok) return;
      const doc = new DOMParser().parseFromString(await answer.text(), "text/html");
      const fresh = parts(doc), now = fresh.map((part) => part.outerHTML);
      if (before && !resting()) {
        const here = parts(document);
        const same = here.length === fresh.length && before.length === fresh.length && here.every((part, i) => kind(part).startsWith(kind(fresh[i])));
        if (same) {
          fresh.forEach((part, i) => { if (now[i] !== before[i]) swap(here[i], part); });
        } else {
          // The screen's shape changed: a new chart, a new panel. All of it, then.
          document.querySelector("main").replaceWith(document.importNode(doc.querySelector("main"), true));
          document.querySelector("header.bar").replaceWith(document.importNode(doc.querySelector("header.bar"), true));
        }
        document.title = doc.title;
        wire();
      }
      before = now;
      // Nothing is running any more: the screen is as it will stay.
      if (!doc.body.dataset.live) {
        clearInterval(timer);
        delete document.body.dataset.live;
      }
    } catch {
      // The tracker is away or the network is: the next turn tries again.
    } finally {
      busy = false;
    }
  };
  timer = setInterval(turn, every);
  document.addEventListener("visibilitychange", () => { if (!document.hidden) turn(); });
  turn();
}
}
