---
description: Download Kilocore, start your first server and join it from Minecraft.
---

# Getting started

You need two things: Minecraft: Java Edition **26.1 to 26.3**, and a computer running Windows, Linux or macOS.

## 1. Download it

Get the file for your system from the [download page](https://kilomc.org/get/), or use a terminal. Put it in its own folder, because the server creates its settings file next to where you run it.

::: code-group

```powershell [Windows]
Invoke-WebRequest -OutFile kilocore.exe https://github.com/pyrogenous/kilocore/releases/latest/download/kilocore-x86_64-pc-windows-msvc.exe
.\kilocore.exe
```

```sh [Linux]
curl -fLo kilocore https://github.com/pyrogenous/kilocore/releases/latest/download/kilocore-x86_64-unknown-linux-musl
chmod +x kilocore
./kilocore
```

```sh [macOS]
curl -fLo kilocore https://github.com/pyrogenous/kilocore/releases/latest/download/kilocore-aarch64-apple-darwin
chmod +x kilocore
./kilocore
```

:::

These commands also start the server. On a Linux ARM machine, such as a Raspberry Pi with a 64-bit system, or on an Intel Mac, use the matching file:

| System | File |
|---|---|
| Windows, 64-bit | `kilocore-x86_64-pc-windows-msvc.exe` |
| Linux, Intel or AMD | `kilocore-x86_64-unknown-linux-musl` |
| Linux, ARM | `kilocore-aarch64-unknown-linux-musl` |
| Mac with Apple silicon | `kilocore-aarch64-apple-darwin` |
| Mac with Intel | `kilocore-x86_64-apple-darwin` |

The Linux files run on any distribution.

## 2. Start it

The first time, Kilocore writes a settings file called `server.toml` and starts listening:

```
INFO wrote default config to server.toml
INFO kilocore v0.2.0 listening on 0.0.0.0:25565 (online mode, icon: no) - ready in 2.1 ms
```

That is it, your server is running. Leave the window open. To stop the server, type `stop` in it and press <kbd>Enter</kbd>. There are [more commands](./console).

## 3. Join it

In Minecraft, open **Multiplayer**, choose **Add Server** and type `localhost` as the address. It means "this computer".

![The Add Server screen with localhost as the address](/images/add-server.webp)

Choose **Done**, select your server and join. You land in a freshly made world, in creative mode. Double-tap the jump key to fly, and press <kbd>T</kbd> to [chat](./chat).

## 4. Make it yours

Stop the server, open `server.toml` in any text editor, and look for the line that starts with `motd`. That is the message under your server's name. Try this one:

```toml
motd = [
  "<gradient:#ec4899:#d946ef>&lWelcome to my server</gradient>",
  "&7Written in Rust, &ffree to join",
]
```

Start the server again and refresh the list:

![The server list showing a pink gradient message and an icon](/images/server-list.webp)

The icon is a 64×64 image named `server-icon.png` in the same folder. [MOTD and icon](./motd) explains both.

## Where to go next

- [Hosting](./hosting): let friends join, and keep the server running.
- [Configuration](./configuration): every setting explained.
- [Troubleshooting](./troubleshooting): when something does not work.

## Commands

```
kilocore                       run the server with server.toml
kilocore --config <path>       run it with another settings file
kilocore update                update to the latest release
kilocore --version             show the version
kilocore --help                show all options
```
