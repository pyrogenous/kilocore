"""Load benchmark: hammer the server for N seconds (default 30) while sampling the
server's CPU, memory, threads and handles.

Phases: idle (server running, no clients) -> load -> cooldown.

Modes (--mode):
    ping        full server-list ping on a fresh connection each time (default; what clients do)
    tcp         TCP connect + close only: the raw network cost, no protocol
    persistent  one connection per client, handshake + status once, then ping/pong in a loop:
                the protocol cost without TCP setup/teardown
    compare     runs tcp, ping and persistent one after another (fresh server each) and adds
                a comparison page
ping - tcp is roughly what our protocol handling costs on top of the network.

Latency: in a closed loop at saturation, per-request latency is queueing time and equals
concurrency / throughput (Little's law). A separate probe process sends one ping every
--probe-interval ms on its own connection; its latency is what a single client sees.

Connections are closed with RST (SO_LINGER 0) so neither side accumulates TIME_WAIT;
--graceful-close uses a normal FIN like a real client (client-side TIME_WAIT; on long
runs this exhausts the client's ephemeral ports).

    python bench/bench_load.py                         # kilocore, 30 s, 64 concurrent clients
    python bench/bench_load.py --duration 60 --concurrency 256
    python bench/bench_load.py --attach 127.0.0.1:25565 --pid 1234   # already-running server
    python bench/bench_load.py --cmd "java -jar paper.jar nogui" --cwd ../paper --port 25565

Note: the Python client is often the bottleneck before the server is; the report
shows client CPU so you can tell. Client and server share the machine.
"""

from __future__ import annotations

import argparse
import asyncio
import multiprocessing
import os
import time
from collections import Counter

import matplotlib.pyplot as plt
import psutil
from matplotlib.backends.backend_pdf import PdfPages

import mcproto
import pdfreport as R
import procmon
from bench_startup import add_server_args, make_spec


