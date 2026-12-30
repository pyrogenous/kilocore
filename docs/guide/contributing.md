---
description: Ways to help Kilocore, how to build it from source and what to check before a pull request.
---

# Contributing

You do not have to write Rust to help.

- **Try it and tell us.** Run a server, and [open an issue](https://github.com/pyrogenous/kilocore/issues) when something breaks or confuses you.
- **Improve this guide.** Every page has an "Edit this page" link at the bottom.
- **Help others** on [Discord](https://discord.gg/egHV9D7Ukc).
- **Buy us a coffee.** [Support the project](https://kilomc.org/contribute) once or every month.
- **Write code.** Read on.

## Set up

You need [Rust](https://rustup.rs/) 1.88 or newer, and Git.

```sh
git clone https://github.com/pyrogenous/kilocore
cd kilocore
cargo run --release
```

The first build takes a while, because the release version is optimized as far as it goes. While you work, plain `cargo run` builds faster.

## Before you send a pull request

For anything bigger than a small fix, open an issue first, so we can agree on the direction before you spend your evening on it.

Then run the same checks as our automated tests:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

If your change could affect speed or memory, run the [benchmark](./performance#try-it-yourself) before and after, and add the numbers to the pull request. Staying small is a feature here.

## Work on the guide

The guide is made of Markdown files in `docs/`, built with [VitePress](https://vitepress.dev/). You need [Node.js](https://nodejs.org/) 22 or newer.

```sh
cd docs
npm install
npm run dev
```

Write as if you were explaining it to a friend: short sentences, no jargon where a plain word will do, and only what is true today.

By contributing you agree that your work is shared under the project's [MIT license](https://github.com/pyrogenous/kilocore/blob/master/LICENSE).
