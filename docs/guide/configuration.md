---
description: Every setting in Kilocore's server.toml, with its default value and what it does.
---

# Configuration

Everything you can change is in `server.toml`, which the server writes on its first start. Edit it with any text editor, then restart the server: changes are only read at startup.

To keep several setups side by side, give each its own file:

```sh
kilocore --config creative.toml
```

::: tip Made a mess of it?
Rename or delete `server.toml` and start the server. You get a fresh one with the defaults.
:::

## The ones most people change

```toml
[status]
motd = ["Welcome!"]     # the message in the server list
max_players = 20        # how many can play at once

[world]
game_mode = "creative"  # survival, creative, adventure or spectator
view_distance = 6       # how far players can see, in chunks
```

## `[network]` {#network}

How the server listens for players.

| Setting | Default | What it does |
|---|---|---|
| `bind` | `"0.0.0.0:25565"` | The address and port to listen on. `0.0.0.0` accepts players from anywhere; `127.0.0.1` only from this computer. |
| `max_connections` | `1024` | The real limit on simultaneous connections, server list checks included. Anything above it is dropped. |
| `handshake_timeout_ms` | `5000` | How long a new connection may take to say what it wants, in milliseconds. |
| `worker_threads` | `1` | `1` uses a single thread, which costs the least. `0` uses one per CPU core. |

## `[status]` {#status}

What people see in the server list before they join.

| Setting | Default | What it does |
|---|---|---|
| `motd` | `["KC Powered Minecraft Server"]` | One or two lines of text. See [MOTD and icon](./motd). |
| `motd_json` | not set | A raw JSON text component that replaces `motd`. |
| `icon` | `"server-icon.png"` | A 64×64 PNG, looked up next to `server.toml`. |
| `max_players` | `20` | How many players can be in the world at once. The next one reads "The server is full!". The list shows this number next to how many are really online. |
| `player_sample` | `[]` | Names shown when you hover over the player count. |
| `version_name` | `"kilocore 0.1"` | Shown when a player's version does not match. |
| `protocol` | `-1` | The version the server claims to be. `-1` tells every player that theirs is fine. |

::: info Coming from 0.2 or older?
`max_players` used to be only a number and now is a real limit, so check that yours is high enough. `online_players` is no longer used, because the list shows the real count. You can delete that line; the server ignores it.

The world used to be flat. A settings file without `generator` now gives you natural terrain; add `generator = "flat"` under `[world]` to keep the old one.
:::

## `[login]` {#login}

Who gets in. [Players and login](./login) explains the choices.

| Setting | Default | What it does |
|---|---|---|
| `online_mode` | `true` | Check every account with Mojang. `false` lets anyone in under any name. |
| `compression_threshold` | `256` | Compress messages of at least this many bytes. `-1` turns compression off. |
| `timeout_ms` | `30000` | How long logging in may take, in milliseconds. |
| `disconnect_message` | `"&eThis server needs Minecraft 26.1 or newer to join the world."` | Shown to players whose version can log in but not join. Takes the same colors as the MOTD. |
| `session_server` | `"https://sessionserver.mojang.com"` | Where accounts are checked. Only useful for proxies and testing. |

## `[world]` {#world}

What players find when they join. See [The world](./world).

| Setting | Default | What it does |
|---|---|---|
| `generator` | `"noise"` | `noise` for the terrain of Minecraft 26.3, `flat` for a flat world. Counts when a world is made; an existing one keeps its own. |
| `seed` | random | A whole number, or a text in quotes, as in the game. Counts when a world is made. A new file gets a random one; without this line it is 0. |
| `folder` | `"world"` | Where the [world is saved](./world#saving), next to `server.toml`. |
| `save_interval_minutes` | `5` | How often the world is saved while the server runs, from 1 to 1440 minutes. It is always saved when the server stops. |
| `game_mode` | `"creative"` | For players who join for the first time: `survival`, `creative`, `adventure` or `spectator`. Others keep the mode they had. |
| `operators` | `[]` | Names of the players who may use [`/gamemode`](./chat#commands). [`op`](./console) adds more while the server runs. |
| `view_distance` | `6` | How many chunks players see in each direction, from 2 to 32. |
| `keep_alive_interval_ms` | `10000` | How often the server checks that a player is still there. |
| `keep_alive_timeout_ms` | `30000` | A player who does not answer within this time is disconnected. |

## `[features]` {#features}

What the server does. [Features](./features) explains every switch.

| Setting | Default | What it does |
|---|---|---|
| `preset` | `"vanilla"` | `vanilla` switches everything on, `lobby` everything off but chat. |
| `building`, `item_drops`, `hunger`, `damage`, `pvp`, `crafting`, `containers`, `animals`, `monsters`, `day_night`, `structures`, `caves`, `ores`, `plants`, `chat` | from the preset | `true` or `false` for one part. Goes over the preset. |

## `[update]` {#update}

How the server looks for new versions. See [Updates](./updates).

| Setting | Default | What it does |
|---|---|---|
| `check` | `true` | Look for a newer release on GitHub. |
| `check_interval_hours` | `24` | How often to look. `0` means only at startup. |
| `prereleases` | `false` | Also mention test versions. |

## When the file has a mistake

The server refuses to start and points at the problem:

```
ERROR config server.toml: TOML parse error at line 57, column 13
   |
57 | game_mode = "god"
   |             ^^^^^
unknown variant `god`, expected one of `survival`, `creative`, `adventure`, `spectator`
```

Misspelled settings are reported the same way, so a typo is never silently ignored. You can leave out the whole `[world]`, `[features]` or `[update]` section, or any setting in them, to use the defaults. In the other sections, keep every setting the server wrote.
