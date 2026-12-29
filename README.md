<div align="center">

<a href="https://kilomc.org">
  <img src="https://i.ibb.co/206zPrhN/6b77253a-27c9-4968-afce-ef2174c908f4.webp" alt="Kilocore Logo" width="120" />
</a>


# Kilocore



[![CI](https://img.shields.io/github/actions/workflow/status/pyrogenous/kilocore/ci.yml?branch=master&label=CI)](https://github.com/pyrogenous/kilocore/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/pyrogenous/kilocore?&include_prereleases&label=release)](https://github.com/pyrogenous/kilocore/releases)
[![License](https://img.shields.io/github/license/pyrogenous/kilocore)](https://github.com/pyrogenous/kilocore/blob/main/LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-000000?&logo=rust&logoColor=white)](https://www.rust-lang.org/)
![Discord](https://img.shields.io/discord/1587546226684076205?style=flat&logo=discord&logoColor=fff&label=Discord&color=%235865F2)

[Website](https://pumpkinmc.org/) • [Download](https://pumpkinmc.org/download/) • [Docs](https://docs.pumpkinmc.org/) • [Discord](https://discord.gg/wT8XjrjKkf)

</div>

A Minecraft (Java Edition) server written from scratch in Rust, built to use as little CPU and memory as possible. Current state: M1, server list ping (see [MILESTONES.md](MILESTONES.md)).

## Updates

`kilocore --version` prints the running version and target.

The server checks GitHub for a newer release at startup and then every 24 hours, and logs a line when one is out. It never installs anything by itself. To update, stop the server and run:

```
kilocore update           # shows the release notes, asks before installing
kilocore update --check   # only reports whether an update exists
kilocore update --yes     # installs without asking (scripts)
kilocore update --pre     # includes pre-releases
```

The binary for your platform is downloaded, its SHA-256 is checked against the release, and it replaces the current executable (the old one is kept as `kilocore.exe.old` until the next start). The check is configured in `server.toml`:

```toml
[update]
check = true
check_interval_hours = 24   # 0 = only at startup
prereleases = false
```

`KILOCORE_UPDATE_REPO=owner/name` points the updater at a fork.

## Releases

Versions follow [semver](https://semver.org/) and live in `Cargo.toml`. To publish one:

```
.\release.ps1              # pick patch, minor or major from a menu
.\release.ps1 -Bump minor  # or pass it directly
```

The script needs the [GitHub CLI](https://cli.github.com/) (`gh auth login`). It starts the **Release** workflow, which you can also start from the Actions tab. The workflow:

1. bumps the version, runs the tests, commits `Release vX.Y.Z` and pushes the `vX.Y.Z` tag;
2. builds Windows x64, Linux x64/arm64 (static, musl) and macOS arm64/x64;
3. publishes a GitHub release with the binaries, their `.sha256` files and generated notes.

Releases are built from the default branch on GitHub, so push first. If a build fails after the tag is pushed, re-run the failed jobs of the same workflow run.