def add_args(ap: argparse.ArgumentParser) -> None:
    ap.add_argument("--duration", type=float, default=30.0, help="load phase length in seconds (default 30)")
    ap.add_argument("--concurrency", type=int, default=64, help="simultaneous client connections (default 64)")
    ap.add_argument("--idle", type=float, default=5.0, help="idle phase before load, seconds (default 5)")
    ap.add_argument("--cooldown", type=float, default=3.0, help="phase after load, seconds (default 3)")
    ap.add_argument(
        "--procs",
        type=int,
        default=max(1, min(4, (os.cpu_count() or 2) // 2)),
        help="client processes generating load (default: half the cores, max 4)",
    )
    ap.add_argument("--mode", choices=("ping", "tcp", "persistent", "compare"), default="ping", help="what each request is (default ping)")
    ap.add_argument("--graceful-close", action="store_true", help="close with FIN instead of RST (real-client behaviour)")
    ap.add_argument("--probe-interval", type=float, default=20.0, help="ms between probe pings; 0 disables the probe (default 20)")
    ap.add_argument("--protocol", type=int, default=mcproto.DEFAULT_PROTOCOL, help="protocol number sent in handshake")


async def _worker(job: dict, stop_at: float, t0: float, out: dict) -> None:
    host, port, protocol, mode, abortive = job["host"], job["port"], job["protocol"], job["mode"], job["abortive"]
    lat, done_t, errors = out["latency"], out["done_t"], out["errors"]
    pinger = None
    while time.perf_counter() < stop_at:
        try:
            if mode == "ping":
                ms = (await asyncio.wait_for(mcproto.aping(host, port, protocol, abortive=abortive), 5.0)).total_ms
            elif mode == "tcp":
                ms = await asyncio.wait_for(mcproto.aconnect_only(host, port, abortive), 5.0)
            else:
                if pinger is None:
                    pinger = mcproto.PersistentPinger(host, port, protocol, abortive)
                    await asyncio.wait_for(pinger.open(), 5.0)
                    out["connections"] += 1
                ms = await asyncio.wait_for(pinger.ping(), 5.0)
            lat.append(ms)
            done_t.append(time.perf_counter() - t0)
        except Exception as e:  # noqa: BLE001 - every failure is a data point
            if pinger is not None:
                pinger.close()
                pinger = None
            if mode == "persistent" and isinstance(e, (asyncio.IncompleteReadError, ConnectionResetError)):
                # The server closed the persistent connection (its connection timeout): reconnect.
                out["reconnects"] += 1
                continue
            errors[type(e).__name__] += 1
            await asyncio.sleep(0.01)
    if pinger:
        pinger.close()


async def _load(job: dict) -> dict:
    out = {"latency": [], "done_t": [], "errors": Counter(), "connections": 0, "reconnects": 0}
    start_at = job["start_at"]
    await asyncio.sleep(max(0.0, start_at - time.perf_counter()))
    stop_at = start_at + job["duration"]
    await asyncio.gather(*(_worker(job, stop_at, start_at, out) for _ in range(job["concurrency"])))
    return out


def _probe(job: dict) -> dict:
    """Sequential pings on fresh connections, one every interval: latency without queueing."""
    lat = []
    errors: Counter = Counter()
    interval = job["probe_interval"] / 1000
    while time.perf_counter() < job["start_at"]:
        time.sleep(0.001)
    stop_at = job["start_at"] + job["duration"]
    nxt = job["start_at"]
    while True:
        nxt += interval
        if nxt > stop_at:
            break
        try:
            lat.append(mcproto.ping(job["host"], job["port"], 5.0, job["protocol"], abortive=job["abortive"]).total_ms)
        except Exception as e:  # noqa: BLE001
            errors[type(e).__name__] += 1
        # Python 3.11+ on Windows sleeps on a high-resolution timer (~1 ms, not 15.6 ms).
        time.sleep(max(0.0, nxt - time.perf_counter()))
    return {"probe": lat, "probe_errors": errors}


def _client_process(job: dict) -> dict:
    """One load-generator process. perf_counter is system-wide, so all processes share start_at."""
    me = psutil.Process()
    if job.get("cpus"):
        me.cpu_affinity(job["cpus"])  # keep off the server's cores
    cpu0 = sum(me.cpu_times()[:2])
    if job.get("is_probe"):
        out = _probe(job)
    else:
        # Windows' default Proactor loop calls shutdown() before closing a socket, which
        # sends FIN and defeats SO_LINGER 0 (TIME_WAIT piles up anyway). The selector loop
        # closes directly, so the RST works. Each process has few sockets, so select() is fine.
        out = asyncio.run(_load(job), loop_factory=asyncio.SelectorEventLoop)
    out["cpu_s"] = sum(me.cpu_times()[:2]) - cpu0
    return out


def generate_load(
    host: str,
    port: int,
    protocol: int,
    duration: float,
    concurrency: int,
    procs: int,
    mode: str = "ping",
    abortive: bool = True,
    probe_interval: float = 20.0,
    cpus: list[int] | None = None,
) -> dict:
    procs = max(1, min(procs, concurrency))
    shares = [concurrency // procs + (1 if i < concurrency % procs else 0) for i in range(procs)]
    start_at = time.perf_counter() + 1.0 + 0.2 * procs  # time for the pool to spin up
    base = {"host": host, "port": port, "protocol": protocol, "mode": mode, "abortive": abortive, "start_at": start_at, "duration": duration, "cpus": cpus}
    jobs = [{**base, "concurrency": c} for c in shares]
    if probe_interval > 0:
        jobs.append({**base, "is_probe": True, "probe_interval": probe_interval})
    with multiprocessing.Pool(len(jobs)) as pool:
        parts = pool.map(_client_process, jobs)
    merged = {"latency": [], "done_t": [], "errors": Counter(), "cpu_s": 0.0, "connections": 0, "reconnects": 0, "probe": [], "probe_errors": Counter()}
    for p in parts:
        if "probe" in p:
            merged["probe"] = p["probe"]
            merged["probe_errors"] = p["probe_errors"]
            continue  # probe CPU is not load-generator CPU
        for k in ("latency", "done_t"):
            merged[k].extend(p[k])
        merged["errors"].update(p["errors"])
        merged["cpu_s"] += p["cpu_s"]
        merged["connections"] += p["connections"]
        merged["reconnects"] += p["reconnects"]
    merged["elapsed"] = duration
    merged["start_at"] = start_at
    return merged


def time_wait_on(port: int) -> int | None:
    """Connections to/from `port` in TIME_WAIT (None if the OS refuses to list them)."""
    try:
        return sum(
            1
            for c in psutil.net_connections(kind="tcp")
            if c.status == psutil.CONN_TIME_WAIT and ((c.laddr and c.laddr.port == port) or (c.raddr and c.raddr.port == port))
        )
    except (psutil.AccessDenied, OSError):
        return None


def run(a: argparse.Namespace) -> dict:
    proc = None
    spec = None
    if a.attach:
        host, _, port = a.attach.rpartition(":")
        host, port = host or "127.0.0.1", int(port)
        if not a.pid:
            raise SystemExit("--attach needs --pid <server pid> to sample its resources")
        pid = a.pid
        label, command = f"attached pid {pid}", f"{host}:{port}"
        startup_ms = None
    else:
        spec = make_spec(a)
        if not procmon.port_free(spec.host, spec.port):
            raise SystemExit(f"{spec.host}:{spec.port} is already in use; stop that server or pass --port")
        host, port = spec.host, spec.port
        t0 = time.perf_counter()
        proc = procmon.launch(spec)
        startup_ms = procmon.wait_ready(proc, spec, t0).first_status_ms
        pid, label, command = proc.pid, spec.label, " ".join(spec.cmd)

    status = mcproto.ping(host, port).status
    try:
        sampler = procmon.Sampler(pid).start()
        sampler.mark("idle_start")
        print(f"  idle {a.idle:.0f}s ...")
        time.sleep(a.idle)
        server_ps = psutil.Process(pid)
        cpu_before = server_ps.cpu_times()
        print(f"  load {a.duration:.0f}s, mode {a.mode}, {a.concurrency} concurrent clients in {a.procs} processes ...")
        out = generate_load(
            host,
            port,
            a.protocol,
            a.duration,
            a.concurrency,
            a.procs,
            a.mode,
            not a.graceful_close,
            a.probe_interval,
            procmon.client_cpus(spec.cpus if spec else None),
        )
        time_wait = time_wait_on(port)
        client_cpu = 100.0 * out["cpu_s"] / out["elapsed"]
        cpu_after = server_ps.cpu_times()
        cpu_split = {
            "user_s": cpu_after.user - cpu_before.user,
            "kernel_s": cpu_after.system - cpu_before.system,
        }
        sampler.mark_at("load_start", out["start_at"])
        sampler.mark_at("load_end", out["start_at"] + a.duration)
        print(f"  cooldown {a.cooldown:.0f}s ...")
        time.sleep(a.cooldown)
        sampler.mark("end")
        sampler.stop()
    finally:
        if proc is not None:
            procmon.stop(proc)
        if spec is not None:
            spec.cleanup()

    idle = sampler.window("idle_start", "load_start")
    load = sampler.window("load_start", "load_end")
    n = len(out["latency"])
    per_sec = Counter(int(t) for t in out["done_t"])
    seconds = list(range(int(out["elapsed"])))  # whole seconds only; drop the partial tail
    res = {
        "kind": "load",
        "server": label,
        "command": command,
        "startup_ms": startup_ms,
        "config": {"mode": a.mode, "close": "FIN" if a.graceful_close else "RST", "duration_s": a.duration, "concurrency": a.concurrency, "client_procs": a.procs, "idle_s": a.idle, "protocol": a.protocol},
        "status_json_bytes": len(str(status)),
        "requests": n,
        "errors": dict(out["errors"]),
        "throughput_rps": n / out["elapsed"],
        "client_cpu_pct": client_cpu,
        "server_cpu_split": cpu_split,
        "latency_ms": R.describe(out["latency"]),
        "probe_ms": R.describe(out["probe"]),
        "probe_errors": dict(out["probe_errors"]),
        "littles_law_ms": 1000 * a.concurrency / max(n / out["elapsed"], 1e-9),
        "connections": out["connections"],
        "reconnects": out["reconnects"],
        "time_wait_after_load": time_wait,
        "idle": {k: R.describe(idle[k]) for k in ("cpu", "rss_mb", "threads", "handles")},
        "load": {k: R.describe(load[k]) for k in ("cpu", "rss_mb", "threads", "handles")},
        "timeline": {
            "t": sampler.t,
            "cpu": sampler.cpu,
            "rss_mb": sampler.rss_mb,
            "threads": sampler.threads,
            "handles": sampler.handles,
            "marks": sampler.marks,
            "rps_t": seconds,
            "rps": [per_sec.get(s, 0) for s in seconds],
        },
        "_latency_samples": out["latency"],
    }
    print(
        f"  {n} requests, {res['throughput_rps']:.0f}/s, closed-loop p50 {res['latency_ms']['p50']:.2f} ms, "
        f"probe p50 {res['probe_ms']['p50']:.3f} ms p99 {res['probe_ms']['p99']:.3f} ms, "
        f"errors {sum(out['errors'].values())}, TIME_WAIT after {time_wait}"
    )
    print(
        f"  server CPU idle {res['idle']['cpu']['mean']:.2f}% / load {res['load']['cpu']['mean']:.1f}% of one core, "
        f"RSS idle {res['idle']['rss_mb']['mean']:.2f} MiB / load max {res['load']['rss_mb']['max']:.2f} MiB"
    )
    return res


def render(res: dict, pdf: PdfPages) -> None:
    cols = ["metric", "min", "mean", "p50", "p90", "p99", "max"]

    def row(label: str, d: dict, digits: int = 2) -> list[str]:
        return [label] + [R.fmt(d[c], digits) for c in cols[1:]]

    what = {"ping": "full ping, fresh connection", "tcp": "TCP connect only", "persistent": "ping RTT, persistent connection"}
    mode = res["config"].get("mode", "ping")
    lat_rows = [
        row(f"probe: 1 client, {what['ping']}", res["probe_ms"], 3),
        row(f"closed loop: {what[mode]}", res["latency_ms"], 3),
    ]
    res_rows = [
        row("CPU idle (% of 1 core)", res["idle"]["cpu"]),
        row("CPU under load (% of 1 core)", res["load"]["cpu"]),
        row("RSS idle (MiB)", res["idle"]["rss_mb"]),
        row("RSS under load (MiB)", res["load"]["rss_mb"]),
        row("threads under load", res["load"]["threads"], 0),
        row("handles/fds under load", res["load"]["handles"], 0),
    ]
    errs = ", ".join(f"{k}: {v}" for k, v in res["errors"].items()) or "none"
    cfg = res["config"]
    summary = [
        ["mode", f"{mode} ({what[mode]}), close with {cfg.get('close', 'RST')}"],
        ["load duration", f"{cfg['duration_s']:.0f} s"],
        ["concurrent clients", f"{cfg['concurrency']} in {cfg.get('client_procs', 1)} processes"],
        ["completed requests", f"{res['requests']:,}"],
        ["throughput", f"{res['throughput_rps']:,.0f} requests/s"],
        ["Little's law: concurrency / throughput", f"{res['littles_law_ms']:.2f} ms (= closed-loop mean latency)"],
        ["TIME_WAIT on server port after load", "n/a" if res["time_wait_after_load"] is None else f"{res['time_wait_after_load']:,}"],
        ["errors", errs],
        ["server startup", f"{res['startup_ms']:.1f} ms" if res["startup_ms"] else "n/a (attached)"],
        ["load generator CPU", f"{res['client_cpu_pct']:.0f}% of one core (all client processes)"],
        [
            "server CPU user / kernel",
            f"{res['server_cpu_split']['user_s']:.2f} s / {res['server_cpu_split']['kernel_s']:.2f} s (whole load phase)",
        ],
        ["server CPU per 1k requests", f"{1000 * res['load']['cpu']['mean'] / 100 / max(res['throughput_rps'], 1e-9) * 1000:.2f} ms"],
    ]
    R.table_page(
        pdf,
        f"Load test: {mode}",
        [("Summary", ["item", "value"], summary), ("Latency", cols, lat_rows), ("Server resources", cols, res_rows)],
    )

    tl = res["timeline"]
    m = tl["marks"]
    fig, axes = plt.subplots(4, 1, figsize=R.A4, sharex=True)
    fig.suptitle("Timeline (shaded = load phase)", weight="bold", color=R.ACCENT)
    series = [
        ([t + 0.5 for t in tl["rps_t"]], tl["rps"], "pings / s", "#2a6f97", m["load_start"]),
        (tl["t"], tl["cpu"], "server CPU (% of 1 core)", "#a23e48", 0),
        (tl["t"], tl["rss_mb"], "server RSS (MiB)", "#5b8e7d", 0),
        (tl["t"], tl["threads"], "server threads", "#e07a1f", 0),
    ]
    for ax, (x, y, label, color, offset) in zip(axes, series):
        ax.axvspan(m["load_start"], m["load_end"], color="#2a6f97", alpha=0.07)
        ax.plot([v + offset for v in x], y, color=color, lw=1.4)
        ax.set_ylabel(label)
        ax.set_ylim(bottom=0)
    axes[-1].set_xlabel("seconds since sampling started")
    fig.tight_layout()
    pdf.savefig(fig)
    plt.close(fig)

    lat = res.get("_latency_samples") or []
    if lat:
        fig, ax = plt.subplots(figsize=R.A4_LANDSCAPE)
        cap = R.percentile(lat, 99.5)
        ax.hist([v for v in lat if v <= cap], bins=80, color=R.ACCENT)
        for p, c in (("p50", "#5b8e7d"), ("p90", "#e07a1f"), ("p99", "#a23e48")):
            v = res["latency_ms"][p]
            ax.axvline(v, color=c, ls="--", lw=1.2, label=f"{p} = {v:.3f} ms")
        ax.set_title(f"Closed-loop latency distribution, {what[mode]} (up to p99.5)")
        ax.set_xlabel("ms")
        ax.set_ylabel("requests")
        ax.legend()
        fig.tight_layout()
        pdf.savefig(fig)
        plt.close(fig)


COMPARE_MODES = ("tcp", "ping", "persistent")


def run_any(a: argparse.Namespace) -> dict:
    """Mode-aware entry point: {mode: result}."""
    return run_compare(a) if a.mode == "compare" else {a.mode: run(a)}


def render_all(results: dict, pdf: PdfPages) -> None:
    if len(results) > 1:
        render_compare(results, pdf)
    for r in results.values():
        render(r, pdf)


def cpu_ms_per_1k(res: dict) -> float:
    """Server CPU time (ms) spent per 1000 requests during the load phase."""
    total_s = res["server_cpu_split"]["user_s"] + res["server_cpu_split"]["kernel_s"]
    return 1e6 * total_s / max(res["requests"], 1)


def run_compare(a: argparse.Namespace) -> dict:
    out = {}
    for mode in COMPARE_MODES:
        print(f"  --- mode {mode} ---")
        out[mode] = run(argparse.Namespace(**{**vars(a), "mode": mode}))
    return out


def render_compare(results: dict, pdf: PdfPages) -> None:
    cols = ["metric"] + list(results)
    rows = []

    def add(label: str, fn) -> None:
        rows.append([label] + [fn(r) for r in results.values()])

    add("throughput (requests/s)", lambda r: f"{r['throughput_rps']:,.0f}")
    add("server CPU (% of 1 core)", lambda r: R.fmt(r["load"]["cpu"]["mean"], 1))
    add("server CPU per 1k requests (ms)", lambda r: R.fmt(cpu_ms_per_1k(r)))
    add("  user (s, whole run)", lambda r: R.fmt(r["server_cpu_split"]["user_s"]))
    add("  kernel (s, whole run)", lambda r: R.fmt(r["server_cpu_split"]["kernel_s"]))
    add("closed-loop p50 (ms)", lambda r: R.fmt(r["latency_ms"]["p50"], 3))
    add("probe p50, full ping (ms)", lambda r: R.fmt(r["probe_ms"]["p50"], 3))
    add("server RSS max (MiB)", lambda r: R.fmt(r["load"]["rss_mb"]["max"]))
    add("errors", lambda r: str(sum(r["errors"].values())))

    notes = []
    if {"tcp", "ping", "persistent"} <= results.keys():
        tcp, ping, pers = (cpu_ms_per_1k(results[m]) for m in ("tcp", "ping", "persistent"))
        notes = [
            ["TCP connect + close (tcp)", f"{tcp:.2f} ms CPU / 1k"],
            ["full ping on a fresh connection (ping)", f"{ping:.2f} ms CPU / 1k"],
            ["protocol on top of TCP (ping - tcp)", f"{ping - tcp:.2f} ms CPU / 1k ({100 * (ping - tcp) / max(ping, 1e-9):.0f}% of a ping)"],
            ["one ping/pong round trip, no TCP setup (persistent)", f"{pers:.2f} ms CPU / 1k"],
        ]
    sections = [("Modes side by side", cols, rows)]
    if notes:
        sections.append(("Where the server CPU goes", ["cost", "value"], notes))
    R.table_page(pdf, "Load test: tcp vs ping vs persistent", sections)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    add_args(ap)
    add_server_args(ap)
    ap.add_argument("--attach", metavar="HOST:PORT", help="benchmark an already-running server instead of launching one")
    ap.add_argument("--pid", type=int, help="pid of the attached server (for resource sampling)")
    a = ap.parse_args()
    print(f"load benchmark: {a.duration:.0f}s, mode {a.mode}, concurrency {a.concurrency}")
    if a.mode == "compare":
        results = run_compare(a)
        first = next(iter(results.values()))
    else:
        results = {a.mode: run(a)}
        first = results[a.mode]
    path = R.report_path("load", a.out)
    with PdfPages(path) as pdf:
        info = {"Server": first["server"], "Command": first["command"], "Git": procmon.git_rev(), **procmon.machine_info()}
        R.title_page(pdf, "kilocore load report", f"{a.duration:.0f} s per mode ({', '.join(results)}), {a.concurrency} concurrent clients", info)
        render_all(results, pdf)
    for r in results.values():
        r.pop("_latency_samples", None)
    R.save_json(path, results if len(results) > 1 else first)
    print(f"report: {path}")


if __name__ == "__main__":
    os.environ.setdefault("PYTHONUNBUFFERED", "1")
    main()
