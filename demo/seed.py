#!/usr/bin/env python3
"""Made-up experiments for looking at the screens. Stdlib only; posts lines like any client.

Usage: python3 demo/seed.py [http://127.0.0.1:8080]
Every run of this script adds the same experiments again under new run ids.
"""
import json, math, random, sys, time, urllib.error, urllib.parse, urllib.request

URL = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8080"
NOW = time.time()
STAMP = int(NOW * 1000) % 10**9
count = 0


def post(lines):
    body = "\n".join(json.dumps(line) for line in lines).encode()
    for at in range(0, len(body), 900_000):  # stay under the 1 MB batch limit, cut at a line end
        end = len(body) if at + 900_000 >= len(body) else body.rindex(b"\n", at, at + 900_000)
        with urllib.request.urlopen(urllib.request.Request(URL + "/api/lines", body[at:end])) as answer:
            json.load(answer)
        if end == len(body):
            break
    return


def run(project, experiment, variant, repeat, config, curves, numbers, *, ago, minutes,
        end="finished", reason=None, title=None, note=None, metrics=(), silent_after=None, run_note=None, dirty=False):
    """One run: start, metric notes, points, numbers, end. `end` None leaves it running."""
    global count
    count += 1
    rid = f"DEMO{STAMP:09d}{count:04d}"
    started = NOW - ago * 60
    n = 0
    lines = []

    def add(kind, **fields):
        nonlocal n
        lines.append({"run": rid, "n": n, "t": kind, **fields})
        n += 1

    start = dict(project=project, experiment=experiment, variant=variant, config=config, started=started,
                 commit="3f9c2ab71d0e4c55a8b1f6e2d9c0a7b3e4f5d6c7", dirty=dirty, data="tasks v7",
                 host="miniverse-12", command=f"cargo run --release -- sweep --variant '{variant}' --tasks unseen",
                 env={"sdk": "rust 0.1.0", "gpus": ["NVIDIA GeForce RTX 5060 Ti"], "memory_gb": 64, "cpus": 16})
    if repeat is not None:
        start["repeat"] = repeat
    for key, value in (("title", title), ("experiment_note", note), ("note", run_note), ("silent_after", silent_after)):
        if value is not None:
            start[key] = value
    add("start", **start)
    for metric in metrics:
        add("metric", **metric)
    for key, (xs, ys) in curves.items():
        add("point", key=key, xs=xs, ys=ys)
    for key, value in numbers.items():
        add("number", key=key, value=value)
    if end:
        add("end", status=end, ended=started + minutes * 60, **({"reason": reason} if reason else {}))
    post(lines)
    return rid


def decay(rnd, n, start, end, rate, noise, xmax=1000):
    xs = [round(xmax * i / (n - 1)) for i in range(n)]
    ys = [end + (start - end) * math.exp(-rate * i / (n - 1)) + rnd.gauss(0, noise) * (0.4 + 0.6 * math.exp(-2 * i / (n - 1))) for i in range(n)]
    return xs, [round(y, 4) for y in ys]


BASE = {"memory": 256, "step size": 0.05, "replay": "1 in 8", "tasks": "unseen, 12", "examples": 1000,
        "opponent": "tuned", "eval every": 100, "optimizer": {"name": "sgd", "momentum": 0.9, "decay": 0.0001},
        "model": {"width": 128, "depth": 4, "activation": "relu", "norm": "layer"}, "batch": 32, "warmup": 50,
        "clip": 1.0, "dtype": "f32", "threads": 8, "shuffle": True, "checkpoint every": 500}
METRICS = [dict(key="mistakes after 1,000"),
           dict(key="loss", x_label="examples", summary="min"),
           dict(key="seconds per 1,000", unit="s"),
           dict(key="mistakes per 100", x_label="examples"),
           dict(key="memory use", unit="MB", x_label="seconds")]


