---
description: Chat, the player list and the commands players can use on a Kilocore server.
---

# Chat and commands

Everyone who joins can see the others, talk to them and look up who is there. There is nothing to set up.

![Six other players standing in a field, with a conversation in the chat](/images/players.webp)

## Chat

Press <kbd>T</kbd>, write, and press <kbd>Enter</kbd>. Everyone on the server reads it, no matter how far away they are. The chat also says when someone joins or leaves.

Every message is written to the [server's log](./hosting#read-the-log) too, so tell your players if that matters to them.

## Who is online

Hold <kbd>Tab</kbd> to see everyone's name and how good their connection is.

![The player list with seven names and their connection bars](/images/player-list.webp)

## Commands

| Command | What it does |
|---|---|
| `/help` | Shows the commands. |
| `/list` | Shows how many players are online, and their names. |
| `/ping` | Shows the delay between you and the server. |
| `/gamemode <mode> [player]` | Changes your game mode, or that of another player. Only for operators. |

Operators are the players listed under [`operators`](./configuration#world) in the settings. To make someone an operator right away, or to kick a player, use the [server console](./console).

::: warning Offline mode
With `online_mode = false` nobody's name is checked, so anyone can join as one of your operators. Leave the list empty on such a server unless a proxy checks the players.
:::

## Limits

They keep one person from drowning out the rest, and cannot be changed for now:

- A message can have up to 256 characters.
- You can send 10 messages or commands in a row, then one per second. Faster ones are not sent, and whoever keeps going is kicked.

## Chat is not signed

The official server can sign messages, so that players can report them to Mojang. Kilocore sends chat without signatures: messages cannot be reported, and you are the one who looks after your players.
