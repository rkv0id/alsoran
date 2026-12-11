// Adds a readout under the pointer to the charts. Nothing depends on it: without this file
// every screen reads the same.
for (const chart of document.querySelectorAll(".chart[data-r]")) {
  // "x0 x1 y0 y1", and on a log axis "log" and how far down the values above zero reach.
  const range = chart.dataset.r.split(" ");
  const [x0, x1, y0, y1] = range.slice(0, 4).map(Number);
  const log = range[4] === "log", above = Number(range[5] || 1000);
  // A place down the plot, 0 to 1000, back into a value.
  const value = (down) => {
    if (!log) return write(y1 - (down / 1000) * (y1 - y0));
    return down > above + 0.5 ? "≤ 0" : write(10 ** (y1 - (down / above) * (y1 - y0)));
  };
  const lines = [...chart.querySelectorAll("path[data-n]")].map((path) => {
    const flat = path.getAttribute("d").slice(1).trim().split(/\s+/).map(Number);
    const points = [];
    for (let i = 0; i + 1 < flat.length; i += 2) points.push([flat[i], flat[i + 1]]);
    return { name: path.dataset.n, look: path.getAttribute("class").replace("ln", "sw"), points };
  });
  if (!lines.length) continue;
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
  // The point of a line nearest to a place on the plot, both in the plot's own 0 to 1000.
  const nearest = (points, at) => {
    let low = 0, high = points.length - 1;
    while (high - low > 1) {
      const mid = (low + high) >> 1;
      if (points[mid][0] < at) low = mid; else high = mid;
    }
    return Math.abs(points[low][0] - at) <= Math.abs(points[high][0] - at) ? points[low] : points[high];
  };
  const rule = make("i", "rule"), tip = make("div", "tip");
  chart.append(rule, tip);
  const hide = () => { rule.style.display = tip.style.display = "none"; };
  const show = (event) => {
    const box = chart.getBoundingClientRect();
    const at = Math.min(1, Math.max(0, (event.clientX - box.left) / box.width)) * 1000;
    const snap = nearest(lines[0].points, at)[0];
    const rows = lines
      .map((line) => ({ line, point: nearest(line.points, snap) }))
      .filter((row) => Math.abs(row.point[0] - snap) < 12)
      .sort((a, b) => a.point[1] - b.point[1]);
    if (!rows.length) return hide();
    tip.replaceChildren(make("div", "at", write(x0 + (snap / 1000) * (x1 - x0))));
    for (const { line, point } of rows) {
      const row = make("div", "row");
      row.append(make("i", line.look), make("span", "", line.name), make("b", "", value(point[1])));
      tip.append(row);
    }
    rule.style.left = snap / 10 + "%";
    rule.style.display = tip.style.display = "block";
    const right = snap > 550;
    tip.style.left = right ? "auto" : `calc(${snap / 10}% + 10px)`;
    tip.style.right = right ? `calc(${100 - snap / 10}% + 10px)` : "auto";
  };
  chart.addEventListener("pointermove", show);
  chart.addEventListener("pointerdown", show);
  chart.addEventListener("pointerleave", hide);
}
