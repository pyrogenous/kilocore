---
description: A short tour of how Kilocore works inside, and why it uses so little memory and CPU.
---

# How it works

A tour for the curious. You do not need any of this to run a server.

## The life of a connection

Every connection starts with a handshake that says what the game wants: the server list, or to log in.

- **Server list.** The answer is prepared once at startup, icon included. Sending it is little more than copying bytes.
- **Login.** The player goes through [login](./login#what-happens-when-someone-joins) and then into the world. Each player gets a small task of their own, which sleeps until there is something to do.

By default all of this runs on a single thread, using [Tokio](https://tokio.rs/). Waiting costs nothing, so an empty server uses no CPU. Slow work, such as asking Mojang about an account, happens on the side and holds nobody up.

## One chunk for everyone

A chunk is a 16×16 column of the world. Usually a server keeps every chunk in memory for as long as someone is near.

Our flat world is the same everywhere, so Kilocore builds one chunk, compresses it once, and sends that same data to everyone. Only the coordinates change. The memory it takes does not grow with the view distance or the number of players.

This will change when worlds can be edited and saved. The goal of staying small will not.

## Several versions of the game

Every Minecraft release moves things around: message numbers, block numbers, small details in the format. Kilocore keeps a table for each version it supports, and one [tool](./tools#protocol-data) creates those tables from the game you have installed.

| Minecraft | Protocol |
|---|---|
| 26.1 | 775 |
| 26.2 | 776 |
| 26.3 | 777 |

## Careful by default

- Before login, messages are limited to 1 KiB, and slow connections are cut off.
- Impossible positions are rejected instead of trusted.
- Updates are only installed if their checksum matches.

## Find your way in the code

| Path | What is there |
|---|---|
| `src/main.rs` | Start-up and command line |
| `src/config.rs` | `server.toml` and its defaults |
| `src/server.rs` | Accepting connections and the server list |
| `src/status.rs`, `src/text.rs` | The prepared answer, colors and gradients |
| `src/login.rs` | Login and account checks |
| `src/play.rs` | Players in the world: movement and chunks |
| `src/net/` | The protocol: messages, encryption, compression |
| `src/net/versions/` | The generated tables for each game version |
| `src/update.rs` | The updater |
| `tools/` | The [developer tools](./tools) |
