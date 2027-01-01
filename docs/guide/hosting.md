---
description: Let friends join your Kilocore server, keep it running in the background, and read its log.
---

# Hosting

## Let others join

**Someone in the same house** can use your computer's local address, such as `192.168.1.20`. Find it with `ipconfig` on Windows, `ip addr` on Linux, or in the network settings on a Mac. If Windows asks whether to allow Kilocore through the firewall, say yes for private networks.

**Someone on the internet** needs a way through your router:

1. In your router's settings, forward TCP port **25565** to the computer that runs the server.
2. Allow that port in the computer's firewall.
3. Give your friends your public IP address.

Some internet providers share one address between many homes, and then port forwarding cannot work. A small rented server avoids the problem, and since Kilocore needs so little, the cheapest one you can find will do.

::: warning
Keep [`online_mode = true`](./login) on any server that people can reach from the internet.
:::

## Use another port

```toml
[network]
bind = "0.0.0.0:25566"
```

Players then add the port to the address: `example.com:25566`.

## Keep it running on Linux

With systemd, the server starts with the machine and comes back if it ever crashes. This example runs it as its own user from `/opt/kilocore`:

```sh
sudo useradd --system --home-dir /opt/kilocore --create-home kilocore
sudo install -o kilocore -g kilocore kilocore /opt/kilocore/kilocore
```

Save this as `/etc/systemd/system/kilocore.service`:

```ini
[Unit]
Description=Kilocore Minecraft server
After=network-online.target
Wants=network-online.target

[Service]
User=kilocore
WorkingDirectory=/opt/kilocore
ExecStart=/opt/kilocore/kilocore
KillSignal=SIGINT
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

Then start it and watch what it says:

```sh
sudo systemctl enable --now kilocore
journalctl -u kilocore -f
```

Settings, icon and the world live in `/opt/kilocore`. After changing settings, run `sudo systemctl restart kilocore`.

## Make backups

The world is the folder `world` next to `server.toml`. Stop the server, copy the folder somewhere else, and start the server again. Copying it while the server runs can catch a file that is half written.

## Read the log

The server prints one line for everything worth knowing:

```
INFO kilocore v0.2.0 listening on 127.0.0.1:25565 (offline mode, icon: yes) - ready in 1.8 ms
INFO Steve (5627dd98-e6be-3c21-b8a8-e92344183641) logged in from 127.0.0.1:56721 (offline, 26.2 / protocol 776)
INFO Steve joined the world from 127.0.0.1:56721 (26.2 / protocol 776, 169 chunks in 116.5647ms)
INFO <Steve> hello everyone
INFO Steve left the world at 0.5 -60.0 0.5
```

If you need more detail, for example to report a bug, set `KILOCORE_LOG` to `debug`:

::: code-group

```powershell [Windows]
$env:KILOCORE_LOG = "debug"; .\kilocore.exe
```

```sh [Linux and macOS]
KILOCORE_LOG=debug ./kilocore
```

:::

The log contains players' IP addresses and what they write in chat. Remove them before you share it.
