"""Build kilocore (release) and run every benchmark into one PDF report.

    python bench/run_all.py                    # build + startup (10 runs) + load (30 s)
    python bench/run_all.py --no-build --runs 5 --duration 60 --concurrency 128
    python bench/run_all.py --mode compare       # tcp vs ping vs persistent
    python bench/run_all.py --cmd "java -jar paper.jar nogui" --cwd ../paper --port 25565 --no-build
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys

from matplotlib.backends.backend_pdf import PdfPages

import bench_load
import bench_startup
import pdfreport as R
import procmon


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--no-build", action="store_true", help="skip `cargo build --release`")
    ap.add_argument("--skip-startup", action="store_true")
    ap.add_argument("--skip-load", action="store_true")
    bench_startup.add_args(ap)
    bench_load.add_args(ap)
    bench_startup.add_server_args(ap)
    a = ap.parse_args()
    a.attach, a.pid = None, None

    if not a.no_build and not a.cmd:
        print("cargo build --release ...")
        r = subprocess.run(["cargo", "build", "--release"], cwd=procmon.ROOT)
        if r.returncode != 0:
            sys.exit("build failed")

    results = {}
    if not a.skip_startup:
        print(f"startup benchmark: {a.runs} runs")
        results["startup"] = bench_startup.run(a)
    if not a.skip_load:
        print(f"load benchmark: {a.duration:.0f}s, mode {a.mode}, concurrency {a.concurrency}")
        results["load"] = bench_load.run_any(a)

    first = results["startup"] if "startup" in results else next(iter(results["load"].values()))
    path = R.report_path("full", a.out)
    with PdfPages(path) as pdf:
        info = {"Server": first["server"], "Command": first["command"], "Git": procmon.git_rev(), **procmon.machine_info()}
        parts = []
        if "startup" in results:
            parts.append(f"{a.runs} cold starts")
        if "load" in results:
            parts.append(f"{a.duration:.0f} s load ({a.mode}) @ {a.concurrency} clients")
        R.title_page(pdf, "kilocore performance report", ", ".join(parts), info)
        if "startup" in results:
            bench_startup.render(results["startup"], pdf)
        if "load" in results:
            bench_load.render_all(results["load"], pdf)
    for r in results.get("load", {}).values():
        r.pop("_latency_samples", None)
    R.save_json(path, results)
    print(f"report: {path}")


if __name__ == "__main__":
    os.environ.setdefault("PYTHONUNBUFFERED", "1")
    main()
