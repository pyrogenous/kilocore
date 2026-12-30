---
description: How fast Kilocore starts, how much memory it uses, and how to measure it yourself.
---

# Performance

Being light is the point of Kilocore, so we measure it. These numbers come from the benchmark that is part of the project, run on 30 December 2026:

| What | Result |
|---|---|
| From launch to the first answer | 14 to 29 ms (medians of 10 starts, on different runs) |
| Memory with nobody connected | 6.1 MiB |
| Memory under full load | 7.0 MiB at most |
| CPU with nobody connected | 0% |
| Server list checks, each on a new connection | about 4,500 per second, using 74% of one core |
| Size of the program | 3.4 MiB |

The test computer runs Windows 11 with an Intel hybrid CPU, and the server was limited to one fast core. Yours will give different numbers.

## Many players

Here simulated players join, walk around all the time and write in chat every 10 seconds. They all stand within sight of each other, which is the hardest case: everyone has to hear about everyone.

| Players | CPU, of one core | Memory, at most | Messages sent per second | Chat arrives after |
|---|---|---|---|---|
| 50 | 1.7% | 8.3 MiB | 37,000 | 0.7 ms |
| 100 | 5.8% | 9.6 MiB | 149,000 | 1.5 ms |
| 200 | 13% | 14.0 MiB | 601,000 | 3.7 ms |
| 500 | 46% | 34.5 MiB | 3.8 million | 15 ms |
| 1,000 | 95% | 102 MiB | 14.5 million | 60 ms |

Nobody lost their connection. The chat time is the median, measured on the same computer, so your internet connection comes on top. After everyone left, memory went back to between 7 and 9 MiB.

- **Twice the crowd is four times the work.** Players spread over the world cost much less than players in one spot. A thousand in one place is about the limit of a single core.
- **Slow players do not hurt the others.** With 200 players and 20 more who had stopped reading, the server disconnected all 20. Memory peaked at 20 MiB, and chat for the rest was as quick as before.
- **What this leaves out.** The simulated players use offline mode, without encryption or compression. Real accounts cost extra CPU, because each player's messages are encrypted separately. We have not measured that yet.

## Try it yourself

You need [Rust and the source code](./contributing#set-up).

```sh
cd tools
cargo run --release -- bench           # 10 starts, then 30 seconds of load
cargo run --release -- bench startup   # only startup time and memory
cargo run --release -- bench load      # only the load test
cargo run --release -- bench players   # 50, 100, then 200 players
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

For `bench players` you choose the crowd:

| Option | What it does |
|---|---|
| `--players 50,100,200` | How many players, one run after another. |
| `--duration 30` | How long each run lasts, in seconds. |
| `--chat-interval 10` | How often each player writes in chat, in seconds. |
| `--stalled 20` | Adds players who stop reading, to see them disconnected. Give it 50 seconds or more. |

## How to read the results

- **Most of the time goes to the operating system.** Opening and closing a connection costs far more than what Kilocore does with it. That is why `persistent` is much faster than `ping`.
- **A busy server makes you wait in line.** The load test always has 64 requests waiting, so its response times are mostly queueing. A separate check every 20 ms shows how long one extra player would wait.
- **Fast and slow cores.** Many Intel CPUs have both. The benchmark keeps the server on a fast core and the load on the others, otherwise the results jump around.
