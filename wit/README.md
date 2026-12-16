# `emery:adapter` WIT Contract

This directory contains [`emery.wit`](emery.wit), the WebAssembly Interface Types (WIT) contract between the Emery engine and all source and target adapters, published as the `emery:adapter` package. [`spec/spec.wit`](spec/spec.wit) holds the `emery:spec` package, the shared grammar 12 record types described [below](#shared-specification-records-emeryspec).

## Contract structure

`emery.wit` is self-contained (requiring no external `deps/`) and defines three interfaces and two component worlds:

- **`types` interface:** Shared primitives used by both adapter axes:
  - `adapter-id`: The string identifier routing a call to a registered adapter guest (such as `emery:intent`).
  - `error`: The operation error variant (`invalid-request(string)` when an adapter rejects its input, or `internal(string)` when an adapter fails internally).
- **`source` interface and `source-adapter` world:** The contract for source adapters (`emery specify`):
  - `metadata(id) -> adapter-metadata`: Returns the adapter's minimum `emery-version` and its `source-kind` (`intent`, `documentation`, or `behaviour`).
  - `extract(id, input) -> result<evidence, error>`: Reads a `workspace` path or inline `value` and returns `evidence` (a list of typed `claim` records with optional `backing` and JSON-encoded `extras`).
- **`target` interface and `target-adapter` world:** The contract for target adapters (`emery build`):
  - `metadata(id) -> target-metadata`: Returns the adapter's minimum `emery-version`.
  - `run(id, workspace, task) -> result<outcome, error>`: Executes one `task` in the `workspace` directory and returns the matching `outcome`:
    - `init` → `initialised`: Deterministically scaffolds missing project layout files before a new target's first build.
    - `build(build)` → `built(report)`: Implements a `build`'s `assignment` — the proposal and its `base` commit, each `operation` (`add` of a record by ID, or `change` or `retire` carrying the record as the base holds it), the `keep` IDs a first build keeps standing (each kept requirement judged too), and the proposed `requirements` and `decisions` whole — and reports the `covered` record IDs and `written` file paths. It never writes `spec/`. Its `failures` are empty on a first build. A run builds at most twice: after a verdict that does not pass, the engine builds once more in a fresh tree at the base holding what the failed build wrote, and `failures` holds each failed or skipped `check` of that verdict and each record no check judged (`unjudged`).
    - `verify(assignment)` → `verified(verdict)`: Runs the checks the assignment needs over a clean copy of the candidate commit the engine made of the build — its changes and the proposed pair under `spec/` — without changing it, and returns one `check` per check (`obligation`, optional 1-based `scenario`, `command`, `status` of `passed`, `failed`, or `skipped`, and `output`). The verdict carries no pass of its own: the engine decides it from the checks.

### Shared binding generation

Each world (`source-adapter` and `target-adapter`) both imports and exports its axis interface. This allows a single `wit-bindgen` pass per axis in the `emery-adapter` crate to generate:

- The guest export traits (`emery_adapter::source::export` and `emery_adapter::target::export`) implemented by adapters via `emery-sdk`.
- The host import callers (`emery_adapter::source::{metadata, extract}` and `emery_adapter::target::{metadata, run}`) used by the Emery engine guest.

Because the export types alias the import types, one Rust type represents each WIT record on both sides of the boundary. [augentic/emery-adapters](https://github.com/augentic/emery-adapters) consumes a vendored copy of `emery.wit`.

## Shared specification records (`emery:spec`)

`spec/spec.wit` defines the grammar 12 record types independently of adapter operations. The package is data only: one `types` interface with no function and no world. A consumer imports `emery:spec/types@0.1.0` into its own world and binds no adapter or store operation.

It declares `requirement` (with its `scenario`s), `decision`, `contract` (its definition held inline as Markdown text), and `specification`, which carries all three as ordered lists. The [adapter reference](../docs/reference/adapters.md#shared-specification-records-emeryspec) lists each record's fields.

No adapter world imports the package yet: the source and target worlds keep the grammar 11 records above.

Rust bindings of a data-only interface need `generate_unused_types: true`, since no function of the consumer's world uses the records. The `emery-adapter` crate generates them once as `emery_adapter::spec`, which `emery-sdk` re-exports as `emery_sdk::spec`. Each record's JSON fields carry its WIT field names, and an unknown field is refused.

---

## Publishing

Publishing is manual. `emery:spec` is not published until a released interface imports it. Registry versions are immutable: always bump the `package emery:adapter@<ver>;` declaration in `emery.wit` first, and never overwrite an existing version.

1. Install [`wkg`](https://github.com/bytecodealliance/wasm-pkg-tools) and configure the `emery` namespace in `~/.config/wasm-pkg/config.toml` with a GitHub token that has `packages: write` permission:

```toml
# ~/.config/wasm-pkg/config.toml
[namespace_registries]
emery = "augentic.io"

[registry."augentic.io".oci]
auth = { username = "<github-user>", password = "<token>" }
```

2. From the repository root, build and publish the WIT package:

```bash
wkg wit build --wit-dir wit --output emery-adapter.wasm
wkg publish emery-adapter.wasm --package emery:adapter@<ver>
```

---

## Consuming

Pulling a published WIT package requires no authentication:

```bash
wkg get emery:adapter@<semver> --format wit --output emery.wit
```

### `wkg` registry resolution

The `emery` namespace maps to `augentic.io`, whose `/.well-known/wasm-pkg/registry.json` endpoint resolves packages to the backing Open Container Initiative (OCI) registry on GitHub Container Registry (`ghcr.io/augentic`).

See the Bytecode Alliance guide on [Composing and Distributing](https://component-model.bytecodealliance.org/composing-and-distributing/distributing.html) for background on `wasm-pkg` registries.
