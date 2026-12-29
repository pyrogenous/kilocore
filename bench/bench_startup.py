"""Startup benchmark: spawn the server N times, time until it answers a ping, record memory.

    python bench/bench_startup.py                      # kilocore release build, 10 runs
    python bench/bench_startup.py --runs 20
    python bench/bench_startup.py --cmd "java -jar paper.jar nogui" --cwd ../paper --port 25565
"""

from __future__ import annotations

import argparse
import os
import time
from pathlib import Path

import matplotlib.pyplot as plt
import psutil
from matplotlib.backends.backend_pdf import PdfPages

import pdfreport as R
import procmon


def add_args(ap: argparse.ArgumentParser) -> None:
    ap.add_argument("--runs", type=int, default=10, help="number of cold starts (default 10)")
    ap.add_argument("--settle", type=float, default=1.0, help="seconds to wait after ready before sampling memory")


def add_server_args(ap: argparse.ArgumentParser) -> None:
    g = ap.add_argument_group("server under test")
    g.add_argument("--binary", type=Path, default=procmon.DEFAULT_BINARY, help="kilocore binary")
    g.add_argument("--workers", type=int, default=1, help="kilocore worker_threads (1 = single-threaded)")
    g.add_argument("--cmd", help="custom server command instead of kilocore (e.g. a vanilla/Paper jar)")
    g.add_argument("--cwd", help="working directory for --cmd")
    g.add_argument(
        "--server-cpus",
        default="auto",
        help="pin the server: 'auto' (default: one fast physical core for --workers 1, all fast cores "
        "otherwise; load generators avoid them), 'none', or a list like 2,3 or 0-5",
    )
    g.add_argument("--host", default="127.0.0.1")
    g.add_argument("--port", type=int, default=procmon.DEFAULT_PORT)
    g.add_argument("--out", help="PDF output path (default bench/reports/<timestamp>-<kind>.pdf)")


def make_spec(a: argparse.Namespace) -> procmon.ServerSpec:
    if a.cmd:
        spec = procmon.custom_spec(a.cmd, a.cwd, a.host, a.port)
    else:
        spec = procmon.kilocore_spec(a.binary, a.port, a.workers)
    spec.cpus = procmon.resolve_cpus(a.server_cpus, 1 if a.cmd else a.workers)
    if spec.cpus:
        spec.label += f", pinned to CPUs {_ranges(spec.cpus)}"
    return spec


def _ranges(cpus: list[int]) -> str:
    """[0, 1, 2, 5] -> '0-2,5'."""
    groups: list[list[int]] = []
    for c in sorted(cpus):
        if groups and c == groups[-1][-1] + 1:
            groups[-1].append(c)
        else:
            groups.append([c])
    return ",".join(f"{g[0]}" if len(g) == 1 else f"{g[0]}-{g[-1]}" for g in groups)


def run(a: argparse.Namespace) -> dict:
    spec = make_spec(a)
    if not procmon.port_free(spec.host, spec.port):
        raise SystemExit(f"{spec.host}:{spec.port} is already in use; stop that server or pass --port")
    runs = []
    try:
        for i in range(a.runs):
            t0 = time.perf_counter()
            proc = procmon.launch(spec)
            try:
                ready = procmon.wait_ready(proc, spec, t0)
                ps = psutil.Process(proc.pid)
                rss_ready, threads_ready, handles_ready = procmon.proc_tree_stats(ps)
                time.sleep(a.settle)
                rss_settled, threads, handles = procmon.proc_tree_stats(ps)
                runs.append(
                    {
                        "run": i + 1,
                        "port_open_ms": ready.port_open_ms,
                        "first_status_ms": ready.first_status_ms,
                        "rss_ready_mb": rss_ready / 2**20,
                        "rss_settled_mb": rss_settled / 2**20,
                        "threads": threads,
                        "handles": handles,
                    }
                )
                print(
                    f"  run {i + 1:>2}/{a.runs}: ready in {ready.first_status_ms:8.2f} ms, "
                    f"RSS {rss_settled / 2**20:6.2f} MiB, {threads} threads"
                )
            finally:
                procmon.stop(proc)
            time.sleep(0.2)  # let the OS release the port
    finally:
        spec.cleanup()

    binary = Path(spec.cmd[0])
    return {
        "kind": "startup",
        "server": spec.label,
        "command": " ".join(spec.cmd),
        "binary_size_mb": binary.stat().st_size / 2**20 if binary.exists() else None,
        "runs": runs,
        "summary": {k: R.describe([r[k] for r in runs]) for k in ("port_open_ms", "first_status_ms", "rss_ready_mb", "rss_settled_mb")},
    }


def render(res: dict, pdf: PdfPages) -> None:
    s = res["summary"]
    cols = ["metric", "min", "mean", "p50", "p90", "max", "stdev"]
    rows = []
    for key, label in [
        ("port_open_ms", "TCP port open (ms)"),
        ("first_status_ms", "first status reply (ms)"),
        ("rss_ready_mb", "RSS at ready (MiB)"),
        ("rss_settled_mb", "RSS idle after settle (MiB)"),
    ]:
        d = s[key]
        rows.append([label] + [R.fmt(d[c]) for c in cols[1:]])
    last = res["runs"][-1] if res["runs"] else {}
    extra = [
        ["runs", str(len(res["runs"]))],
        ["binary size (MiB)", R.fmt(res["binary_size_mb"]) if res["binary_size_mb"] else "-"],
        ["threads (idle)", str(last.get("threads", "-"))],
        ["handles / fds (idle)", str(last.get("handles", "-"))],
    ]
    R.table_page(pdf, "Startup", [("Cold start timings and memory", cols, rows), ("Process", ["item", "value"], extra)])

    runs = [r["run"] for r in res["runs"]]
    fig, (ax1, ax2) = plt.subplots(2, 1, figsize=R.A4_LANDSCAPE)
    fig.suptitle("Startup per run", weight="bold", color=R.ACCENT)
    ax1.bar(runs, [r["first_status_ms"] for r in res["runs"]], color=R.ACCENT, label="first status reply")
    ax1.plot(runs, [r["port_open_ms"] for r in res["runs"]], "o-", color="#e07a1f", label="TCP port open")
    ax1.set_ylabel("ms since spawn")
    ax1.set_xlabel("run")
    ax1.legend()
    ax2.bar(runs, [r["rss_settled_mb"] for r in res["runs"]], color="#5b8e7d", label="RSS idle")
    ax2.plot(runs, [r["rss_ready_mb"] for r in res["runs"]], "o-", color="#a23e48", label="RSS at ready")
    ax2.set_ylabel("MiB")
    ax2.set_xlabel("run")
    ax2.legend()
    fig.tight_layout()
    pdf.savefig(fig)
    plt.close(fig)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    add_args(ap)
    add_server_args(ap)
    a = ap.parse_args()
    print(f"startup benchmark: {a.runs} runs")
    res = run(a)
    path = R.report_path("startup", a.out)
    with PdfPages(path) as pdf:
        info = {"Server": res["server"], "Command": res["command"], "Git": procmon.git_rev(), **procmon.machine_info()}
        R.title_page(pdf, "kilocore startup report", f"{a.runs} cold starts, ready = first valid status response", info)
        render(res, pdf)
    R.save_json(path, res)
    print(f"report: {path}")


if __name__ == "__main__":
    os.environ.setdefault("PYTHONUNBUFFERED", "1")
    main()