def sweep():
    """Four variants, twelve seeds each. One run failed, one went silent, one was run again."""
    arms = [("no lookahead", 0, 24.0, 268, 0.502, 33), ("lookahead 2", 2, 20.0, 236, 0.467, 36),
            ("lookahead 4", 4, 17.0, 212, 0.412, 41), ("lookahead 8", 8, 18.2, 221, 0.431, 58)]
    first, kept = True, None
    for name, depth, tail, mistakes, loss, minutes in arms:
        for seed in range(1, 13):
            rnd = random.Random(f"{name}{seed}")
            curves = {"mistakes per 100": decay(rnd, 101, 38, tail + rnd.gauss(0, 0.9), 4.2 - depth * 0.05, 0.7),
                      "loss": decay(rnd, 101, 1.6, loss + rnd.gauss(0, 0.012), 4.6, 0.03),
                      "memory use": ([i * 25 for i in range(100)], [round(388 + 40 * (1 - math.exp(-i / 12)) + rnd.gauss(0, 2), 1) for i in range(100)])}
            numbers = {"mistakes after 1,000": round(mistakes + rnd.gauss(0, 10)), "seconds per 1,000": round(minutes * 60 + rnd.gauss(0, 90))}
            common = dict(ago=2 * 24 * 60 + seed * 7, minutes=minutes + rnd.uniform(-3, 3), metrics=METRICS if first else (),
                          title="Lookahead sweep" if first else None,
                          note="Does lookahead cut mistakes on unseen tasks? 12 unseen tasks per variant, one seed each." if first else None)
            config = {**BASE, "lookahead": depth, "seed": seed}
            where = ("brain", "lookahead-sweep", name, {"seed": seed}, config)
            first = False
            if (name, seed) == ("lookahead 8", 8):
                run(*where, {k: (x[:40], y[:40]) for k, (x, y) in curves.items()}, {}, end="failed", reason="out of memory at example 390", **common)
            elif (name, seed) == ("no lookahead", 5):
                run(*where, {k: (x[:55], y[:55]) for k, (x, y) in curves.items()}, {}, end=None, silent_after=1, **common)
            else:
                if (name, seed) == ("lookahead 2", 10):
                    run(*where, curves, {k: v * 1.3 for k, v in numbers.items()}, **{**common, "ago": common["ago"] + 300})
                noted = (name, seed) == ("lookahead 4", 7)
                rid = run(*where, curves, numbers, run_note="Slow start until example 120, then the steepest drop of the 12 seeds." if noted else None, **common)
                kept = rid if noted else kept
    return kept


def wide():
    """Eleven variants, three seeds: more variants than colours."""
    for i, size in enumerate([16, 32, 64, 96, 128, 192, 256, 384, 512, 768, 1024]):
        for seed in range(1, 4):
            rnd = random.Random(f"wide{size}{seed}")
            gain = 30 * math.exp(-size / 180) + 15
            run("brain", "memory-width", f"memory {size}", {"seed": seed}, {**BASE, "memory": size, "seed": seed},
                {"mistakes per 100": decay(rnd, 80, 38, gain + rnd.gauss(0, 0.6), 4.0, 0.6, 5000)},
                {"mistakes after 5,000": round(gain * 12 + rnd.gauss(0, 6))}, ago=60 * (30 + i), minutes=20 + size / 40,
                metrics=[dict(key="mistakes after 5,000"), dict(key="mistakes per 100", x_label="examples")] if (i, seed) == (0, 1) else (),
                title="Wider memory" if (i, seed) == (0, 1) else None,
                note="Does wider memory help after 5,000 examples?" if (i, seed) == (0, 1) else None)


def live():
    """Two variants still running, one already finished."""
    for name, tail, done in (("ridge", 0.021, True), ("tree blend", 0.026, False), ("both", 0.028, False)):
        for era in (1, 2):
            rnd = random.Random(f"live{name}{era}")
            xs, ys = decay(rnd, 60, 0.002, tail + rnd.gauss(0, 0.001), 3.5, 0.001, 200)
            part = 60 if done else 22 + era * 9
            run("stakehouse-lab", "ridge-or-tree-blend", name, {"fold": era}, {"model": name, "eras": 200, "fold": era},
                {"correlation": (xs[:part], ys[:part])}, {"correlation, last 50 eras": round(tail, 4)} if done else {},
                ago=25 if not done else 90, minutes=40, end="finished" if done else None,
                metrics=[dict(key="correlation", x_label="eras", summary="last")] if (name, era) == ("ridge", 1) else (),
                note="On the last 200 eras only." if (name, era) == ("ridge", 1) else None)


