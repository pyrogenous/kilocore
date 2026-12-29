<div align="center">

<a href="https://kilomc.org">
  <img src="https://i.ibb.co/206zPrhN/6b77253a-27c9-4968-afce-ef2174c908f4.webp" alt="Kilocore Logo" width="120" />
</a>


# Kilocore



[![CI](https://img.shields.io/github/actions/workflow/status/pyrogenous/kilocore/ci.yml?branch=main&label=CI)](https://github.com/pyrogenous/kilocore/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/pyrogenous/kilocore?&include_prereleases&label=release)](https://github.com/pyrogenous/kilocore/releases)
[![License](https://img.shields.io/github/license/pyrogenous/kilocore)](https://github.com/pyrogenous/kilocore/blob/main/LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-000000?&logo=rust&logoColor=white)](https://www.rust-lang.org/)
![Discord](https://img.shields.io/discord/1587546226684076205?style=flat&logo=discord&logoColor=fff&label=Discord&color=%235865F2)

[Website](https://kilomc.org/) • [Download](https://kilomc.org/get/) • [Docs](https://docs.kilomc.org/) • [Discord](https://discord.gg/egHV9D7Ukc)

</div>

A Minecraft (Java Edition) server written from scratch in Rust, built to use as little CPU and memory as possible. Current state: M1, server list ping (see [MILESTONES.md](MILESTONES.md)).

[Demo](https://github.com/user-attachments/assets/0a641750-d450-4724-9191-11c6fecc20be)

> [!IMPORTANT]
> Kilocore is still at the first milestone (**M1**). At the moment it only accepts the TCP connection, and returns basic server informations as MODT and server icon.
>


## Quick Start

Install command:

```sh
NEEDS TO BE UPDATED
```

Or grab a prebuilt binary from the [GitHub Releases page](https://github.com/pyrogenous/kilocore/releases). I'm still working on the documentation website.

## Goals

- **Ultra-low memory footprint:** Run an idle server in ~5–6 MiB of RAM with zero garbage collection overhead.
- **Minimal CPU usage:** Keep idle CPU near 0% and handle thousands of requests per second on a single pinned core.
- **Fast startup:** Cold-start and accept TCP connections in under ~25 ms.
- **Small binary:** Ship as a single, self-contained executable (~1–2 MiB for core networking).
- **Predictable performance:** Avoid latency spikes and GC pauses by relying on Rust and Tokio async I/O.
- **Incremental milestones:** Build from the ground up with verifiable benchmarks at each stage (M1: status/ping, M2: login & encryption, etc.).

## Milestones

| # | Milestone | Scope | Status |
|---|---|---|---|
| M1 | Server list ping | TCP accept, handshake decode, status response and ping/pong, legacy 0xFE ping, MOTD with colors and gradients, 64x64 server icon, benchmark suite with PDF reports | ✅ |
| M2 | Login | Login start, online-mode authentication, encryption (AES/CFB8), compression, configuration phase | ⏳ |
| M3 | World | Join game, chunk generation and sending, player movement, keep-alive | WIP |
| M4 | Many players | Player list, entity tracking, chat, broadcasts, scaling to many concurrent players at low CPU | WIP |
| M5 | Persistence | Saving and loading worlds and player data | WIP |
  
## Contributions

Contributions are welcome! See [CONTRIBUTING.md](CONTRIBUTING.md)
