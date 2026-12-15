# Contributing to apiproof

## Before you start

- `docs/PLAN.md` lists the phases and their tasks. Work happens one phase at a time, and each phase lands as its own PR.
- `docs/SPEC.md` is the contract for every file format. If your change affects a format, update SPEC.md in the same PR and add a line to its changelog.
- Read the dependency policy in `DEPENDENCIES.md`. Ask (open an issue) before adding a crate, and add it to the table in the same PR.

## Commands

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p apiproof-fixture-server user_lifecycle   # one test
bash scripts/dep-budget.sh
cargo run -p apiproof-fixture-server -- --port 8787     # fixture API, by hand
```

CI runs the same checks on Linux, macOS and Windows.

## Ground rules

- `apiproof-core` has no CLI or printing code. `apiproof-cli` (the `apiproof` package) only parses arguments and formats output.
- apiproof never executes JavaScript. Assertions are data (`x-assert`).
- Secrets are never written to disk; redaction runs before every write.
- Files apiproof writes are deterministic: stable key order, 2-space indent, `\n` line endings, trailing newline.
- Tests go with the code. Integration tests use the fixture server in `tests/fixtures/server`, never the network.

## Releasing

Releases are built and published by `.github/workflows/release.yml`.

1. Bump `version` under `[workspace.package]` in `Cargo.toml` (for example to `0.2.0`), and the `version` of the two path dependencies under `[workspace.dependencies]` and in `plugin/.claude-plugin/plugin.json` to match (a test checks the plugin's). Run `cargo build` so `Cargo.lock` follows, and commit.
2. Optional: do a dry run. Open the Actions tab, pick **Release**, and click **Run workflow** on your branch. It builds all six targets and tests `install.sh` and `install.ps1` against the results, but publishes nothing.
3. Tag the commit and push the tag:
   ```bash
   git tag v0.2.0
   git push origin v0.2.0
   ```
   The workflow:
   - checks that the tag matches the workspace version
   - runs the tests
   - builds the binaries
   - tests the installers
   - publishes the release, with the archives, the skill, `SHA256SUMS`, the Homebrew formula `apiproof.rb` (from `scripts/homebrew-formula.sh`) and generated notes

   `.github/workflows/docs-site.yml` also runs on the tag: it builds the demo docs site with `apiproof build tests/fixtures/basic` and deploys it to GitHub Pages, once Pages is on (Settings > Pages > Source: GitHub Actions) and the repository variable `DOCS_SITE` is `true`. Until then it only uploads the site as an artifact.
4. Publish the crates, in this order, from the tagged commit:
   ```bash
   cargo package -p apiproof-core -p apiproof-viewer -p apiproof   # checks all three
   cargo publish -p apiproof-core
   cargo publish -p apiproof-viewer
   cargo publish -p apiproof
   ```
5. Homebrew: copy `apiproof.rb` from the release into `Formula/apiproof.rb` in the tap repository, `AL-Hareth/homebrew-apiproof`.

Asset names have no version in them (`apiproof-<target>.tar.gz`), because the install scripts download `releases/latest/download/<asset>`. Don't rename them.

## License

By contributing, you agree that your contributions are dual-licensed under MIT OR Apache-2.0, as described in `LICENSE-MIT` and `LICENSE-APACHE`, without any additional terms or conditions.
