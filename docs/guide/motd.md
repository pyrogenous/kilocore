---
description: Colors, gradients and icons for your Kilocore server in the Minecraft server list.
---

# MOTD and icon

The MOTD ("message of the day") is the text under your server's name in the multiplayer list. Together with the icon, it is the first thing players see.

![A server with a pink gradient message and an icon](/images/server-list.webp)

This is what made that message:

```toml
[status]
motd = [
  "<gradient:#ec4899:#d946ef>&lWelcome to my server</gradient>",
  "&7Written in Rust, &ffree to join",
]
```

You get one or two lines. Each line is a piece of text in quotes.

## Colors and styles

Put a code in front of the text it should change. `&6Hello` is a golden Hello.

| Code | Color | Code | Color |
|---|---|---|---|
| `&0` | Black | `&8` | Dark gray |
| `&1` | Dark blue | `&9` | Blue |
| `&2` | Dark green | `&a` | Green |
| `&3` | Dark aqua | `&b` | Aqua |
| `&4` | Dark red | `&c` | Red |
| `&5` | Dark purple | `&d` | Light purple |
| `&6` | Gold | `&e` | Yellow |
| `&7` | Gray | `&f` | White |

| Code | Style |
|---|---|
| `&l` | Bold |
| `&o` | Italic |
| `&n` | Underlined |
| `&m` | Struck through |
| `&k` | Scrambled letters |
| `&r` | Back to normal |

Need an exact color? Write it as `&#RRGGBB`, for example `&#ec4899`. To show a real `&`, type it twice: `&&`.

## Gradients

A gradient fades from one color to the next, over as many colors as you like:

```toml
motd = [
  "<gradient:#00c6ff:#0072ff>From light to dark blue</gradient>",
  "&l<gradient:gold:yellow:gold>Bold and shiny</gradient> &7and plain again",
]
```

Colors can be `#RGB`, `#RRGGBB` or names such as `gold` and `aqua`. If you forget to close a gradient, it runs to the end of the line. If a tag is misspelled, you see it as plain text.

Exact colors and gradients need Minecraft 1.16 or newer.

## The icon

Save a **64×64 PNG** as `server-icon.png` next to `server.toml` and restart the server. To use another file, change `icon` in the settings.

No icon? No problem, the server starts without one. But if the file is there and is not a 64×64 PNG, the server stops and tells you which file is wrong.

## Full control with JSON

If you already have a [JSON text component](https://minecraft.wiki/w/Text_component_format), for example from a generator, use it instead of `motd`:

```toml
motd_json = '{"text":"Hello","color":"gold","bold":true}'
```

Very old versions of the game, before 1.7, show the message as plain text.
