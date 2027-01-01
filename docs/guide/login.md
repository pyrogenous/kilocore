---
description: Online and offline mode in Kilocore, how login works, and every message a player may see.
---

# Players and login

## Online mode: real accounts only

This is the default, and the right choice for almost everyone. When someone joins, the server asks Mojang whether they really own that account. Nobody can pretend to be you, and the connection is encrypted.

```toml
[login]
online_mode = true
```

## Offline mode: anyone, under any name

With `online_mode = false` the server believes whatever name a player gives. It is handy for testing on your own computer or on a private network, and needed behind a proxy that checks accounts itself.

::: danger Do not put an offline server on the internet
Anyone could join under any name, including yours. Only do it when a proxy in front of the server checks accounts and nobody can reach the server directly.
:::

In offline mode a player's ID is made from their name, the same way the official server does it.

## Messages players may see

| Message | What it means |
|---|---|
| Outdated client! Please use 1.20.5 or newer. | Their Minecraft is too old to log in. |
| This server needs Minecraft 26.1 or newer to join the world. | They logged in, but the world does not support their version. Players on a version newer than 26.3 see this too. You can change the text with `disconnect_message`. |
| Failed to verify username! | Mojang does not recognize the login. Restarting the game and launcher usually helps. |
| Authentication servers are down. Please try again later, sorry! | The server could not reach Mojang. If it keeps happening, see [Troubleshooting](./troubleshooting#accounts). |
| Invalid player name. | The name is longer than 16 characters or contains unusual ones. |
| This server sends the world's data from the vanilla data pack, which your client did not confirm. Please use an unmodified client. | A mod changed the game's built-in data. Try without mods. |
| The server is full! | `max_players` are already in the world. You can raise it in the [settings](./configuration#status). |
| You logged in from another location | The same account joined again. The new connection stays, the old one ends. |
| Your connection is too slow for this server | The player's game or connection could not keep up with what the server sent. |
| Illegal characters in chat | A chat message contained characters the game never sends. |
| Kicked for spamming | They kept sending messages [faster than allowed](./chat#limits). |
| Kicked by an operator | Someone used `kick` in the [server console](./console) without giving a reason. |
| Server closed | The server was stopped. |
| Timed out | The connection was lost, or the player's computer stopped answering. |
| Invalid move player packet received | The game sent an impossible position. |

## What happens when someone joins

You do not need this to run a server, but it is a nice story:

1. **Hello.** The game sends the player's name.
2. **A shared secret.** The server sends a public key. The game uses it to send back a secret only the two of them know. From here on everything is encrypted (AES-128/CFB8).
3. **Who are you?** The server asks Mojang whether this account just joined with that secret.
4. **Smaller messages.** Large messages are compressed from now on (zlib).
5. **Comparing notes.** Both sides agree on the game's data: blocks, biomes, dimensions.
6. **Welcome.** The world is sent, nearest chunks first, and the player appears.

Steps 2 and 3 are skipped in offline mode. The server creates its key when the first player logs in, not at startup, so an empty server never does the work.
