# Updates

The server checks GitHub for a newer release at startup and then every 24 hours, on a background thread, and logs a line when one is out:

```
WARN update available: v0.2.0 (running v0.1.1) - https://github.com/pyrogenous/kilocore/releases/tag/v0.2.0 - stop the server and run `kilocore update`
```

It never installs anything by itself. To update, stop the server and run:

```sh
kilocore update           # shows the release notes and asks before installing
kilocore update --check   # only reports whether an update exists
kilocore update --yes     # installs without asking (for scripts)
kilocore update --pre     # includes pre-releases
```

The updater downloads the binary for your platform, checks its SHA-256 against the release, and swaps it in place of the current executable. The previous binary is kept as `kilocore.old` (`kilocore.exe.old` on Windows) until the next start.

## Settings

```toml
[update]
check = true
check_interval_hours = 24   # 0 = only at startup
prereleases = false
```

Set `KILOCORE_UPDATE_REPO=owner/name` to follow a fork.
