---
description: How fast Kilocore starts, how much memory it uses, and how to measure it yourself.
---

# Performance

Being light is the point of Kilocore, so we measure it. These numbers come from the benchmark that is part of the project, run on 1 January 2027. The full reports of this and earlier versions are on our [benchmarks page](https://kilomc.org/benchmarks/).

| What | Result |
|---|---|
| From launch to the first answer | about 18 ms (median of 10 starts) |
| Memory with nobody connected | 6.3 MiB |
| Memory under full load | 7.3 MiB at most |
| CPU with nobody connected | 0% |
| Server list checks, each on a new connection | about 3,900 per second, using 84% of one core |
| Size of the program | 5.0 MiB |

The test computer runs Windows 11 with an Intel hybrid CPU, and the server was limited to one fast core. Yours will give different numbers.

## Many players

Here simulated players join, walk around all the time and write in chat every 10 seconds. They all stand within sight of each other, which is the hardest case: everyone has to hear about everyone. The world is the generated one.

| Players | CPU, of one core | Memory, at most | Messages sent per second | Chat arrives after |
|---|---|---|---|---|
| 50 | 7.9% | 43.9 MiB | 39,000 | 0.7 ms |
| 100 | 9.1% | 46.6 MiB | 158,000 | 1.5 ms |
| 200 | 11% | 52.2 MiB | 630,000 | 3.2 ms |
| 500 | 42% | 70.2 MiB | 3.9 million | 13 ms |
| 1,000 | 96% | 119 MiB | 15.9 million | 67 ms |

Nobody lost their connection. The chat time is the median, measured on the same computer, so your internet connection comes on top. After everyone left, memory went back to 10 to 13 MiB. A flat world needs much less: 16 MiB with 200 players.

- **New land is the largest part.** Since the world is [the same as in Minecraft 26.3](./world#how-close-it-is-to-the-official-game), making a chunk takes more work and remembers more about its neighbors. In version 0.3.0, with simpler land, 50 players needed 11.5 MiB and 1.8% of a core, and joined in 0.3 seconds instead of 2.6.
- **Twice the crowd is four times the work.** Players spread over the world cost much less than players in one spot. A thousand in one place is about the limit of a single core.
- **Slow players do not hurt the others.** With 200 players and 20 more who had stopped reading, the server disconnected all 20. Memory peaked at 55 MiB, and chat for the rest was as quick as before.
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
