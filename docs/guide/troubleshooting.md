---
description: Fixes for the most common Kilocore problems, from a server that will not start to players who cannot join.
---

# Troubleshooting

## The server does not start

**The window closes at once (Windows).** Open the folder in a terminal and run `.\kilocore.exe` there, so you can read the message.

**`TOML parse error`.** There is a mistake in `server.toml`. The message shows the line and what was expected. If you are stuck, rename the file and let the server write a new one.

**`missing field`.** A setting was removed from `[network]`, `[status]` or `[login]`. Put it back, using the [defaults](./configuration).

**`bind 0.0.0.0:25565` followed by an error.** Something else already uses that port, usually another Minecraft server or a second copy of this one. Close it, or [pick another port](./hosting#use-another-port).

**`not a PNG file`, or another message about the icon.** The icon must be a 64×64 PNG. Renaming a JPG to `.png` is not enough: export it again as PNG.

## My server is not in the list, or friends cannot connect

Go from near to far, and stop at the first step that fails:

1. On the same computer, add `localhost`. If this fails, the server is not running or uses another port.
2. From another computer at home, use the local address. If this fails, it is the firewall.
3. From outside, use your public address. If this fails, it is the port forwarding on your router.

Check `bind` too: with `127.0.0.1` only your own computer can connect.

## I see the server, but cannot join

You need Minecraft **26.1 to 26.3**. The server list shows Kilocore as compatible with every version, so this is easy to miss. To play on the right one, create an installation for it in the Minecraft Launcher.

[Messages players may see](./login#messages-players-may-see) lists the rest.

## Nobody can log in, or updates fail {#accounts}

Players see "Authentication servers are down", or `kilocore update` stops with this:

```
ERROR io: invalid peer certificate: UnknownIssuer
```

Something between the server and the internet is opening encrypted connections. It is usually antivirus software with web or HTTPS scanning, or a company network. Kilocore only trusts the well-known public certificates, so it refuses.

Add an exception for `kilocore` in the antivirus, or turn off its HTTPS scanning. Do not switch to offline mode to get around this on a server that others can reach.

If you see no such error, check that the server can reach `sessionserver.mojang.com` and `api.github.com`.

## My blocks disappear

If they are gone after the server was restarted: nothing is saved yet, see [what is missing](./what-is-kilocore#what-is-missing).

If a block comes back right after you broke it, or vanishes right after you placed it, the server refused: it was out of reach, someone stood in the way, or your game mode does not allow it.

## The world is no longer flat

Newer versions make natural terrain unless you ask for something else. Add `generator = "flat"` under [`[world]`](./configuration#world) in `server.toml`.

## I cannot see my friend

Hold <kbd>Tab</kbd>. If your friend is in the list, you are on the same server but too far apart: you see each other within the [view distance](./world#view-distance), 6 chunks (96 blocks) by default. Everyone starts at the center of the world, so joining again brings you together.

## Still stuck?

Ask on [Discord](https://discord.gg/egHV9D7Ukc), or [open an issue](https://github.com/pyrogenous/kilocore/issues) if it looks like a bug. Tell us your system, the output of `kilocore --version`, your Minecraft version and what the log says. Remove IP addresses first.
