---
description: How fast Kilocore starts, how much memory it uses, and how to measure it yourself.
---

# Performance

Being light is the point of Kilocore, so we measure it. These numbers come from the benchmark that is part of the project, run on 30 December 2026:

| What | Result |
|---|---|
| From launch to the first answer | about 30 ms (median of 10 starts) |
| Memory with nobody connected | 6.3 MiB |
| Memory under full load | 7.2 MiB at most |
| CPU with nobody connected | 0% |
| Server list checks, each on a new connection | about 4,200 per second, using 75% of one core |
| Size of the program | 3.8 MiB |

The test computer runs Windows 11 with an Intel hybrid CPU, and the server was limited to one fast core. Yours will give different numbers.

## Many players

Here simulated players join, walk around all the time and write in chat every 10 seconds. They all stand within sight of each other, which is the hardest case: everyone has to hear about everyone. The world is the generated one.

| Players | CPU, of one core | Memory, at most | Messages sent per second | Chat arrives after |
|---|---|---|---|---|
| 50 | 2.5% | 11.9 MiB | 39,000 | 0.8 ms |
| 100 | 6.0% | 13.4 MiB | 158,000 | 1.3 ms |
| 200 | 15% | 18.9 MiB | 633,000 | 3.7 ms |
| 500 | 55% | 36.5 MiB | 3.9 million | 16 ms |
| 1,000 | 88% | 67.7 MiB | 12.5 million | 87 ms |

Nobody lost their connection. The chat time is the median, measured on the same computer, so your internet connection comes on top. After everyone left, memory went back to about 9 MiB. A flat world needs 3 to 4 MiB less with up to 200 players.

- **Twice the crowd is four times the work.** Players spread over the world cost much less than players in one spot. A thousand in one place is over the limit of a single core: they see each other move about 7 times a second instead of 10.
- **Slow players do not hurt the others.** With 200 players and 20 more who had stopped reading, the server disconnected all 20. Memory peaked at 25 MiB, and chat for the rest was as quick as before.
- **What this leaves out.** The simulated players use offline mode, without encryption. Real accounts cost extra CPU, because each player's messages are encrypted separately. We have not measured that yet.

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
| `--world flat` | Uses a flat world instead of a generated one. |
| `--stalled 20` | Adds players who stop reading, to see them disconnected. Give it 50 seconds or more. |

## How to read the results

- **Most of the time goes to the operating system.** Opening and closing a connection costs far more than what Kilocore does with it. That is why `persistent` is much faster than `ping`.
- **A busy server makes you wait in line.** The load test always has 64 requests waiting, so its response times are mostly queueing. A separate check every 20 ms shows how long one extra player would wait.
- **Fast and slow cores.** Many Intel CPUs have both. The benchmark keeps the server on a fast core and the load on the others, otherwise the results jump around.
