---
description: How fast Kilocore starts, how much memory it uses, and how to measure it yourself.
---

# Performance

Being light is the point of Kilocore, so we measure it. These numbers come from the benchmark that is part of the project, run on 30 December 2026:

| What | Result |
|---|---|
| From launch to the first answer | 14 ms (median of 10 starts) |
| Memory with nobody connected | 6.0 MiB |
| Memory under full load | 7.0 MiB at most |
| CPU with nobody connected | 0% |
| Server list checks, each on a new connection | about 3,960 per second, using 90% of one core |
| Size of the program | 3.4 MiB |

The test computer runs Windows 11 with an Intel hybrid CPU, and the server was limited to one fast core. Yours will give different numbers.

They describe a server that answers the server list. They do not tell you how it behaves with a hundred players building at once, because that is not possible yet.

## Try it yourself

You need [Rust and the source code](./contributing#set-up).

```sh
cd tools
cargo run --release -- bench           # everything: 10 starts, then 30 seconds of load
cargo run --release -- bench startup   # only startup time and memory
cargo run --release -- bench load      # only the load test
cargo run --release -- ping            # check one running server
```

The full run writes a PDF report, and the raw numbers as JSON, to `bench/reports/`.

The load test can do different things with `--mode`:

| Mode | What it measures |
|---|---|
| `ping` | A full server list check on a new connection each time, as the game does it. |
| `tcp` | Only opening and closing connections: the cost of the network itself. |
| `persistent` | Many pings over the same connections, without that cost. |
| `compare` | All three in a row, with a comparison page. |

## How to read the results

- **Most of the time goes to the operating system.** Opening and closing a connection costs far more than what Kilocore does with it. That is why `persistent` is much faster than `ping`.
- **A busy server makes you wait in line.** The load test always has 64 requests waiting, so its response times are mostly queueing. A separate check every 20 ms shows how long one extra player would wait.
- **Fast and slow cores.** Many Intel CPUs have both. The benchmark keeps the server on a fast core and the load on the others, otherwise the results jump around.
