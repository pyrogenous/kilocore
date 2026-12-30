# Getting started

## Download

Download the binary for your platform from the [download page](/download) and run it.

::: code-group

```sh [Linux]
curl -fLo kilocore https://github.com/pyrogenous/kilocore/releases/latest/download/kilocore-x86_64-unknown-linux-musl
chmod +x kilocore
./kilocore
```

```sh [macOS]
curl -fLo kilocore https://github.com/pyrogenous/kilocore/releases/latest/download/kilocore-aarch64-apple-darwin
chmod +x kilocore
./kilocore
```

```powershell [Windows]
Invoke-WebRequest -OutFile kilocore.exe https://github.com/pyrogenous/kilocore/releases/latest/download/kilocore-x86_64-pc-windows-msvc.exe
.\kilocore.exe
```

:::

| Platform | Asset |
|---|---|
| Linux x86_64 | `kilocore-x86_64-unknown-linux-musl` |
| Linux ARM64 | `kilocore-aarch64-unknown-linux-musl` |
| macOS Apple silicon | `kilocore-aarch64-apple-darwin` |
| macOS Intel | `kilocore-x86_64-apple-darwin` |
| Windows x64 | `kilocore-x86_64-pc-windows-msvc.exe` |

Each binary has a `.sha256` file next to it. Linux builds are static (musl) and run on any distribution.

## First start

On first start Kilocore writes a default `server.toml` in the current directory and listens on port `25565`:

```
INFO wrote default config to server.toml
INFO kilocore v0.1.1 listening on 0.0.0.0:25565 (online mode, icon: no) - ready in 1.4 ms
```

Add the server in Minecraft with your machine's address. Put a 64×64 `server-icon.png` next to `server.toml` to show an icon.

## Command line

```
kilocore [--config <path>]                  run the server (default config: server.toml)
kilocore update [--check] [--yes] [--pre]   update to the latest release
kilocore --version
```

Set `KILOCORE_LOG=debug` for more detailed logs.

## Build from source

You need Rust 1.88 or newer.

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
