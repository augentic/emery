# `emery:adapter` WIT Contract

This directory contains [`emery.wit`](emery.wit), the WebAssembly Interface Types (WIT) contract between the Emery engine and all source and target adapters, published as the `emery:adapter` package. [`spec/spec.wit`](spec/spec.wit) holds the `emery:spec` package, the record types of a system specification described [below](#shared-specification-records-emeryspec). [`change/change.wit`](change/change.wit) holds the `emery:change` package, the record types of a [change request](#change-requests-emerychange) and the store interface that saves it. [`toolchain/toolchain.wit`](toolchain/toolchain.wit) holds the `emery:toolchain` package, the [runner](#a-target-adapters-toolchain-emerytoolchain) a target adapter runs its own programs through.

## Contract structure

`emery.wit` defines three interfaces and two component worlds. Its `target` interface imports the `emery:spec` records for the assignment, so `emery.wit` is not self-contained: it resolves beside `spec/spec.wit`.

- **`types` interface:** Shared primitives used by both adapter axes:
  - `adapter-id`: The string identifier routing a call to a registered adapter guest (such as `emery:intent`).
  - `error`: The operation error variant (`invalid-request(string)` when an adapter rejects its input, or `internal(string)` when an adapter fails internally).
- **`source` interface and `source-adapter` world:** The contract for source adapters (`emery change`):
  - `metadata(id) -> adapter-metadata`: Returns the adapter's minimum `emery-version` and its `source-kind` (`intent`, `documentation`, or `behaviour`).
  - `extract(id, input) -> result<evidence, error>`: Reads a `workspace` path or inline `value` and returns `evidence` (a list of typed `claim` records with JSON-encoded `extras`). The `claim-kind` taxonomy is closed; [Typed claim kinds](../docs/explanation/synthesis-and-authority.md#typed-claim-kinds) lists each kind with what emits it and where it lands. An `endpoint` claim records an inbound `route` or `message` the source's code handles: evidence of what the source does, never an obligation. A `contract` claim states an exact definition the source requires, verbatim in its `content`, with the requirement claim ids it applies to in `requirements`.
- **`target` interface and `target-adapter` world:** The contract for target adapters (`emery build`):
  - `metadata(id) -> target-metadata`: Returns the adapter's minimum `emery-version`.
  - `run(id, workspace, task) -> result<outcome, error>`: Executes one `task` in the `workspace` directory and returns the matching `outcome`:
    - `init` → `initialised`: Deterministically scaffolds missing project layout files before a new target's first build.
    - `build(build)` → `built(report)`: Implements a `build`'s `assignment` — the proposal and its `base` commit, each `operation` (`add` of a record by ID, or `change` or `retire` carrying the requirement, decision, or contract as the base holds it), the `keep` IDs the build keeps standing (on any build every untouched requirement, on a first build every untouched record, and every decision where a definition contract is added, changed, or retired; each kept requirement judged too, and each kept decision where a definition changes), and the proposed `specification` whole, the `emery:spec` record of its requirements, decisions and contracts — and reports the `covered` record IDs and `written` file paths. It never writes `spec/`. Its `failures` are empty on a first build. A run builds at most twice: after a verdict that does not pass, the engine builds once more in a fresh tree at the base holding what the failed build wrote, and `failures` holds each `check` of that verdict that did not pass and each record no check judged (`unjudged`, with the `contract` a check had to name or the recorded `example` it had to replay).
    - `verify(assignment)` → `verified(verdict)`: Runs the checks the assignment needs over a clean copy of the candidate commit the engine made of the build — its changes and the proposed documents under `spec/` — without changing it, and returns one `check` per check (`obligation`, optional `scenario` id (`SCN-NNN`, unique within its requirement), the `contracts` it shows that requirement honours, the recorded `example` it replays, `command`, `status` of `passed`, `failed`, `skipped`, or `unsupported`, `provenance`, `code` where the adapter's code decided it or `model` where a model read the tree, and `output`). The verdict carries no pass of its own: the engine decides it from the checks. A scenario of a requirement an added or changed definition applies to needs a check naming that definition; a definition's own check may be `unsupported` only when its `output` names what it cannot check and each such scenario has a passing check naming it. A recorded example (a contract whose content is one `emery-example/1` fence) is no definition: each one of a requirement the assignment judges needs one replay naming it as `example`, with no `scenario` and no `contracts`, and no other check judges it; a replay a model decided fails, whatever its status.

### Shared binding generation

Each world (`source-adapter` and `target-adapter`) both imports and exports its axis interface. This allows a single `wit-bindgen` pass per axis in the `emery-adapter` crate to generate:

- The guest export traits (`emery_adapter::source::export` and `emery_adapter::target::export`) implemented by adapters via `emery-sdk`.
- The host import callers (`emery_adapter::source::{metadata, extract}` and `emery_adapter::target::{metadata, run}`) used by the Emery engine guest.

Because the export types alias the import types, one Rust type represents each WIT record on both sides of the boundary. [augentic/emery-adapters](https://github.com/augentic/emery-adapters) consumes vendored copies of `emery.wit` and `spec/spec.wit`.

## Shared specification records (`emery:spec`)

`spec/spec.wit` defines the record types of a system specification independently of adapter operations. The package is data only: one `types` interface with no function and no world. A consumer imports `emery:spec/types@0.1.0` into its own world and binds no adapter or store operation.

It declares `requirement` (with its `scenario`s), `decision`, `contract` (its definition held inline as Markdown text), and `specification`, which carries all three as ordered lists. The [adapter reference](../docs/reference/adapters.md#shared-specification-records-emeryspec) lists each record's fields.

The `target` interface of `emery:adapter` imports `requirement`, `decision`, `contract` and `specification` from it, so a target adapter receives the records the engine commits under `spec/`. The `source` interface uses none of them.

Rust bindings of a data-only interface need `generate_unused_types: true`, since no function of the consumer's world uses the records. The `emery-adapter` crate generates them once as `emery_adapter::spec`, which `emery-sdk` re-exports as `emery_sdk::spec`. The adapter bindings read both directories and map `emery:spec/types` onto those records (`with:`), so one Rust type represents each record in the engine, the SDK and the assignment. Each record's JSON fields carry its WIT field names, and an unknown field is refused.

## Change requests (`emery:change`)

`change/change.wit` defines a request to change one target's system specification (`types`) and the host interface that saves it (`store`). The `imports` world brings both into the engine guest. `types` imports `specification` from `emery:spec/types@0.1.0`, so it resolves beside `spec/spec.wit`. Neither adapter world imports the change store.

- **`request`:** The target, the commit the request was opened or last reconciled against (`authored-at`), a title, the author's intent, two affected sets, work items and citations.
- **The two affected sets:** `base` holds the original of each record the request changes or retires, under its permanent ID, as Git held it when the record first entered the request. `proposed` holds each replacement under the same ID, and each addition under a placeholder (`REQ-NEW-1`, `ADR-NEW-1`, `CON-NEW-1`), numbered from 1 to 4294967295 with no leading zero. Every record travels whole. A record outside both sets is untouched. Additions, changes and retirements are derived by kind and ID, never stored.
- **`work-item`:** An ID, title, description and the IDs of the records the item groups. Several items may name one record.
- **`citation`:** A claim behind one record. It explains and binds nothing.

The engine binds the package once as `emery_engine::change`, natively and on `wasm32`, mapping `emery:spec/types` onto `emery_adapter::spec` (`with:`). JSON fields carry the WIT names, and an unknown field is refused. The engine checks what WIT cannot express, such as permanent originals, placeholder kinds and record references. It reports the operations no work item names.

A request has a digest, encoded as the `request` docs in `change.wit` state. The engine computes it from the typed request, so it is the same whatever stored the request. It is not the proposal ID, which binds a target, a base commit and a complete specification. The engine resolves a request against what is current for its target into that complete specification; [the specification lifecycle](../docs/explanation/revision-lifecycle.md#resolving-a-change-request) explains how.

The engine opens a `store` resource by name, with a remote store's destination and an `access`: `read`, `edit` or `deliver`. `edit` and `deliver` carry the operator's confirmation of a remote destination. A remote store writes only to a destination whose resolved `confirmation` the run passed; otherwise it answers `unconfirmed`, naming the destination and who can see it. `create` assigns a positive number. `read` returns the whole request with its number, digest, state and opaque version. `list` pages through open requests for one target in number order. Pass the returned cursor with the same target for the next page. `create` also takes `milestone-of`, the change a request was opened from as a milestone, and the `entry` carries it, outside the request and its digest, through every later version. `milestones` lists the changes opened from one, in any state, in number order. A store that keeps no milestones, such as GitHub's issues for now, refuses a link as `invalid` and lists none.

Editing, abandoning or completing an open request requires its current version. Each mutation advances the version, even an edit that restores earlier content. A completed or abandoned request stays readable but cannot be edited or built.

Explicit reconciliation requires `conditional-update`: the store must prevent an update over a version that moved. Only a successful save replaces stale originals and advances `authored-at`. The local store supports this; GitHub does not.

If the reply to `complete` is lost, repeat the call with the same change number, request digest, approved proposal ID and verified commit. Use either the version supplied to `complete` or the resulting version. Both retries succeed without another write. An older version or a different delivery returns `conflict`.

A store with no conditional write, such as GitHub's issues, finds a competing edit rather than prevents one. It answers `uncertain` when it cannot tell whether a write landed, distinct from `interrupted`, which promises nothing was published, and `overwritten`, naming the `intervening` event, when a write landed over another hand's edit. `too-large` reports its `size` in the store's own unit: bytes of compact request JSON, or characters of the text written.

See [the storage boundary](../docs/reference/deployment-profiles.md#the-storage-boundary) for local and GitHub persistence and failure semantics.

## A target adapter's toolchain (`emery:toolchain`)

`toolchain/toolchain.wit` defines one interface, `runner`, and the `imports` world a target adapter imports it through. Neither adapter world names it: `emery-sdk` binds it on its own, so only an adapter that runs a program imports it, and the engine never calls it.

- **`run(command) -> result<exit, error>`:** Runs one `program` with its `args` in the root of the tree lent to the calling target adapter's build or verification, held to `timeout-ms`. It returns the exit `code` and up to the last 64 KiB of the first 16 MiB captured from each of `stdout` and `stderr`, with `truncated` set when either was cut.
- **`grant`:** What the program reaches beyond the tree, shaped as a model turn's worker grant: `egress` hosts, `read` roots beneath the operator's home, and `env` variables. The SDK sends the union of the adapter's `metadata().grants`.
- **`error`:** `denied` for a call with no build or verification lend or a grant the sandbox refuses, `invalid` for a malformed entry or timeout, `timed-out`, `unavailable` where the host cannot confine a program, and `other`.

The native host is `crates/toolchain-host`; [what an adapter's program may reach](../docs/reference/deployment-profiles.md#what-an-adapters-program-may-reach) lists its admission rules.

## Versions

`emery:adapter` and `emery:spec` each carry their own package version, independent of Emery's.

- Raise a package's version with each change merged to `main` that alters a type or function an adapter binds, not once per release. Under 0.x a breaking change raises the minor version (`0.1.0` to `0.2.0`).
- A change to `emery:spec` raises both packages, because the `target` interface imports its records.
- An edit that changes only docs raises neither.
- `emery:change` has no such rule: only the engine guest and the native host bind it, and both are built from one tree.

Before any call, Emery reads the version from the axis interface a loaded adapter exports, such as `emery:adapter/target@0.1.0`, and requires it exactly. An adapter exporting another version is refused with `unsupported-version`. The message names both versions and says which is older. The hint says to update or rebuild an older adapter, or to update Emery for a newer one.

---

## Publishing

Publishing is manual. `emery:change` is internal to the engine and host and is not published. `emery:adapter` imports `emery:spec`, so publish `emery:spec` first, at the version `emery.wit` imports. Registry versions are immutable: always bump the `package` declaration of a changed package first, and never overwrite an existing version.

1. Install [`wkg`](https://github.com/bytecodealliance/wasm-pkg-tools) and configure the `emery` namespace in `~/.config/wasm-pkg/config.toml` with a GitHub token that has `packages: write` permission:

```toml
# ~/.config/wasm-pkg/config.toml
[namespace_registries]
emery = "augentic.io"

[registry."augentic.io".oci]
auth = { username = "<github-user>", password = "<token>" }
```

2. From the repository root, build and publish `emery:spec`, then `emery:adapter`, which resolves its import from the registry:

```bash
wkg wit build --wit-dir wit/spec --output emery-spec.wasm
wkg publish emery-spec.wasm --package emery:spec@<ver>
wkg wit build --wit-dir wit --output emery-adapter.wasm
wkg publish emery-adapter.wasm --package emery:adapter@<ver>
```

---

## Consuming

Pulling a published WIT package requires no authentication:

```bash
wkg get emery:adapter@<semver> --format wit --output emery.wit
wkg get emery:spec@<semver> --format wit --output spec/spec.wit
```

### `wkg` registry resolution

The `emery` namespace maps to `augentic.io`, whose `/.well-known/wasm-pkg/registry.json` endpoint resolves packages to the backing Open Container Initiative (OCI) registry on GitHub Container Registry (`ghcr.io/augentic`).

See the Bytecode Alliance guide on [Composing and Distributing](https://component-model.bytecodealliance.org/composing-and-distributing/distributing.html) for background on `wasm-pkg` registries.
