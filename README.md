<div align="center">

<a href="https://kilomc.org">
  <img src="https://i.ibb.co/206zPrhN/6b77253a-27c9-4968-afce-ef2174c908f4.webp" alt="Kilocore Logo" width="120" />
</a>

# Kilocore

[![CI](https://img.shields.io/github/actions/workflow/status/pyrogenous/kilocore/ci.yml?branch=master&label=CI)](https://github.com/pyrogenous/kilocore/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/pyrogenous/kilocore?&include_prereleases&label=release)](https://github.com/pyrogenous/kilocore/releases)
[![License](https://img.shields.io/github/license/pyrogenous/kilocore)](https://github.com/pyrogenous/kilocore/blob/master/LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.88%2B-000000?&logo=rust&logoColor=white)](https://www.rust-lang.org/)
![Discord](https://img.shields.io/discord/1587546226684076205?style=flat&logo=discord&logoColor=fff&label=Discord&color=%235865F2)

[Website](https://kilomc.org/) • [Download](https://kilomc.org/get/) • [Docs](https://docs.kilomc.org/) • [Discord](https://discord.gg/egHV9D7Ukc)

</div>

A Minecraft: Java Edition server written from scratch in Rust, built to use as little CPU and memory as possible.

[Demo](https://github.com/user-attachments/assets/0a641750-d450-4724-9191-11c6fecc20be)

> [!IMPORTANT]
> Kilocore is at the fifth milestone (**M5**). Players on Minecraft 26.1 to 26.3 can explore a generated world together, build, collect items and survive hunger and falls. There is no crafting, no containers, no mobs and no combat yet, and nothing is saved: saving is M6.

## Quick start

Download the binary for your platform from the [latest release](https://github.com/pyrogenous/kilocore/releases/latest) and run it. On first start it writes a default `server.toml` in the current directory.

**Linux** (x86_64; for ARM use `aarch64-unknown-linux-musl`)

```sh
curl -fLo kilocore https://github.com/pyrogenous/kilocore/releases/latest/download/kilocore-x86_64-unknown-linux-musl
chmod +x kilocore
./kilocore
```

**macOS** (Apple silicon; for Intel use `x86_64-apple-darwin`)

```sh
curl -fLo kilocore https://github.com/pyrogenous/kilocore/releases/latest/download/kilocore-aarch64-apple-darwin
chmod +x kilocore
./kilocore
```

**Windows** (PowerShell)

```powershell
Invoke-WebRequest -OutFile kilocore.exe https://github.com/pyrogenous/kilocore/releases/latest/download/kilocore-x86_64-pc-windows-msvc.exe
.\kilocore.exe
```

Every binary has a `.sha256` file next to it in the release. Linux builds are static (musl) and run on any distribution.

**From source** (Rust 1.88 or newer)

```sh
git clone https://github.com/pyrogenous/kilocore
cd kilocore
cargo run --release
```

The developer tools in `tools/` wrap the common builds, benchmarks and data generation in a window, and every job is also a command:

```sh
cd tools
cargo run --release                         # open the window
cargo run --release -- build                # release build, prints path and size
cargo run --release -- build --check        # cargo fmt --check, clippy and tests first
cargo run --release -- build --dev          # debug build
cargo run --release -- build --package      # copy to dist/ as kilocore-<target> with a .sha256
cargo run --release -- build --run -- --version   # build, then run with the arguments after --
```

If a server started from `target/release` is still running on Windows, the tool builds to `target/build` instead of failing on the locked file.

## Usage

```
kilocore [--config <path>]                  run the server (default config: server.toml)
kilocore update [--check] [--yes] [--pre]   update to the latest release
kilocore --version
```

Set `KILOCORE_LOG=debug` for more detailed logs.

## Configuration

All settings live in `server.toml`. The defaults:

```toml
[network]
bind = "0.0.0.0:25565"
max_connections = 1024
handshake_timeout_ms = 5000
worker_threads = 1            # 1 = single-threaded (lowest overhead), 0 = one per core

[status]
version_name = "kilocore 0.1"
protocol = -1                 # -1 = echo the client's protocol, so every version sees the server as compatible
max_players = 20              # players who can be in the world at once
player_sample = []            # names shown when hovering the player count
motd = ["KC Powered Minecraft Server"]
icon = "server-icon.png"      # 64x64 PNG, relative to server.toml; missing = no icon

[login]
online_mode = true            # verify accounts with Mojang; false = offline mode
compression_threshold = 256   # zlib-compress packets of at least this many bytes; -1 = off
timeout_ms = 30000            # login and configuration must finish within this
disconnect_message = "&eThis server needs Minecraft 26.1 or newer to join the world."  # for 1.20.5 to 1.21.11

[world]
generator = "noise"           # natural terrain, or "flat"
seed = 0                      # a new file gets a random one
operators = []                # names of players who may use /gamemode
view_distance = 6             # chunks sent around the player in each direction (2 to 32)
game_mode = "creative"        # survival, creative, adventure or spectator
keep_alive_interval_ms = 10000
keep_alive_timeout_ms = 30000 # a client that does not answer within this is disconnected

[update]
check = true
check_interval_hours = 24     # 0 = only at startup
prereleases = false
```

### MOTD formatting

The MOTD takes one or two lines and supports:

| Syntax | Effect |
|---|---|
| `&0`–`&9`, `&a`–`&f` | Classic colors |
| `&l` `&o` `&n` `&m` `&k` | Bold, italic, underline, strikethrough, obfuscated |
| `&r` | Reset formatting |
| `&#RRGGBB` | Hex color (1.16+) |
| `<gradient:#00c6ff:#0072ff>text</gradient>` | Color gradient with two or more stops (`#RGB`, `#RRGGBB` or color names like `gold`) |
| `&&` | A literal `&` |

```toml
motd = ["<gradient:#00c6ff:#0072ff>KC Powered Minecraft Server</gradient>", "&7lightweight, written in Rust"]
```

For full control, `motd_json` takes a raw JSON text component and replaces `motd`.

### Login

Clients from 1.20.5 (protocol 766) onward can log in; older ones get an "Outdated client" message. In online mode the server generates its RSA key on the first login (a few milliseconds), encrypts the connection with AES/CFB8 and checks the player with Mojang's session server, so only genuine accounts get in. Offline mode skips all of that and derives each player's UUID from their name, like vanilla. After the configuration phase, 26.1 to 26.3 clients (protocols 775 to 777) join the world; 1.20.5 to 1.21.11 clients are disconnected with `disconnect_message`.

### World and survival

`generator = "noise"` makes terrain from the seed: 19 biomes, caves, ores, trees and seas, by a small generator of our own (not vanilla's shapes, no structures). `"flat"` is bedrock, two dirt and grass. Blocks nobody changed are not kept: only their compressed packets are, up to 16 MiB, and a changed chunk owns copies of the 16×16×16 sections that differ.

Blocks break with vanilla's timing, tools and drops, and take vanilla's shape when placed; reach, space, game mode and digging time are checked. Players have an inventory, health and hunger, and die of falls, drowning, lava, cactus, starvation and the void. Everything is kept in memory only, and an item keeps its count and damage but no other component. Operators (by name, so only trust them with `online_mode = true`) change modes with `/gamemode <mode> [player]`.

### Players and chat

Players on any mix of 26.1 to 26.3 see each other move, and the server list and the tab list show who is really online. When `max_players` are in, the next one is turned away. Chat is limited to 256 characters and, after a burst of 10, one message a second. The commands are `/help`, `/list`, `/ping` and, for operators, `/gamemode`.

### Console

The server reads commands from stdin, one per line, with or without `/`: `op`, `deop`, `gamemode <mode> <player>`, `say`, `list`, `kick <player> [reason]`, `status`, `help` and `stop`. It is plain text without prompts or escape codes, so it works through pipes. When stdin is closed or empty, the server runs on without a console. `op` and `deop` last until the server stops; `operators` in `server.toml` is permanent.

Movement goes out 10 times a second, and each message is encoded once per game version and shared by everyone who receives it. Every player has a queue of at most 512 KiB: a client that stops reading is disconnected instead of filling the server's memory.

## Updates

The server checks GitHub for a newer release at startup and then every 24 hours, on a background thread, and logs a line when one is out. It never installs anything by itself. To update, stop the server and run:

```
kilocore update           # shows the release notes and asks before installing
kilocore update --check   # only reports whether an update exists
kilocore update --yes     # installs without asking (for scripts)
kilocore update --pre     # includes pre-releases
```

The updater downloads the binary for your platform, checks its SHA-256 against the release, and swaps it in place of the current executable. The previous binary is kept as `kilocore.old` (`kilocore.exe.old` on Windows) until the next start. Set `KILOCORE_UPDATE_REPO=owner/name` to follow a fork.

## Performance

Measured with the included benchmark suite on Windows 11 (Intel hybrid CPU, server pinned to one performance core):

| Metric | Result |
|---|---|
| Startup to first status response | ~30 ms (median) |
| Memory (RSS) when idle | ~6.3 MiB |
| New connections, handshake + status + ping | ~4,200/s at 75% of one core |

With simulated players who all stand within sight of each other, move all the time and chat every 10 seconds (generated world, offline mode, no encryption):

| Players | CPU, one core | Peak memory (RSS) | Sent to players | Chat delay, median / p99 |
|---|---|---|---|---|
| 50 | 2.5% | 11.9 MiB | 39,000 packets/s | 0.8 / 2.3 ms |
| 100 | 6.0% | 13.4 MiB | 158,000 packets/s | 1.3 / 4.1 ms |
| 200 | 15% | 18.9 MiB | 633,000 packets/s | 3.7 / 10 ms |
| 500 | 55% | 36.5 MiB | 3.9 million packets/s | 16 / 34 ms |
| 1,000 | 88% | 67.7 MiB | 12.5 million packets/s | 87 / 166 ms |

A crowd costs the square of its size, because everyone sees everyone: 1,000 players in one spot are too many for a single core, and movement drops from 10 to about 7 updates a second.

Run the benchmarks yourself:

```sh
cd tools
cargo run --release                    # window: pick Benchmark
cargo run --release -- bench           # full run: startup and 30 s load, PDF + JSON in bench/reports/
cargo run --release -- bench startup   # startup time and memory
cargo run --release -- bench load      # load test (--mode tcp|ping|persistent|compare)
cargo run --release -- bench players --players 50,100,200   # simulated players who move and chat
cargo run --release -- ping            # ping a running server once
```

On hybrid CPUs the server is pinned to one performance core and the load generator to the other cores (`--server-cpus auto`), so results do not depend on where the OS schedules the process.

## Milestones

| # | Milestone | Scope | Status |
|---|---|---|---|
| M1 | Server list ping | TCP accept, handshake decode, status response and ping/pong, legacy 0xFE ping, MOTD with colors and gradients, 64x64 server icon, benchmark suite with PDF reports, self-update | ✅ Done |
| M2 | Login | Login start, online-mode authentication, encryption (AES/CFB8), compression, configuration phase | ✅ Done |
| M3 | World | Registry data, finish configuration, join game, chunk generation and sending, player movement, keep-alive | ✅ Done |
| M4 | Many players | Player list, entity tracking, chat, broadcasts, scaling to many concurrent players at low CPU | ✅ Done |
| M5 | Playable core | Block and item registries, terrain generator, mutable chunks, breaking and placing, inventory, items, health and hunger, `/gamemode` | ✅ Done |
| M6 | Persistence | Saving and loading worlds and player data | ⏳ Next |
| Later | Vanilla systems | Crafting and containers, fluids and gravity, day and night, combat, mobs, redstone | Planned |

## Goals

- **Low memory:** an idle server in ~6 MiB of RAM, with no garbage collector.
- **Low CPU:** idle CPU near 0%, thousands of requests per second on a single core.
- **Fast startup:** accepting connections in under ~25 ms from a cold start.
- **Single binary:** one self-contained executable of a few MiB, no runtime to install.
- **Predictable latency:** no GC pauses; async I/O on Tokio.
- **Measured progress:** every milestone ships with benchmarks that verify the goals above.

## Releasing

Versions follow [semver](https://semver.org/) and live in `Cargo.toml`. To publish one, start the **Release** workflow from the Actions tab and pick patch, minor or major, or use the [GitHub CLI](https://cli.github.com/):

```sh
gh workflow run release.yml -f bump=minor                   # 0.3.0 to 0.4.0
gh workflow run release.yml -f bump=minor -f channel=beta   # pre-release 0.4.0-beta.1 (alpha, beta or rc)
```

The workflow:

1. bumps the version, runs the tests, commits `Release vX.Y.Z` and pushes the `vX.Y.Z` tag;
2. builds Windows x64, Linux x64 and arm64 (static, musl) and macOS arm64 and x64;
3. publishes a GitHub release with the binaries, their `.sha256` files and generated notes.

Releases are built from the default branch on GitHub, so push first. If a build fails after the tag is pushed, re-run the failed jobs of that workflow run.

## Contributing

Contributions are welcome. Open an [issue](https://github.com/pyrogenous/kilocore/issues) to discuss a change, or send a pull request. CI runs `cargo fmt --check`, `cargo clippy -- -D warnings` and `cargo test`.

## License

[MIT](LICENSE)
