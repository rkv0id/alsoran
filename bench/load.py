#!/usr/bin/env python3
"""Load check for alsoran step 1. Stdlib only.

Sends RUNS runs at once; each logs POINTS points on each of CURVES curves, one line per point,
in batches of BATCH lines (what the SDK will send about once a second). Then reads one run back.
Usage: python3 bench/load.py [http://127.0.0.1:8080] [server pid, for CPU and memory]
"""
import http.client, json, os, subprocess, sys, threading, time, urllib.parse

URL = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8080"
PID = sys.argv[2] if len(sys.argv) > 2 else None
RUNS, CURVES, POINTS, BATCH = 8, 4, 20_000, 200
u = urllib.parse.urlparse(URL)
stamp = int(time.time())
lat = []
PEAK = 0.0


def cpu_rss():
    """Server CPU seconds, memory now and peak memory in MB. Linux reads /proc, macOS asks ps."""
    if not PID:
        return None
    if os.path.exists(f"/proc/{PID}/stat"):
        f = open(f"/proc/{PID}/stat").read().rsplit(") ", 1)[1].split()
        st = open(f"/proc/{PID}/status").read()
        grab = lambda k: int(st.split(k + ":")[1].split()[0]) / 1024
        return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK"), grab("VmRSS"), grab("VmHWM")
    rss, cpu = subprocess.run(["ps", "-o", "rss=,cputime=", "-p", PID], capture_output=True, text=True).stdout.split()
    secs = 0.0
    for part in cpu.replace("-", ":").split(":"):
        secs = secs * 60 + float(part)
    global PEAK
    PEAK = max(PEAK, int(rss) / 1024)
    return secs, int(rss) / 1024, PEAK


def one(i):
    run = f"load-{stamp}-{i}"
    c = http.client.HTTPConnection(u.hostname, u.port)
    lines = [{"run": run, "n": 0, "t": "start", "project": "bench", "experiment": "load",
              "variant": f"v{i % 4}", "repeat": {"seed": i}, "config": {"i": i}}]
    n = 1
    for step in range(POINTS):
        for k in range(CURVES):
            lines.append({"run": run, "n": n, "t": "point", "key": f"curve{k}",
                          "x": step, "y": 1.0 / (step + 1 + k), "at": step / 8})
            n += 1
        if len(lines) >= BATCH or step == POINTS - 1:
            if step == POINTS - 1:
                lines.append({"run": run, "n": n, "t": "end", "status": "finished"})
                n += 1
            body = "\n".join(json.dumps(l) for l in lines)
            t = time.perf_counter()
            c.request("POST", "/api/lines", body)
            r = c.getresponse()
            got = json.loads(r.read())
            lat.append(time.perf_counter() - t)
            assert r.status == 200 and got["next"][run] == n, (r.status, got, n)
            lines = []
    c.close()


before = cpu_rss()
t0 = time.perf_counter()
threads = [threading.Thread(target=one, args=(i,)) for i in range(RUNS)]
[t.start() for t in threads]
[t.join() for t in threads]
wall = time.perf_counter() - t0
after = cpu_rss()
total = RUNS * (CURVES * POINTS + 2)
lat.sort()
print(f"lines sent        {total:,} in {len(lat):,} batches, {RUNS} runs at once")
print(f"wall time         {wall:.1f} s  ->  {total / wall:,.0f} lines/s")
print(f"batch answer      median {lat[len(lat)//2]*1000:.1f} ms, p99 {lat[int(len(lat)*.99)]*1000:.1f} ms")
if after:
    print(f"server CPU        {after[0] - before[0]:.1f} s  ->  {(after[0]-before[0]) / total * 1e6:.1f} µs per line")
    print(f"server memory     {after[1]:.1f} MB now, {after[2]:.1f} MB peak seen (was {before[1]:.1f} MB idle)")

c = http.client.HTTPConnection(u.hostname, u.port)
for path, label in ((f"/r/load-{stamp}-0.json", "read, no points "), (f"/r/load-{stamp}-0.json?points=1", "read, all points")):
    ts = []
    for _ in range(50):
        t = time.perf_counter(); c.request("GET", path); r = c.getresponse(); body = r.read(); ts.append(time.perf_counter() - t)
    ts.sort()
    d = json.loads(body)
    kept = d["curves"]["curve0"]["points"]
    print(f"{label}  median {ts[25]*1000:.1f} ms, {len(body):,} bytes ({kept:,} places kept per curve)")
if PID:
    print(f"server memory     {cpu_rss()[1]:.1f} MB now, {cpu_rss()[2]:.1f} MB peak seen after reads")
