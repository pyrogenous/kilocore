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

The suite is part of the developer tools in `tools/`, written in Rust. From the repository root:

```sh
cd tools
cargo run --release                    # window: pick Benchmark
cargo run --release -- bench           # full run: startup and 30 s load, PDF + JSON in bench/reports/
cargo run --release -- bench startup   # startup time and memory
cargo run --release -- bench load      # load test (--mode tcp|ping|persistent|compare)
cargo run --release -- ping            # ping a running server once
```

## Reading the numbers

- **Core pinning.** On hybrid CPUs the server is pinned to one performance core and the load generator to the other cores (`--server-cpus auto`). Otherwise the OS may move the server to an efficiency core halfway through and throughput drops by about half.
- **Latency under load is queueing.** The load test is a closed loop, so average latency is concurrency divided by throughput. A separate probe sends one ping every 20 ms to report the latency a single player sees.
- **Most of the cost is the kernel.** Opening and closing a TCP connection costs far more than the protocol work, so the `persistent` mode, which reuses connections, is much faster than `ping`.
