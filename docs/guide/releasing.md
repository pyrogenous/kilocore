---
description: How maintainers publish a new version of Kilocore.
---

# Releasing

For maintainers. A release takes one click, and a computer on GitHub does the rest.

## Publish a version

1. Push everything to `master`. Releases are built from what is on GitHub, not from your computer.
2. On GitHub, open **Actions**, choose **Release**, then **Run workflow**.
3. Choose which part of the version to raise:

| Choice | Example | For |
|---|---|---|
| `patch` | 0.2.0 to 0.2.1 | Fixes |
| `minor` | 0.2.0 to 0.3.0 | New features |
| `major` | 0.2.0 to 1.0.0 | Big changes that break old setups |

4. Choose the channel. `stable` is for everyone. The others make a [test version](#test-versions).

With the [GitHub CLI](https://cli.github.com/) it is one line:

```sh
gh workflow run release.yml -f bump=minor
```

## Test versions

Let some people try a version before everyone gets it. Each channel adds a code to the version:

| Channel | Example | For |
|---|---|---|
| `alpha` | `0.4.0-alpha.1` | Unfinished, things will change |
| `beta` | `0.4.0-beta.1` | Complete, but not tested enough |
| `rc` | `0.4.0-rc.1` | Release candidate: becomes the release if nobody finds a problem |

```sh
gh workflow run release.yml -f bump=minor -f channel=beta
```

Choose the same part of the version again for the next one. From `0.4.0-beta.1`, `minor` gives `0.4.0-beta.2` on `beta`, `0.4.0-rc.1` on `rc`, and `0.4.0` on `stable`. You cannot go back from `rc` to `beta` for the same version.

On GitHub these are marked as pre-releases. They appear in the **Nightly** tab of the [download page](https://kilomc.org/get/#nightly), and only servers that [ask for test versions](./updates) hear of them.

## What happens then

1. The version number goes up, the tests run, and the result is saved with a tag such as `v0.3.0`.
2. The server is built for Windows, Linux and macOS, five files in all.
3. A release appears on GitHub with those files, their checksums and a list of changes.

Running servers notice a stable release within a day, and the download page shows it by itself.

If a build fails after the tag was made, do not start over. Open the failed run and choose **Re-run failed jobs**.

## Publish the guide

There is nothing to do: changes in `docs/` go online when they reach `master`.
