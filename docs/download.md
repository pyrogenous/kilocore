---
title: Download
description: Download the latest Kilocore release for Linux, macOS or Windows, with SHA-256 checksums.
sidebar: false
aside: false
editLink: false
lastUpdated: false
---

# Download

Kilocore is a single self-contained binary: download it, run it, done. Linux builds are static (musl) and run on any distribution.

<Download />

## Verify the checksum

Compare the output with the SHA-256 in the table above. `kilocore update` does this check for you.

::: code-group

```sh [Linux]
sha256sum kilocore-x86_64-unknown-linux-musl
```

```sh [macOS]
shasum -a 256 kilocore-aarch64-apple-darwin
```

```powershell [Windows]
(Get-FileHash .\kilocore-x86_64-pc-windows-msvc.exe -Algorithm SHA256).Hash.ToLower()
```

:::

## Next steps

- [Getting started](/guide/getting-started): first start and command line.
- [Updates](/guide/updates): how the built-in updater works.
