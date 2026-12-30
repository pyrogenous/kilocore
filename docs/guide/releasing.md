# Releasing

Versions follow [semver](https://semver.org/) and live in `Cargo.toml`. To publish one, start the **Release** workflow from the Actions tab and pick patch, minor or major, or use the [GitHub CLI](https://cli.github.com/):

```sh
gh workflow run release.yml -f bump=minor
```

The workflow:

1. bumps the version, runs the tests, commits `Release vX.Y.Z` and pushes the `vX.Y.Z` tag;
2. builds Windows x64, Linux x64 and ARM64 (static, musl) and macOS ARM64 and x64;
3. publishes a GitHub release with the binaries, their `.sha256` files and generated notes.

Releases are built from the default branch on GitHub, so push first. If a build fails after the tag is pushed, re-run the failed jobs of that workflow run.

## Documentation

This site is built with [VitePress](https://vitepress.dev/) from the `docs/` folder and deployed to GitHub Pages on every push to `master` that changes it. To preview locally:

```sh
cd docs
npm install
npm run dev
```
