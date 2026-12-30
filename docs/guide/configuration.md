# Configuration

All settings live in `server.toml`, written with defaults on first start. Pass another file with `--config <path>`. Missing sections and keys fall back to their defaults, so configs from older versions keep working.

## `[network]`

| Key | Default | Meaning |
|---|---|---|
| `bind` | `"0.0.0.0:25565"` | Address and port to listen on. |
| `max_connections` | `1024` | Connections above this are dropped immediately. |
| `handshake_timeout_ms` | `5000` | A client must finish the handshake and the status ping within this time. |
| `worker_threads` | `1` | `1` runs single-threaded (lowest overhead); `0` uses one thread per CPU core. |

## `[status]`

| Key | Default | Meaning |
|---|---|---|
| `version_name` | `"kilocore 0.1"` | Shown next to the ping bars when the client's version does not match. |
| `protocol` | `-1` | Protocol number to advertise; `-1` echoes the client's, so every version sees the server as compatible. |
| `max_players` | `20` | Shown in the server list. |
| `online_players` | `0` | Shown in the server list. |
| `player_sample` | `[]` | Names shown when hovering the player count. |
| `motd` | `["KC Powered Minecraft Server"]` | One or two lines; see [MOTD and icon](./motd). |
| `motd_json` | — | A raw JSON text component that replaces `motd`. |
| `icon` | `"server-icon.png"` | A 64×64 PNG, relative to `server.toml`. Missing file = no icon. |

## `[login]`

| Key | Default | Meaning |
|---|---|---|
| `online_mode` | `true` | Verify accounts with Mojang. `false` = offline mode. Also accepted as `online-mode`. |
| `compression_threshold` | `256` | Packets of at least this many bytes are zlib-compressed; `-1` disables compression. |
| `timeout_ms` | `30000` | Login and configuration must finish within this time. |
| `session_server` | `"https://sessionserver.mojang.com"` | Session server base URL, for proxies and testing. |
| `disconnect_message` | `"&eThis server needs…"` | Shown to 1.20.5 to 1.21.11 players, who can log in but not join the world. |

See [Login and online mode](./login).

## `[world]`

| Key | Default | Meaning |
|---|---|---|
| `view_distance` | `6` | Chunks sent around the player in each direction, from 2 to 32. |
| `game_mode` | `"creative"` | `survival`, `creative`, `adventure` or `spectator`. |
| `keep_alive_interval_ms` | `10000` | How often the server checks that the client still answers. |
| `keep_alive_timeout_ms` | `30000` | A client that does not answer within this time is disconnected. |

## `[update]`

| Key | Default | Meaning |
|---|---|---|
| `check` | `true` | Check GitHub for a newer release. |
| `check_interval_hours` | `24` | How often to check after startup; `0` = only at startup. |
| `prereleases` | `false` | Also consider pre-releases. |

See [Updates](./updates).
