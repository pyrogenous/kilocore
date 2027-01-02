---
description: Bring a Minecraft world to Kilocore with one command.
---

# Import a world

One command copies a world of Minecraft 1.18 or newer to your server:

```sh
kilocore import "C:\Users\You\AppData\Roaming\.minecraft\saves\My World"
```

It goes into the folder that [`folder`](./configuration#world) in `server.toml` names, which is `world` unless you changed it. Use `--config` to choose another settings file. Then start the server as usual.

Your original is only read, never changed. If there already is a world in the folder, the command stops; move that one away first.

## Where worlds are

| | Folder |
|---|---|
| Windows | `%APPDATA%\.minecraft\saves` |
| macOS | `~/Library/Application Support/minecraft/saves` |
| Linux | `~/.minecraft/saves` |
| A server | the folder named `world` next to the server |

Close the world in the game before you import it. Servers based on Bukkit, such as Paper, may keep the Nether and the End in folders of their own; those are not needed.

## What comes over

- All blocks, and what is in chests, furnaces and other containers
- Animals, monsters and villagers
- Players, with their place, items, ender chest, health and game mode
- The seed, the spawn point and the time of day

New land continues from the seed as Minecraft 26.3 makes it. If the world was made by an older version, there can be a visible edge where old land ends.

## What is different

- **Worlds from before 1.18** are stored in another way. Open them once in Minecraft 26.3, choose **Edit** and **Optimize World**, and import them after that.
- **The Nether and the End** are copied, but Kilocore only shows the Overworld.
- **Unusual land**, such as amplified worlds or superflat worlds with your own layers, keeps everything that exists. New land is the normal kind, or the usual flat one. Empty worlds stay empty.
- **Data packs** and **mods** have no effect. Blocks that Kilocore does not know become air.
- **Items from before 1.20.5** keep their kind, number, damage, enchantments, name, potion and, for shulker boxes, their contents. Other details are lost.
- **Signs from before 1.20** lose their text.

The command tells you which of the larger points concern your world. We checked it with three worlds from 26.2 and 26.3: in all of their 14,000 chunks, every block was the same as in the original.
