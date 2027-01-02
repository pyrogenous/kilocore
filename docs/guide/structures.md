---
description: Villages, shipwrecks and other structures on a Kilocore server, where they come from and which ones are still missing.
---

# Structures

New land has the structures of Minecraft 26.3, in the places where the same seed puts them in the game.

## Where they come from

The buildings are part of Minecraft and belong to Mojang, so Kilocore does not contain them. It reads them from the game's own file, the first time it needs them:

1. from `cache/structures-26.3.zip`, in the folder where the server runs, if it is already there;
2. otherwise from Minecraft 26.3, if that is installed on the same computer;
3. otherwise from Mojang's servers, where it downloads the game's file once and checks it.

It keeps only what it needs in that `cache` file. If none of this works, the log says so and the server runs on without structures. To set up a server without internet access, copy the `cache` folder from another one.

## Which ones

| There | Not yet |
|---|---|
| Villages | Mineshafts |
| Pillager outposts | Strongholds |
| Ancient cities | Desert and jungle temples |
| Trial chambers | Swamp huts |
| Trail ruins | Ocean monuments |
| Abandoned camps | Woodland mansions |
| Shipwrecks and ocean ruins | Fossils and desert wells |
| Igloos, ruined portals, buried treasure | Everything in the Nether and the End |

We compared the structures around the start of one world with the ones the game's own code plans there: 73 structures of 9 kinds. All are in the same places and made of the same pieces. Shipwrecks and ocean ruins can lie a little higher or lower. There was no igloo and no outpost in that area, so those two are not compared yet.

Chests have the game's loot, and villagers, golems and animals live where they should. Still missing:

- Mob spawners, trial spawners and vaults do nothing.
- Pillagers do not appear at outposts, nor guards in other structures.
- Suspicious sand and gravel hide nothing, and loot has no treasure maps.
- Ruined portals have no netherrack around them.

## Without them

```toml
[features]
structures = false
```

This counts for land that is made from then on. What someone changed is saved and stays. Nothing is read or downloaded while structures are off. See [Features](./features) for the other switches.
