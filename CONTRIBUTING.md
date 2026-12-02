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

- `apiproof-core` has no CLI or printing code. `apiproof-cli` only parses arguments and formats output.
- apiproof never executes JavaScript. Assertions are data (`x-assert`).
- Secrets are never written to disk; redaction runs before every write.
- Files apiproof writes are deterministic: stable key order, 2-space indent, `\n` line endings, trailing newline.
- Tests go with the code. Integration tests use the fixture server in `tests/fixtures/server`, never the network.

## License

By contributing, you agree that your contributions are dual-licensed under MIT OR Apache-2.0, as described in `LICENSE-MIT` and `LICENSE-APACHE`, without any additional terms or conditions.
