---
description: How Kilocore tells you about new versions and how to install them.
---

# Updates

Kilocore looks for a new version when it starts, and once a day after that. When there is one, you see a line like this:

```
WARN update available: v0.2.0 (running v0.1.1) - https://github.com/pyrogenous/kilocore/releases/tag/v0.2.0 - stop the server and run `kilocore update`
```

It never installs anything on its own. You decide when.

## Install an update

Stop the server, then run:

```sh
kilocore update
```

It shows what is new and asks before it changes anything. Then it downloads the right file for your system, checks that it arrived intact (SHA-256), and replaces the old program. Your settings are not touched. Start the server again and you are done.

| Command | What it does |
|---|---|
| `kilocore update` | Show what is new, ask, then install. |
| `kilocore update --check` | Only tell me if there is something new. |
| `kilocore update --yes` | Install without asking, for scripts. |
| `kilocore update --pre` | Include test versions. |

Test versions have a code after the number, such as `0.4.0-beta.1`: `alpha` is unfinished, `beta` needs testing, and `rc` is about to become the release. While you run one, keep using `--pre`, or you will only hear of the next finished version.

If you followed the [Linux service setup](./hosting#keep-it-running-on-linux), update like this:

```sh
sudo systemctl stop kilocore
sudo -u kilocore /opt/kilocore/kilocore update
sudo systemctl start kilocore
```

## Go back to the old version

The previous program is kept next to the new one as `kilocore.old` (`kilocore.exe.old` on Windows) until the next start. If you need it, rename it back **before** starting the server. After that, get any version from the [releases page](https://github.com/pyrogenous/kilocore/releases).

## Turn the check off

```toml
[update]
check = false
```

`check_interval_hours` changes how often it looks, with `0` meaning only at startup. If you maintain a fork, set the environment variable `KILOCORE_UPDATE_REPO=owner/name` to follow your own releases.
