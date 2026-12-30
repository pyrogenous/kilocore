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
> Kilocore is at the second milestone (**M2**). It answers the server list ping and logs players in (online-mode authentication, encryption, compression, configuration), then disconnects them with a configurable message: there is no world to join until M3.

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

On Windows, `build.ps1` wraps the common builds:

```powershell
.\build.ps1            # release build, prints path and size
.\build.ps1 -Check     # cargo fmt --check, clippy and tests first
.\build.ps1 -Dev       # debug build
.\build.ps1 -Package   # copy to dist/ as kilocore-<target>.exe with a .sha256
.\build.ps1 -Run -- --version   # build, then run with the arguments after --
```

If a server started from `target/release` is still running, the script builds to `target/build` instead of failing on the locked file.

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
max_players = 20
online_players = 0
player_sample = []            # names shown when hovering the player count
motd = ["KC Powered Minecraft Server"]
icon = "server-icon.png"      # 64x64 PNG, relative to server.toml; missing = no icon

[login]
online_mode = true            # verify accounts with Mojang; false = offline mode
compression_threshold = 256   # zlib-compress packets of at least this many bytes; -1 = off
timeout_ms = 30000            # login and configuration must finish within this
disconnect_message = "&aLogin complete! &7World loading arrives in a later version."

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

Clients from 1.20.5 (protocol 766) onward can log in; older ones get an "Outdated client" message. In online mode the server generates its RSA key on the first login (a few milliseconds), encrypts the connection with AES/CFB8 and checks the player with Mojang's session server, so only genuine accounts get in. Offline mode skips all of that and derives each player's UUID from their name, like vanilla. Either way, the client goes through the configuration phase and is then disconnected with `disconnect_message`, because world loading is M3.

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
| Startup to first status response | ~22 ms (median) |
| Memory (RSS) when idle | ~5.2 MiB |
| New connections, handshake + status + ping | ~3,500/s at 54% of one core |
| Pings on kept-alive connections | ~50,000/s |

Run the benchmarks yourself:

```powershell
.\bench.ps1          # full run: startup and 30 s load, PDF + JSON in bench/reports/
.\bench.ps1 startup  # startup time and memory
.\bench.ps1 load     # load test (--mode tcp|ping|persistent|compare)
.\bench.ps1 ping     # ping a running server once
```

The first run creates a Python virtual environment in `bench/.venv`. On hybrid CPUs the server is pinned to one performance core and the load generator to the other cores (`--server-cpus auto`), so results do not depend on where the OS schedules the process.

## Milestones

| # | Milestone | Scope | Status |
|---|---|---|---|
| M1 | Server list ping | TCP accept, handshake decode, status response and ping/pong, legacy 0xFE ping, MOTD with colors and gradients, 64x64 server icon, benchmark suite with PDF reports, self-update | ✅ Done |
| M2 | Login | Login start, online-mode authentication, encryption (AES/CFB8), compression, configuration phase | ✅ Done |
| M3 | World | Registry data, finish configuration, join game, chunk generation and sending, player movement, keep-alive | ⏳ Next |
| M4 | Many players | Player list, entity tracking, chat, broadcasts, scaling to many concurrent players at low CPU | 📋 Planned |
| M5 | Persistence | Saving and loading worlds and player data | 📋 Planned |

## Goals

- **Low memory:** an idle server in ~5–6 MiB of RAM, with no garbage collector.
- **Low CPU:** idle CPU near 0%, thousands of requests per second on a single core.
- **Fast startup:** accepting connections in under ~25 ms from a cold start.
- **Single binary:** one self-contained executable of a few MiB, no runtime to install.
- **Predictable latency:** no GC pauses; async I/O on Tokio.
- **Measured progress:** every milestone ships with benchmarks that verify the goals above.

## Releasing

Versions follow [semver](https://semver.org/) and live in `Cargo.toml`. To publish one:

```powershell
.\release.ps1              # pick patch, minor or major from a menu
.\release.ps1 -Bump minor  # or pass it directly
```

The script needs the [GitHub CLI](https://cli.github.com/), logged in with permission to run workflows. It starts the **Release** workflow, which can also be started from the Actions tab. The workflow:

1. bumps the version, runs the tests, commits `Release vX.Y.Z` and pushes the `vX.Y.Z` tag;
2. builds Windows x64, Linux x64 and arm64 (static, musl) and macOS arm64 and x64;
3. publishes a GitHub release with the binaries, their `.sha256` files and generated notes.

Releases are built from the default branch on GitHub, so push first. If a build fails after the tag is pushed, re-run the failed jobs of that workflow run.

## Contributing

Contributions are welcome. Open an [issue](https://github.com/pyrogenous/kilocore/issues) to discuss a change, or send a pull request. CI runs `cargo fmt --check`, `cargo clippy -- -D warnings` and `cargo test`.

## License

[MIT](LICENSE)
