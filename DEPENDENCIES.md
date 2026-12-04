# Dependencies

apiproof stays small on purpose. This file lists every direct dependency and why it's here.

## Policy

- Small, focused crates only (parsers, TLS, small HTTP clients). No frameworks, nothing that pulls in a large dependency tree.
- tokio is the only async runtime.
- Ask before adding a crate, and add a row below in the same PR.
- Turn default features off where it makes a real difference, and list the features used.
- JSONPath, `{{var}}` templating, diffing, JUnit XML, the viewer's HTTP server and its Markdown subset are written in-house; they're small and central to the product.

## Budget

**Budget: 110 crates**

`scripts/dep-budget.sh` counts unique third-party crates in `cargo tree --workspace -e normal,build,dev` for the host platform (workspace crates excluded) and fails if the count is over the budget above. CI runs it on Linux, macOS and Windows. Raising the budget needs a reason in the PR description.

History: 60 in Phase 0 (23 used). Raised to 110 in Phase 2: reqwest with rustls brings the count to 97. About 20 of those are `url`'s IDNA/ICU crates and about 10 are rustls, ring and webpki-roots; reqwest requires `url`, and HTTPS needs TLS.

## Direct dependencies

| Crate | Used by | Why | Alternative considered |
| --- | --- | --- | --- |
| `tokio` (default features off; `rt`, `net`, `io-util`, `macros`, `sync`, `time`) | `apiproof-core`, `apiproof-cli`, `apiproof-viewer`, `apiproof-fixture-server` | The one async runtime: the runner (under reqwest), the CLI's `current_thread` runtime, the viewer server and the fixture server | `async-std`, `smol`: ruled out by the single-runtime rule |
| `serde_json` (`preserve_order`, `arbitrary_precision`) | `apiproof-core`, `apiproof-cli`, `apiproof-viewer`, `apiproof-fixture-server` | The collection's stored form and all JSON I/O. `preserve_order` keeps key order so saved files round-trip; `arbitrary_precision` keeps each number's original text (SPEC §11) | `json`, `tinyjson`: lose key order or serde integration |
| `serde` (`derive`) | `apiproof-core`, `apiproof-viewer` | Typed `apiproof.json` and environment files, and serializing lint reports, `site.json` and the build report. Collections are *not* derived (see CLAUDE.md). Adds `serde` and `serde_derive`; syn, quote and proc-macro2 were already in the tree via tokio-macros | Hand-written conversions: more code for no gain |
| `reqwest` 0.12 (default features off; `rustls-tls-webpki-roots`) | `apiproof-core` | HTTP client for `run`. rustls uses the `ring` backend, so no C toolchain or cmake is needed on Windows. Bundled webpki roots make TLS behave the same on every OS. No cookies, compression or JSON helpers: apiproof parses bodies itself | Hand-written HTTP/1.1 on tokio + tokio-rustls: fewer crates, but about 400 more lines to own (chunked encoding, redirects, timeouts) |
| `regex-lite` | `apiproof-core` | The `regex` matcher (SPEC §3.2), compiled when a collection is parsed | `regex`: much larger, with Unicode tables we don't need |
| `lexopt` | `apiproof-cli` | Tiny argument parser for the subcommands | `clap`: much larger; reconsider only if subcommands grow complex |

## Example apps

The apps in `examples/` are outside the Cargo workspace, so they don't count toward the crate budget and CI never installs or runs them. Their own dependencies:

| App | Dependencies |
| --- | --- |
| `examples/express` | `express` 4 (npm; `package-lock.json` is committed) |
| `examples/fastapi` | `fastapi`, `uvicorn` (pip, `requirements.txt`) |

`scripts/eval.sh` needs `python3` to read JSON; it has no other dependencies.