def bare():
    """Runs with no repeat, no curves, no config: the least a client can send."""
    for i in range(3):
        run("scratch", "sdk-smoke-gleam", "default", None, None, {}, {"round trips": 100 + i}, ago=11 * 24 * 60 + i, minutes=0.4)


def write(path, **fields):
    """What a person or an agent writes: over the API, the same as in the browser."""
    request = urllib.request.Request(URL + path, json.dumps(fields).encode(), {"Content-Type": "application/json"}, method="PATCH")
    with urllib.request.urlopen(request) as answer:
        json.load(answer)


def put(path, body):
    """A file, sent to its address. False when alsoran has no file store set."""
    request = urllib.request.Request(URL + urllib.parse.quote(path), body, method="PUT")
    try:
        with urllib.request.urlopen(request) as answer:
            json.load(answer)
        return True
    except urllib.error.HTTPError as error:
        if error.code == 503:
            return False
        raise


def figure(title, rows, unit):
    """A bar figure in the look of the screens: the style kit is pasted into the figure itself."""
    with urllib.request.urlopen(URL + "/api/kit.css") as answer:
        kit = answer.read().decode()
    top = max(value for _, value in rows)
    height = 44 + 34 * len(rows)
    parts = [f'<svg xmlns="http://www.w3.org/2000/svg" width="664" height="{height + 16}" viewBox="-12 -8 664 {height + 16}"><style><![CDATA[{kit}]]></style>',
             f'<text x="0" y="16" class="strong">{title}</text>']
    for i, (name, value) in enumerate(rows):
        y = 40 + 34 * i
        width = round(440 * value / top)
        parts.append(f'<text x="0" y="{y + 15}">{name}</text><rect x="130" y="{y}" width="{width}" height="20" rx="4" fill="var(--s0)"/>'
                     f'<text x="{138 + width}" y="{y + 15}" class="soft">{value} {unit}</text>')
    return "".join(parts + ["</svg>"]).encode()


BRAIN = """A model that keeps learning from every example it sees, one at a time. Each experiment here asks one question about it.

## Open questions

- [ ] Wider memory with lookahead 4
- [ ] Does it hold on the hard task set?
- [x] Lookahead at all

## Kept so far

| setting | value | effect |
|---|---|---|
| lookahead | 4 | 21% fewer mistakes |
| replay | 1 in 8 | 9% fewer |
| step size | 0.05 | none |

## Rules

12 repeats per variant. The baseline is the tuned opponent, on the same data version.
"""
SWEEP = """**Next.** Try lookahead 4 with the wider memory.

Lookahead 8 costs 40% more time than 4 and is not better on any seed but two. The spread at 4 is also the smallest.

1. Rerun seed 8 of lookahead 8 with more memory.
2. Read `mistakes per 100` at 500 examples as well: the order is already settled there.
"""
TIME = "\n![Minutes for 1,000 examples, by variant](<time by variant.svg>)\n"

kept = sweep()
wide(), live(), bare()
minutes = [("no lookahead", 33), ("lookahead 2", 36), ("lookahead 4", 41), ("lookahead 8", 58)]
if put("/files/e/brain/lookahead-sweep/time by variant.svg", figure("Minutes for 1,000 examples", minutes, "min")):
    SWEEP += TIME + f"\nThe best seed, task by task:\n\n![Mistakes by task](/files/r/{kept}/figures/mistakes%20by%20task.svg)\n"
    put(f"/files/r/{kept}/figures/mistakes by task.svg", figure("Mistakes by task, lookahead 4, seed 7", [(f"task {i}", v) for i, v in enumerate((31, 24, 22, 19, 17, 12), 1)], ""))
    put(f"/files/r/{kept}/weights/summary.txt", b"layers 6, width 256, 1.9 million numbers\n")
    put("/files/p/brain/reading list.txt", b"Online learning, a short reading list.\n")
else:
    print("no file store: the demo has no files")
write("/api/p/brain", note="live-learning model, lab work", page=BRAIN)
write("/api/p/stakehouse-lab", note="new models before they go live")
write("/api/p/brain/lookahead-sweep", baseline="no lookahead", page=SWEEP,
      conclusion="Lookahead 4 makes 21% fewer mistakes than none. 8 buys nothing more.")
print(f"sent {count} runs to {URL}")
