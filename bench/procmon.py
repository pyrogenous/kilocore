"""Server process launching and resource sampling."""

from __future__ import annotations

import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path

import psutil

import mcproto

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_BINARY = ROOT / "target" / "release" / ("kilocore.exe" if os.name == "nt" else "kilocore")
DEFAULT_PORT = 25599

BENCH_CONFIG = """\
[network]
bind = "127.0.0.1:{port}"
max_connections = 100000
handshake_timeout_ms = 5000
worker_threads = {workers}

[status]
version_name = "kilocore-bench"
protocol = -1
max_players = 100
online_players = 0
player_sample = []
motd = ["<gradient:#00c6ff:#0072ff>KC Powered Minecraft Server</gradient>", "&7benchmark run"]
icon = "server-icon.png"

[login]
disconnect_message = "&cbench"

[update]
# No GitHub requests while measuring.
check = false
"""


def core_topology() -> list[tuple[int, list[int]]]:
    """Physical cores as (efficiency class, logical CPUs). Higher class = faster core
    (Intel P-cores, ARM big cores); every class is 0 on a CPU whose cores are all alike."""
    if os.name == "nt":
        import ctypes
        import struct as st

        k32 = ctypes.windll.kernel32
        size = ctypes.c_uint32(0)
        k32.GetLogicalProcessorInformationEx(0, None, ctypes.byref(size))  # 0 = RelationProcessorCore
        buf = ctypes.create_string_buffer(size.value)
        if not k32.GetLogicalProcessorInformationEx(0, buf, ctypes.byref(size)):
            return []
        raw, off, cores = buf.raw, 0, []
        while off < size.value:
            rec_size = st.unpack_from("<I", raw, off + 4)[0]
            eff = raw[off + 9]
            groups = st.unpack_from("<H", raw, off + 30)[0]
            logical = []
            for g in range(groups):
                mask, group = st.unpack_from("<QH", raw, off + 32 + 16 * g)
                logical += [group * 64 + bit for bit in range(64) if mask >> bit & 1]
            cores.append((eff, logical))
            off += rec_size
        return cores
    seen, cores = set(), []
    for d in sorted(Path("/sys/devices/system/cpu").glob("cpu[0-9]*"), key=lambda d: int(d.name[3:])):
        sib = d / "topology" / "thread_siblings_list"
        if not sib.exists():
            continue
        logical = []
        for part in sib.read_text().strip().split(","):
            x, _, y = part.partition("-")
            logical += list(range(int(x), int(y or x) + 1))
        if logical[0] in seen:
            continue
        seen.update(logical)
        cap = d / "cpu_capacity"
        cores.append((int(cap.read_text()) if cap.exists() else 0, logical))
    return cores or [(0, [i]) for i in range(psutil.cpu_count() or 1)]


def auto_server_cpus(workers: int) -> list[int] | None:
    """Default pinning. Single-threaded server: one whole fast physical core (both
    hyperthreads), so neither the scheduler nor a load-generator process can move it to a
    slow core or share its core. Multi-threaded: all fast cores. None on a 1-2 core machine."""
    cores = core_topology()
    if len(cores) < 3:
        return None
    top = max(e for e, _ in cores)
    fast = [l for e, l in cores if e == top]
    if workers == 1:
        return fast[1] if len(fast) > 1 else fast[0]  # skip core 0: it takes most interrupts
    if len(fast) == len(cores):
        return None  # uniform CPU, nothing to choose
    return sorted(c for l in fast for c in l)


def resolve_cpus(arg: str | None, workers: int = 1) -> list[int] | None:
    """--server-cpus: 'auto' (default), 'none', or a list like '2,3' / '0-5'."""
    if arg is None or arg == "auto":
        return auto_server_cpus(workers)
    if arg == "none":
        return None
    cpus: list[int] = []
    for part in arg.split(","):
        a, _, b = part.partition("-")
        cpus.extend(range(int(a), int(b or a) + 1))
    return cpus


def client_cpus(server_cpus: list[int] | None) -> list[int] | None:
    """Everything except the server's CPUs (None = no pinning)."""
    if not server_cpus:
        return None
    rest = [c for _, l in core_topology() for c in l if c not in server_cpus]
    return sorted(rest) or None


