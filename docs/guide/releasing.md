# Releasing

Versions follow [semver](https://semver.org/) and live in `Cargo.toml`. To publish one, from the repository root:

```powershell
.\release.ps1              # pick patch, minor or major from a menu
.\release.ps1 -Bump minor  # or pass it directly
```

The script needs the [GitHub CLI](https://cli.github.com/), logged in with permission to run workflows. It starts the **Release** workflow, which can also be started from the Actions tab. The workflow:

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
