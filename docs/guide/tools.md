---
description: The kilotools window and commands for building, measuring and maintaining Kilocore.
---

# Developer tools

`kilotools` collects the chores of working on Kilocore in one window. Run it from the `tools` folder of the [source code](./contributing#set-up):

```sh
cd tools
cargo run --release
```

![The kilotools window with the Build page open](/images/kilotools.webp)

Everything in the window is also a command, for terminals and scripts. Write it after `--`, for example `cargo run --release -- build`.

## Build

```sh
cargo run --release -- build                     # optimized build, prints where it is and its size
cargo run --release -- build --check             # formatting, lints and tests first
cargo run --release -- build --dev               # quick build for debugging
cargo run --release -- build --package           # copy to dist/ with a checksum file
cargo run --release -- build --run -- --version  # build, then run it with these arguments
```

On Windows you cannot replace a program while it runs. If a server from `target/release` is still open, the tool builds to `target/build` instead.

## Benchmark and ping

`bench` measures startup, memory, load and many players at once, and `ping` checks one running server. [Performance](./performance#try-it-yourself) explains both.

```sh
cargo run --release -- ping play.example.com 25565
```

## Protocol data

Each supported Minecraft version needs a table of message, block and item numbers. This command reads them from the game installed on your computer and writes them to `src/net/versions`. For the newest version it also writes `src/data/tables.rs`, which says what every block and item is like, and `src/world/generate/vanilla/overworld.bin`, the numbers that describe the land:

```sh
cargo run --release -- datagen 26.3
```

You need that version in your Minecraft Launcher, and Java 25. If Java is not on your path, add `--java <path>`.

A new version also needs an entry in `src/net/versions/mod.rs`. Changes to the format itself are not detected, so compare them by hand.

## Server icon

```sh
cargo run --release -- icon
```

Writes the placeholder icon, the blue K, to `server-icon.png`.