def cpu_layout() -> str:
    cores = core_topology()
    classes = {e for e, _ in cores}
    if len(classes) < 2:
        return "uniform cores"
    top = max(classes)
    fast = sum(1 for e, _ in cores if e == top)
    return f"hybrid: {fast} fast + {len(cores) - fast} efficiency cores"


@dataclass
class ServerSpec:
    """How to run the server under test."""

    cmd: list[str]
    cwd: Path
    host: str
    port: int
    label: str
    tmpdir: tempfile.TemporaryDirectory | None = None
    # Logical CPUs the server may run on. Unpinned, the scheduler moves a single-threaded
    # server between cores mid-run: onto an E-core of a hybrid CPU (about half the speed),
    # or next to a load-generator process on a hyperthread sibling (about -17%).
    cpus: list[int] | None = None

    def cleanup(self) -> None:
        if self.tmpdir is not None:
            self.tmpdir.cleanup()


def kilocore_spec(binary: Path = DEFAULT_BINARY, port: int = DEFAULT_PORT, workers: int = 1) -> ServerSpec:
    if not binary.exists():
        sys.exit(f"server binary not found: {binary}\nbuild it with: cargo build --release")
    tmp = tempfile.TemporaryDirectory(prefix="kilocore-bench-")
    d = Path(tmp.name)
    (d / "server.toml").write_text(BENCH_CONFIG.format(port=port, workers=workers))
    icon = ROOT / "server-icon.png"
    if icon.exists():
        shutil.copy(icon, d / "server-icon.png")
    return ServerSpec([str(binary), "--config", str(d / "server.toml")], d, "127.0.0.1", port, f"kilocore (workers={workers})", tmp)


def custom_spec(cmd: str, cwd: str | None, host: str, port: int) -> ServerSpec:
    """Any server, e.g. --cmd "java -Xmx1G -jar paper.jar nogui" --cwd ./paper."""
    return ServerSpec(shlex.split(cmd, posix=os.name != "nt"), Path(cwd or "."), host, port, cmd)


def port_free(host: str, port: int) -> bool:
    """True if nothing is accepting connections on host:port."""
    import socket

    try:
        with socket.create_connection((host, port), timeout=0.5):
            return False
    except OSError:
        return True


def launch(spec: ServerSpec) -> subprocess.Popen:
    flags = subprocess.CREATE_NEW_PROCESS_GROUP if os.name == "nt" else 0
    proc = subprocess.Popen(
        spec.cmd,
        cwd=spec.cwd,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        creationflags=flags,
    )
    if spec.cpus:
        try:
            psutil.Process(proc.pid).cpu_affinity(spec.cpus)
        except (psutil.Error, ValueError, OSError) as e:
            print(f"  warning: could not pin server to CPUs {spec.cpus}: {e}")
    return proc


@dataclass
class ReadyTimes:
    port_open_ms: float  # first successful TCP connect
    first_status_ms: float  # first valid status response


def _port_accepts(host: str, port: int, timeout: float) -> bool:
    """One short connect attempt. A short timeout matters on Windows, where a refused
    connect is retried by the OS for ~0.5-2 s instead of failing immediately."""
    import socket

    try:
        with socket.create_connection((host, port), timeout=timeout):
            return True
    except OSError:
        return False


def wait_ready(proc: subprocess.Popen, spec: ServerSpec, t0: float, timeout: float = 120.0) -> ReadyTimes:
    """Polls until the server answers a full status ping. t0 = perf_counter() just before spawn.
    Resolution is a few ms (probe timeout)."""
    port_open = None
    deadline = t0 + timeout
    while time.perf_counter() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"server exited early with code {proc.returncode}")
        if port_open is None:
            if not _port_accepts(spec.host, spec.port, 0.005):
                time.sleep(0.001)
                continue
            port_open = time.perf_counter()
        try:
            mcproto.ping(spec.host, spec.port, timeout=2.0)
            now = time.perf_counter()
            return ReadyTimes((port_open - t0) * 1e3, (now - t0) * 1e3)
        except (OSError, ValueError, ConnectionError):
            # Port is open but the server is not answering pings yet (e.g. Java still loading).
            time.sleep(0.01)
    raise TimeoutError("server did not become ready")


