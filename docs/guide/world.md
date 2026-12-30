---
description: The generated and the flat world, building, survival, game modes and view distance on a Kilocore server.
---

# The world

A new server makes a natural world: plains, forests, deserts, snow, mountains, rivers and seas, with caves and ores underneath. It goes on as far as you care to walk.

![A forest and a beach across the water](/images/terrain.webp)

::: warning Nothing is saved yet
What players build, and what they carry, is gone when the server stops. The land itself comes back the same, because it is made from the seed. Saving is [what comes next](./milestones).
:::

## Which world

```toml
[world]
generator = "noise"
seed = 1234
```

| `generator` | What you get |
|---|---|
| `"noise"` | Natural terrain. The same `seed` always makes the same world. |
| `"flat"` | Grass on two layers of dirt, on bedrock. |

The server writes a random seed into a new `server.toml`. Seeds do not give the same land as in the official game: the shapes come from our own, much smaller generator. There are no villages or other structures, and only the overworld.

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

Everyone joins in this mode: `survival`, `creative`, `adventure` or `spectator`. Players listed in `operators` can change it while they play, for themselves or for others, with [`/gamemode`](./chat#commands).

## View distance

```toml
[world]
view_distance = 6
```

This is how many chunks (areas of 16×16 blocks) the server sends in each direction, from 2 to 32. At 6, a player gets 13×13 = 169 chunks on joining. At 12 it is 625.

A larger distance costs little memory: the server remembers up to 16 MiB of land that nobody changed, and makes the rest again when it is needed. It does send more data to each player, so go easy on it if your upload is slow.
