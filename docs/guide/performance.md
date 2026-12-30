# Performance

Measured with the benchmark suite in the repository, on Windows 11 with an Intel hybrid CPU and the server pinned to one performance core:

| Metric | Result |
|---|---|
| Startup to first status response | ~22 ms (median) |
| Memory (RSS) when idle | ~6 MiB |
| New connections, handshake + status + ping | ~3,500/s at 54% of one core |
| Pings on kept-alive connections | ~50,000/s |
| Offline login through configuration | ~0.4 ms per player |
| RSA key generation (first online login) | ~3 ms |

## Running the benchmarks

The suite is in `bench/` and needs Python 3. From the repository root:

```powershell
.\bench.ps1          # full run: startup and 30 s load, PDF + JSON in bench/reports/
.\bench.ps1 startup  # startup time and memory
.\bench.ps1 load     # load test (--mode tcp|ping|persistent|compare)
.\bench.ps1 ping     # ping a running server once
```

The first run creates a Python virtual environment in `bench/.venv`.

## Reading the numbers

- **Core pinning.** On hybrid CPUs the server is pinned to one performance core and the load generator to the other cores (`--server-cpus auto`). Otherwise the OS may move the server to an efficiency core halfway through and throughput drops by about half.
- **Latency under load is queueing.** The load test is a closed loop, so average latency is concurrency divided by throughput. A separate probe sends one ping every 20 ms to report the latency a single player sees.
- **Most of the cost is the kernel.** Opening and closing a TCP connection costs far more than the protocol work, so the `persistent` mode, which reuses connections, is much faster than `ping`.
