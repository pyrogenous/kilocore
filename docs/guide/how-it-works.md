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

## Land that is made when needed

A chunk is a 16×16 column of the world. Usually a server keeps every chunk in memory for as long as someone is near. Kilocore keeps as little as it can:

- **Untouched land is not kept for long.** The same seed always gives the same chunk, so it can be made again. Up to 16 MiB of blocks and finished, compressed messages stay in memory, and every player gets that same data. However many players wait for a chunk, it is made once.
- **Changed chunks remember what changed.** A chunk is a stack of 24 sections, and only a section where someone built gets its own copy. Once it is saved, it can leave the memory too.
- **Few kinds of blocks, few bits.** A section lists the kinds of blocks in it and stores each block as a short number, often 4 bits. A section of only air or stone stores nothing more than that.
- **Sent once while you stay near.** A player keeps the chunks up to 2 outside of their view, and still hears about changes there. Someone who walks around their house gets no chunk twice.
- **A flat world is one chunk.** It is the same everywhere, so it is compressed once and only the coordinates change.

## The land of a seed

To get the same world as the official game, every calculation has to give the same result, to the last digit.

1. **Shape.** Functions of the place say how solid the ground is. They are worked out every 4 to 8 blocks and filled in between.
2. **Water, surface and caves.** Underground lakes, then grass, sand or snow by biome, then tunnels and canyons.
3. **What grows.** Ores, lakes, trees and plants, each at places drawn from the seed. They reach into neighboring chunks, so a chunk is finished when its eight neighbors have grown too.
4. **Structures.** Where a village or a ship stands follows from the seed alone. A village is put together piece by piece, like a puzzle, and each chunk builds only the part that is in it. The buildings are read from [the game's own file](./structures#where-they-come-from) and forgotten again when nobody is near.

The numbers that describe all this, such as how common a tree is, come from the official game's data files. They are packed into 79 KiB of the program and unpacked when the first player joins. The code is our own.

A chunk takes about 10 thousandths of a second. It is made on other threads, at most eight and never more than half of what the computer has, and what neighbors need from each other is remembered for some seconds. The game itself never waits for it, and everyone can go on walking, building and chatting meanwhile.

## The rules of the game

One task runs the game, 20 times a second: digging, crafting, items, hunger, fighting and mobs. Players' own tasks only pass on what they want to do, so there is no fighting over who may change a block first. Items lying still cost next to nothing, and with no players the whole game sleeps.

What every block and item is like comes from tables that are part of the program: how hard it is, what it drops, its shape. They are made in advance from the official game's data and are ready to use, so nothing is read or converted at start-up. Tables and rules together made the program about a tenth larger.

Mobs exist only near players. Where nobody is, they wait in the world's files, as the official game does it too. And what is [switched off](./features) is never set up in the first place.

## Many players, few messages

When someone walks, everyone nearby has to know. With 100 people in one place that is 100 × 99 updates each time, so this is where a server gets slow if it is careless. Kilocore keeps it cheap in four ways:

- **One place keeps track.** A single task knows who is online and who sees whom. The players' own tasks only leave their latest position for it, so nobody waits for anybody else.
- **Ten times a second.** That is how often it looks at who moved, and it sends only the difference. The game fills in the steps between.
- **Written once.** A chat line or a movement is put into bytes once for each game version, and everyone gets that same piece of memory.
- **No endless queues.** At most 512 KiB may wait for one player. Someone whose connection cannot keep up is disconnected, and the others never notice.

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
- Blocks out of reach, blocks broken too fast and items out of nowhere are refused, and the player is shown what is really there.
- Chat has limits on length, characters and speed.
- Updates are only installed if their checksum matches.

## Find your way in the code

| Path | What is there |
|---|---|
| `src/main.rs` | Start-up and command line |
| `src/config.rs` | `server.toml` and its defaults |
| `src/console.rs` | Commands typed into the server |
| `src/server.rs` | Accepting connections and the server list |
| `src/status.rs`, `src/text.rs` | The prepared answer, colors and gradients |
| `src/login.rs` | Login and account checks |
| `src/play.rs` | One player in the world: movement, chunks, chat limits and commands |
| `src/players.rs` | All players together: who is online, who sees whom, and the queues |
| `src/mechanics/` | The rules: breaking, placing, crafting, containers, fighting, mobs, health and hunger |
| `src/world/` | Chunks, light and the flat world |
| `src/world/generate/vanilla/` | The land of a seed, and its structures |
| `src/import.rs` | `kilocore import` |
| `src/save/` | Worlds and players on disk |
| `src/entities/`, `src/inventory.rs` | Items, arrows and mobs, and what players carry |
| `src/data/` | The generated tables of blocks and items |
| `src/net/` | The protocol: messages, encryption, compression |
| `src/net/versions/` | The generated tables for each game version |
| `src/update.rs` | The updater |
| `tools/` | The [developer tools](./tools) |
