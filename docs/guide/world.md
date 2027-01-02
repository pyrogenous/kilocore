---
description: The world of a seed, saving, building, survival, game modes and view distance on a Kilocore server.
---

# The world

A new server makes the world that Minecraft 26.3 makes: the same seed gives the same mountains, rivers, caves, ores and biomes. It goes on as far as you care to walk, and it is saved.

![A forest and a beach across the water](/images/terrain.webp)

## Which world

```toml
[world]
generator = "noise"
seed = 1234
```

| `generator` | What you get |
|---|---|
| `"noise"` | Natural terrain, as in Minecraft 26.3 with the same `seed`. |
| `"flat"` | Grass on two layers of dirt, on bedrock. |

The server writes a random seed into a new `server.toml`. To use the seed of a world you know, copy the number, or write a text in quotes: both work as in the game.

These settings count when a world is made. After that, the world keeps its own seed and terrain.

### How close it is to the official game

We compared 163 chunks from all over three worlds with those of the official game, block by block.

- **The ground is the same in all of them:** the shape of the land, water, lava, caves, and what the surface is made of.
- **Trees, plants, ores and everything else that grows from a chunk** are the same in 161. In the other two, a biome border is off by one small cell, because the official game itself decides such ties by what it looked at before.
- **Where two chunks meet, small things can differ,** such as a tree that got no space because of another one. The official game makes neighboring chunks in the order players get near them, so there too the same seed gives small differences from one time to the next. We found about as many between two runs of the official game as between the game and Kilocore.
- **Players start at the same place,** in all seven worlds we tried. It can be a few blocks higher or lower when a tree stands there in only one of the two.

**What is missing:** villages, temples, mineshafts, strongholds and all other structures, and also fossils and desert wells. There is only the overworld. Players on 26.1 and 26.2 see the world of 26.3; blocks their version does not know look like similar ones.

## Saving

The world is in the folder `world` next to `server.toml`. The server saves it every 5 minutes, when it stops, and when you type `save` in the [console](./console).

```toml
[world]
folder = "world"
save_interval_minutes = 5
```

Saved are the blocks, items on the ground, operators, and every player with their place, items, health, hunger and game mode. If the computer loses power, what happened since the last time is lost, but the world stays intact.

To save space, the folder only has the chunks that someone changed. The rest is made again from the seed.

### Worlds of the official game

The folder has the format of Minecraft 26.3, in both directions:

- **To Kilocore:** copy the world into the folder before you start the server. It must be a normal or superflat world that was last opened in 26.3. Open an older one there first.
- **From Kilocore:** the folder opens in the game like any other world. The game adds structures in places that were never saved.

::: warning Keep a copy
Kilocore does not know everything that the game does. Chests keep their contents in the file as long as nobody breaks them, but enchantments, names and other details of the items players carry are lost when the server saves them. Mobs stay in the file and are not shown.
:::

Only one server can use a world at a time. A second one says so and stops.

## Building

- You break blocks at the same speed as in the official game, with the right tool or the wrong one, and they drop the same items.
- Stairs, slabs, doors, beds, fences, walls, signs, torches and most other blocks face the way you expect and join their neighbors. Doors, trapdoors and fence gates made to be opened by hand open.
- Plants, torches and doors break when the block that holds them goes.

![A block of dirt in the hand, next to a freshly dug hole](/images/digging.webp)

Everyone who is near sees it at once. Some things do not move yet: water and lava do not flow, sand does not fall, crops do not grow and redstone does nothing. Chests, furnaces and crafting tables can be placed, but not opened.

## Survival

- You have health and hunger. You heal when you are well fed, sprinting makes you hungry, and an empty stomach hurts.
- Falling, drowning, lava, cactus and the void can kill you. You drop what you carried and come back at the spawn point.
- You can pick up, throw, sort and wear items, and eat. What someone holds or wears is seen by the others.

Still missing: crafting, mobs, fighting, experience, effects, armor that protects, and day and night. An item keeps its damage but no enchantment, name or other detail.

## Game mode

```toml
[world]
game_mode = "creative"
operators = ["YourName"]
```

Everyone joins in this mode: `survival`, `creative`, `adventure` or `spectator`. After that, players keep the mode they had when they left. Players listed in `operators` can change it while they play, for themselves or for others, with [`/gamemode`](./chat#commands).

## View distance

```toml
[world]
view_distance = 6
```

This is how many chunks (areas of 16×16 blocks) the server sends in each direction, from 2 to 32. At 6, a player gets 13×13 = 169 chunks on joining. At 12 it is 625.

Chunks up to 2 further away stay with the player after they walk on, so going back and forth does not send them again.

A larger distance costs little memory: the server remembers up to 16 MiB of land that nobody changed, and makes the rest again when it is needed. But new land takes work, about 10 thousandths of a second for each chunk, and sending it takes upload, so go easy on it if your computer or connection is slow.
