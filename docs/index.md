---
layout: home

hero:
  name: Kilocore
  text: A Minecraft server that weighs almost nothing
  tagline: Minecraft Java Edition, rewritten from scratch in Rust. Idles in about 6 MiB of RAM and starts in milliseconds.
  image:
    src: /logo.webp
    alt: Kilocore
  actions:
    - theme: brand
      text: Get started
      link: /guide/getting-started
    - theme: alt
      text: Why Kilocore?
      link: /guide/what-is-kilocore
    - theme: alt
      text: GitHub
      link: https://github.com/pyrogenous/kilocore

features:
  - icon: 🪶
    title: Tiny footprint
    details: About 6 MiB of RAM when idle and a single binary of a few MiB. No JVM, no garbage collector.
  - icon: ⚡
    title: Instant startup
    details: Accepts connections about 20 ms after launch, so restarts are effectively free.
  - icon: 🔐
    title: Real logins
    details: Online-mode authentication with Mojang, AES/CFB8 encryption and zlib compression, in pure Rust.
  - icon: 🎨
    title: Rich MOTD
    details: Classic color codes, hex colors and gradients, plus a custom server icon.
  - icon: 🔄
    title: Self-updating
    details: Checks GitHub for new releases and updates in place after asking, with SHA-256 verification.
  - icon: 📊
    title: Measured
    details: Every milestone ships with benchmarks for startup time, memory and throughput.
---

::: warning Early days
Kilocore is at milestone 2: players can log in and finish configuration, but there is no world to join yet. See the [milestones](/guide/milestones).
:::
