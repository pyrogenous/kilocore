---
description: What Kilocore can do, what we are working on and what comes after.
---

# Milestones

We build Kilocore in big steps, and each one has to stay fast and small before we move on. Six are done.

## M1: Showing up in the server list <Badge type="tip" text="Done" />

Your server appears in Minecraft's multiplayer list with its message, icon, player count and ping. Even games from before 1.7 can see it. This step also brought the benchmarks and the built-in updater.

## M2: Logging in <Badge type="tip" text="Done" />

Players are checked with Mojang, the connection is encrypted and large messages are compressed.

## M3: Walking around a world <Badge type="tip" text="Done" />

Players on 26.1 to 26.3 join a flat world, and it loads around them as they move.

## M4: Playing together <Badge type="tip" text="Done" />

Players see each other and [chat](./chat), and the player list tells the truth. With 200 people in one spot the server used about 19 MiB of memory and 15% of one core: see [Performance](./performance#many-players).

## M5: A world to build in <Badge type="tip" text="Done" />

[Generated terrain](./world), breaking and placing blocks, items and the inventory, health, hunger and `/gamemode`. This is also the groundwork for everything below: one place for the rules of the game, and compact tables of every block and item.

## M6: Saving your progress <Badge type="tip" text="Done" />

Worlds and players are [still there](./world#saving) when you come back, in the format of the official game. And a seed now gives the [same land as in Minecraft 26.3](./world#how-close-it-is-to-the-official-game): terrain, biomes, caves, ores, trees and plants.

## M7: Something to do <Badge type="info" text="Being measured" />

[Villages and other structures](./structures), crafting, chests and furnaces, fighting, animals and monsters, day and night. Every part has a [switch](./features), and worlds of the official game can be [imported](./import).

## After that

The rest of the game, piece by piece: the missing structures, experience and enchanting, flowing water and falling sand, growing crops, redstone, the Nether and the End.

There are no dates on purpose: a step is finished when it works and the measurements are good. To speed things up, [lend a hand](./contributing).
