# MOTD and icon

## Formatting

The `motd` takes one or two lines and supports:

| Syntax | Effect |
|---|---|
| `&0`–`&9`, `&a`–`&f` | Classic colors |
| `&l` `&o` `&n` `&m` `&k` | Bold, italic, underline, strikethrough, obfuscated |
| `&r` | Reset formatting |
| `&#RRGGBB` | Hex color (1.16+) |
| `<gradient:#00c6ff:#0072ff>text</gradient>` | Color gradient with two or more stops |
| `&&` | A literal `&` |

Gradient stops can be `#RGB`, `#RRGGBB` or color names such as `gold` or `aqua`, and `&` codes still work inside a gradient:

```toml
motd = [
  "<gradient:#00c6ff:#0072ff>KC Powered Minecraft Server</gradient>",
  "&l<gradient:gold:yellow:gold>Bold shine</gradient> &7written in Rust",
]
```

Malformed tags are shown as plain text, and an unclosed gradient runs to the end of the line. The same formatting works in `[login] disconnect_message`.

For full control, `motd_json` takes a raw [JSON text component](https://minecraft.wiki/w/Text_component_format) and replaces `motd`:

```toml
motd_json = '{"text":"Hello","color":"gold","bold":true}'
```

## Server icon

Put a **64×64 PNG** next to `server.toml` as `server-icon.png`, or point `icon` at another path. The icon is checked and encoded once at startup. A file that is not a 64×64 PNG stops the server with an error naming it; a missing file just means no icon.

## Old clients

Clients older than 1.7 use the legacy ping. They get the MOTD as plain text, with formatting removed.
