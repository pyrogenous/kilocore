---
description: Commands you can type into the Kilocore server window, from making operators to stopping the server.
---

# Server console

Type a command into the window where the server runs and press <kbd>Enter</kbd>. A `/` in front is fine, but not needed.

| Command | What it does |
|---|---|
| `op <player>` | Makes a player an operator, who may use [`/gamemode`](./chat#commands). They do not have to be online. |
| `deop <player>` | Takes that back. |
| `gamemode <mode> <player>` | Changes a player's game mode: `survival`, `creative`, `adventure` or `spectator`. |
| `say <message>` | Sends a message to everyone. |
| `list` | Shows who is online, with their entity number and game version. |
| `kick <player> [reason]` | Disconnects a player. They can join again. |
| `save` | [Saves the world](./world#saving) now. It also happens every few minutes and when the server stops. |
| `status` | Shows how long the server has been running, its memory, the chunks it keeps and how many players are online. `stats` does the same. |
| `help` | Shows the commands. |
| `stop` | Disconnects everyone, saves the world and stops the server. `exit` does the same, and so does <kbd>Ctrl</kbd>+<kbd>C</kbd>. |

It looks like this:

```
list
1 of 20 players online
Steve (entity 1, 26.2 / protocol 776)
op Steve
INFO Steve is now an operator
status
Up for 00:00:21, memory: 25.2 MiB, chunks: 291, players: 1 of 20
```

Messages and reasons can use the same [colors as the MOTD](./motd), such as `say &6Dinner is ready`.

::: tip Operators
Operators are saved with the world. Names in [`operators`](./configuration#world) in `server.toml` are operators again at every start, so remove them there too if you take it back.
:::

::: warning Offline mode
With `online_mode = false` anyone can join under any name, also under the name of an operator.
:::

## Without a window

Commands can also come from a file or another program. This server sends a message after a minute and stops ten seconds later:

```sh
(sleep 60; echo "say Closing soon"; sleep 10; echo stop) | ./kilocore
```

When there is nothing to read, as with [systemd](./hosting#keep-it-running-on-linux) or most containers, the server runs without a console.
