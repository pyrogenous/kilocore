---
description: Kilocore is a Minecraft Java Edition server written from scratch in Rust. What it does today, what is missing and who it is for.
---

# What is Kilocore?

Kilocore is a server for Minecraft: Java Edition, written from scratch in Rust. It contains none of Mojang's server code. It speaks the same language as the game over the network, and rebuilds everything behind that one step at a time.

The idea is simple: a Minecraft server should not need gigabytes of memory to sit there waiting for players.

- **It is small.** An empty server uses about 6 MiB of memory, and the program is a single file of about 5 MiB.
- **It starts right away.** It answers its first player about 14 milliseconds after you launch it.
- **It rests when you do.** With nobody connected, CPU use is close to zero.
- **There is nothing to install.** No Java, no libraries. Download one file and run it.

![Standing in a Kilocore world in Minecraft 26.2](/images/terrain.webp)

## What works today

- Your server shows up in the multiplayer list, with a colorful message and an icon.
- Players log in with their real Minecraft account, over an encrypted connection.
- They join the [same world](./world) that Minecraft 26.3 makes from your seed, with villages and most other [structures](./structures), or a flat one.
- They can break and place blocks, craft, smelt, fill chests, eat, fight monsters and each other, breed animals, and come back to life.
- You can [import a world](./import) of the official game.
- Every part can be [switched off](./features), so a lobby does not pay for what it does not need.
- They see each other and what everyone builds, and all of it is [saved](./world#saving).
- They can [chat](./chat), and the player list shows who is online.
- The server tells you when a new version is out, and can update itself.

## What is missing

Kilocore is young, and it is better you hear this now than after inviting your friends:

- **Only the overworld,** and some [structures](./structures#which-ones) are not there yet, such as mineshafts and strongholds.
- **It is not full survival.** There is no experience, enchanting, brewing or trading, and you cannot sleep.
- **Much of the world stands still.** Water does not flow, sand does not fall, crops do not grow and redstone does nothing.
- There are no plugins, and no bans or whitelist. Administrators have `/gamemode` and a small [console](./console).

The [milestones](./milestones) show what comes next.

## Is it for me?

**Try it now** if you are curious, want to help, or like seeing how little a server can use.

**Wait a little** if you want to play survival to the end with friends. Use the official server or [Paper](https://papermc.io/) today and come back later. The [comparison on our home page](https://kilomc.org/) shows how the options differ.

## Which Minecraft versions work?

| Your Minecraft version | What happens |
|---|---|
| 26.1 to 26.3 | You can join and play together, even with friends on another of these versions. |
| 1.20.5 to 1.21.11 | You can log in, then the server says goodbye with a message. |
| Older than 1.20.5 | You see the server in the list, but cannot log in. |
| Newer than 26.3 | You see the server in the list, but cannot join until we add that version. |

Ready? [Set up your server](./getting-started). It takes about a minute.
