---
description: Everything that has been built in Kilocore since the first commit, in order.
---

# The story so far

Everything we have built since the start, in the order it happened. For the exact changes in each version, see the [releases on GitHub](https://github.com/pyrogenous/kilocore/releases).

## First light: the server list

Kilocore started as a small network program with one goal: appear in Minecraft's multiplayer list and answer as fast as possible. That gave us:

- a server list entry with ping, player count and version
- a message with [colors, exact shades and gradients](./motd), and a 64×64 icon
- an answer for games from before 1.7, which use an older way of asking
- a settings file that the server writes for you
- [benchmarks](./performance) from day one, so "light" is a number and not a promise

## v0.1.1: updates and downloads

The first public version, on 29 December 2026.

- `kilocore update` installs new versions after checking that the download is intact
- the server tells you in the log when there is something new
- ready-made files for Windows, Linux and macOS, on Intel, AMD and ARM
- every change is tested automatically on Windows and Linux

## v0.2.0: logging in and a world to walk in

Released on 30 December 2026.

- the MIT license, so anyone can use, change and share Kilocore
- [login with real Minecraft accounts](./login), encryption and compression
- offline mode for testing and proxies
- [a flat world](./world) for Minecraft 26.1, 26.2 and 26.3, loading around you as you move
- game mode and view distance settings
- clear messages for players whose version is too old or not supported yet
- the [developer tools](./tools): building, benchmarks and protocol data in one window

## Playing together

Finished on 30 December 2026, for the release after v0.2.0.

- players see each other walk, turn and fly, on any mix of 26.1, 26.2 and 26.3
- [chat and the first commands](./chat): `/help`, `/list` and `/ping`
- a player list, and a player count in the server list, that show who is really there
- `max_players` is now a real limit
- players whose connection cannot keep up are disconnected, so they cannot slow down the rest
- a [benchmark with simulated players](./performance#many-players) who move and chat

## A world to build in

Finished on 30 December 2026, for the release after v0.2.0.

- [natural terrain](./world) from a seed, with biomes, caves, ores and trees; the flat world is still there as a setting
- breaking and placing blocks, with the speed, drops and shapes of the official game
- items on the ground, the inventory, and what others hold and wear
- health, hunger, eating, falling, drowning, dying and coming back
- `/gamemode` for [operators](./world#game-mode)
- a [server console](./console): make operators, kick players, send messages and stop the server by typing in its window

## Saving your progress

Finished on 1 January 2027, for the release after v0.3.0.

- [worlds and players are saved](./world#saving), in the folder format of Minecraft 26.3, so a world can move between the official game and Kilocore
- the [same land as in Minecraft 26.3](./world#how-close-it-is-to-the-official-game) for the same seed: 65 biomes, mountains, rivers, caves, ores, trees and plants, but no structures yet
- a `save` command, and operators that stay operators
- [benchmark reports](https://kilomc.org/benchmarks/) on the website for every big step

## A home on the web

- [kilomc.org](https://kilomc.org/) shows what Kilocore is, how fast it starts and how it compares to other servers
- [downloads](https://kilomc.org/get/) that pick the right file for your computer
- [a page to support the project](https://kilomc.org/contribute), and this guide

## Next

Structures such as villages, and crafting. Follow along in the [milestones](./milestones).
