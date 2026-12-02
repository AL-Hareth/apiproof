# Dependencies

apiproof stays small on purpose. This file lists every direct dependency and why it's here.

## Policy

- Small, focused crates only (parsers, TLS, small HTTP clients). No frameworks, nothing that pulls in a large dependency tree.
- tokio is the only async runtime.
- Ask before adding a crate, and add a row below in the same PR.
- Turn default features off where it makes a real difference, and list the features used.
- JSONPath, `{{var}}` templating, diffing and JUnit XML are written in-house; they're small and central to the product.

## Budget

**Budget: 60 crates**

`scripts/dep-budget.sh` counts unique third-party crates in `cargo tree --workspace -e normal,build,dev` for the host platform (workspace crates excluded) and fails if the count is over the budget above. CI runs it on Linux, macOS and Windows. Raising the budget needs a reason in the PR description.

## Direct dependencies

| Crate | Used by | Why | Alternative considered |
| --- | --- | --- | --- |
| `tokio` (default features off; `rt`, `net`, `io-util`, `macros`, `sync`, `time`) | `apiproof-fixture-server` | The one async runtime. Fixture server today; runner (via reqwest) and viewer server later | `async-std`, `smol`: ruled out by the single-runtime rule |
| `serde_json` (`preserve_order`) | `apiproof-fixture-server` | JSON bodies and the fixture format test. `preserve_order` keeps key order stable so written files diff cleanly | `json`, `tinyjson`: lose key order or serde integration |

## Planned (approved in docs/PLAN.md, not added yet)

| Crate | Phase | Why |
| --- | --- | --- |
| `serde` (derive) | 1 | Typed collection model |
| `lexopt` | 1 | Tiny argument parser; `clap` only if subcommands grow complex |
| `reqwest` (rustls, default features off) | 2 | HTTP client on tokio |
| `regex-lite` | 2 | `regex` matcher; much smaller than `regex` |
