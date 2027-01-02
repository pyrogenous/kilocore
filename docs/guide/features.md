---
description: Switch parts of Kilocore on and off, from a full survival server to a small lobby.
---

# Features

Everything the server does can be switched off. A survival server wants all of it. A lobby needs hardly anything, and what is off loads nothing and costs no memory.

```toml
[features]
preset = "vanilla"
```

| `preset` | What you get |
|---|---|
| `"vanilla"` | Everything Kilocore can do. This is the default. |
| `"lobby"` | Only walking around and chat. Nobody can build, get hurt or starve. |

Single switches go over the preset. This is a lobby where players may fight:

```toml
[features]
preset = "lobby"
damage = true
pvp = true
```

And this is survival without monsters:

```toml
[features]
preset = "vanilla"
monsters = false
```

Restart the server after a change.

## The switches

| Switch | What it does |
|---|---|
| `building` | Breaking and placing blocks, doors and other things that react to a click. |
| `item_drops` | Items on the ground, from broken blocks, mobs and players. |
| `hunger` | Getting hungry, eating, and healing on a full stomach. Without it, health comes back slowly by itself. |
| `damage` | Damage from falling, drowning, lava, fire and cactuses. |
| `pvp` | Players can hurt each other. |
| `crafting` | Crafting, in the inventory and at tables, and smithing tables. |
| `containers` | Chests, barrels, hoppers, furnaces and everything else that holds items. |
| `animals` | Animals and villagers. |
| `monsters` | Zombies, skeletons, creepers and the like, and damage from them. |
| `day_night` | The sun moves. Without it, it is always noon. |
| `structures` | [Villages and other structures](./structures), in new land. |
| `caves` | Caves and ravines, in new land. |
| `ores` | Ores and other stone in the ground, in new land. |
| `plants` | Trees, flowers and grass, in new land. |
| `chat` | Chat messages between players. Commands always work. |

The four for new land change nothing that is already saved. But land that nobody changed is not saved: it is made again from the seed, with the switches as they are then. Decide on them before people move in.

Switching something off does not delete it. Animals and the contents of chests stay in the world's files and are back when you switch it on again.

## What it saves

With 50 players walking around in new land, in a short test on our computer:

| | Memory, at most | CPU, of one core |
|---|---|---|
| `vanilla` | 61 MiB | 14% |
| `lobby` | 34 MiB | 9% |

An empty server needs between 6 and 7 MiB either way. A lobby on a flat world needs the least: set `generator = "flat"` under [`[world]`](./configuration#world).
