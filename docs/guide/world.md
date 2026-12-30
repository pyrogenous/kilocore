---
description: What the Kilocore world looks like today, and the settings for game mode and view distance.
---

# The world

For now there is one world, and it is flat: a layer of grass on two layers of dirt, on bedrock. It goes on as far as you care to walk.

![A flat field of grass under a blue sky](/images/in-world.webp)

## What you can do in it

You can walk, run, jump, and fly in creative mode. The world loads around you as you move.

You are not alone in it: you see the other players and can [chat](./chat) with them. You see someone when they are within your server's view distance.

The rest is still ahead of us:

- The server ignores blocks you break or place, so you cannot build.
- You see others walk, turn and fly, but not yet crouch, swing their arm or hold something. You cannot hit them either.
- There are no mobs, no items to collect and no day-to-day survival.
- Nothing is remembered. You always start at the center of the world.

## Game mode

```toml
[world]
game_mode = "creative"
```

Everyone joins in this mode: `survival`, `creative`, `adventure` or `spectator`. Creative and spectator let you fly, which makes looking around more fun.

## View distance

```toml
[world]
view_distance = 6
```

This is how many chunks (areas of 16×16 blocks) the server sends in each direction, from 2 to 32. At 6, a player gets 13×13 = 169 chunks on joining. At 12 it is 625.

A larger distance does not cost the server more memory. Every chunk of the flat world is the same, so it is prepared once and shared by everyone. It does send more data to each player, so go easy on it if your upload is slow.