def stop(proc: subprocess.Popen) -> None:
    if proc.poll() is not None:
        return
    try:
        parent = psutil.Process(proc.pid)
        children = parent.children(recursive=True)
    except psutil.NoSuchProcess:
        return
    for p in [parent, *children]:
        try:
            p.kill()
        except psutil.NoSuchProcess:
            pass
    proc.wait(timeout=10)


def proc_tree_stats(proc: psutil.Process) -> tuple[float, int, int]:
    """(rss bytes, threads, handles/fds) of the process plus its children."""
    rss = threads = handles = 0
    for p in [proc, *proc.children(recursive=True)]:
        try:
            with p.oneshot():
                rss += p.memory_info().rss
                threads += p.num_threads()
                handles += p.num_handles() if os.name == "nt" else p.num_fds()
        except psutil.NoSuchProcess:
            pass
    return rss, threads, handles


@dataclass
class Sampler:
    """Background thread sampling CPU / memory of a process every `interval` seconds."""

    pid: int
    interval: float = 0.25
    t: list[float] = field(default_factory=list)
    cpu: list[float] = field(default_factory=list)  # % of one core
    rss_mb: list[float] = field(default_factory=list)
    threads: list[int] = field(default_factory=list)
    handles: list[int] = field(default_factory=list)
    marks: dict[str, float] = field(default_factory=dict)

    def __post_init__(self) -> None:
        self._proc = psutil.Process(self.pid)
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._t0 = time.perf_counter()

    def _cpu_seconds(self) -> float:
        total = 0.0
        for p in [self._proc, *self._proc.children(recursive=True)]:
            try:
                c = p.cpu_times()
                total += c.user + c.system
            except psutil.NoSuchProcess:
                pass
        return total

    def start(self) -> "Sampler":
        self._last_cpu = self._cpu_seconds()
        self._last_t = time.perf_counter()
        self._thread.start()
        return self

    def mark(self, name: str) -> None:
        self.marks[name] = time.perf_counter() - self._t0

    def mark_at(self, name: str, perf_counter_value: float) -> None:
        self.marks[name] = perf_counter_value - self._t0

    def _run(self) -> None:
        while not self._stop.wait(self.interval):
            try:
                now = time.perf_counter()
                cpu_s = self._cpu_seconds()
                rss, th, h = proc_tree_stats(self._proc)
            except psutil.NoSuchProcess:
                return
            dt = now - self._last_t
            self.t.append(now - self._t0)
            self.cpu.append(100.0 * (cpu_s - self._last_cpu) / dt if dt > 0 else 0.0)
            self.rss_mb.append(rss / 2**20)
            self.threads.append(th)
            self.handles.append(h)
            self._last_cpu, self._last_t = cpu_s, now

    def stop(self) -> None:
        self._stop.set()
        self._thread.join()

    def window(self, start: str, end: str) -> dict[str, list]:
        a, b = self.marks[start], self.marks[end]
        idx = [i for i, x in enumerate(self.t) if a < x <= b]
        return {k: [getattr(self, k)[i] for i in idx] for k in ("t", "cpu", "rss_mb", "threads", "handles")}


def machine_info() -> dict[str, str]:
    import platform

    freq = psutil.cpu_freq()
    return {
        "OS": f"{platform.system()} {platform.release()} ({platform.version()})",
        "CPU": platform.processor() or platform.machine(),
        "Cores": f"{psutil.cpu_count(logical=False)} physical / {psutil.cpu_count()} logical"
        + (f" @ {freq.max:.0f} MHz" if freq and freq.max else "")
        + f" ({cpu_layout()})",
        "RAM": f"{psutil.virtual_memory().total / 2**30:.1f} GiB",
        "Python": platform.python_version(),
    }


def git_rev() -> str:
    try:
        out = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, capture_output=True, text=True, timeout=5)
        if out.returncode == 0:
            dirty = subprocess.run(["git", "status", "--porcelain"], cwd=ROOT, capture_output=True, text=True, timeout=5).stdout.strip()
            return out.stdout.strip() + (" (dirty)" if dirty else "")
    except (OSError, subprocess.SubprocessError):
        pass
    return "n/a"
