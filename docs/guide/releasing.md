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

With the [GitHub CLI](https://cli.github.com/) it is one line:

```sh
gh workflow run release.yml -f bump=minor
```

## What happens then

1. The version number goes up, the tests run, and the result is saved with a tag such as `v0.3.0`.
2. The server is built for Windows, Linux and macOS, five files in all.
3. A release appears on GitHub with those files, their checksums and a list of changes.

Running servers notice it within a day, and the download page shows it by itself.

If a build fails after the tag was made, do not start over. Open the failed run and choose **Re-run failed jobs**.

## Publish the guide

There is nothing to do: changes in `docs/` go online when they reach `master`.
