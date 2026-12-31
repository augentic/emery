# Adapters

This page is the reference for how Emery names, stores, resolves, and verifies WebAssembly (Wasm) source and target adapters. It is for developers configuring adapters in `emery.toml` or managing the local `~/.emery/adapters` package store.

## Contents

- [Package reference syntax](#package-reference-syntax)
- [The local adapter store (`~/.emery/adapters`)](#the-local-adapter-store-emeryadapters)
- [Resolution order and registry routing](#resolution-order-and-registry-routing)
  - [Installing third-party or offline adapters](#installing-third-party-or-offline-adapters)
- [Source adapters vs. target adapters](#source-adapters-vs-target-adapters)
  - [Source adapter contract (`emery:adapter/source`)](#source-adapter-contract-emeryadaptersource)
  - [Target adapter contract (`emery:adapter/target`)](#target-adapter-contract-emeryadaptertarget)
  - [Recorded examples](#recorded-examples)
    - [Example files](#example-files)
- [Shared specification records (`emery:spec`)](#shared-specification-records-emeryspec)
- [W^X separation between store and project](#wx-separation-between-store-and-project)
- [Refusals at a glance](#refusals-at-a-glance)
- [See also](#see-also)

---

## Package reference syntax

Every adapter in Emery—whether passed on the command line or declared in [`emery.toml`](config.md)—must be an exact package reference in the form:

```text
<namespace>:<name>@<version>
```

For example:

- First-party source adapters: `emery:intent@0.12.0`, `emery:documentation@0.12.0`, `emery:typescript@0.12.0`, `emery:python@0.12.0`
- First-party target adapters: `emery:node@0.12.0`, `emery:omnia@0.12.0`
- Local development or third-party adapters: `emery:typescript@0.13.0-dev`, `acme:ledger@2.1.0`

Emery does not support bare names (`typescript`), unversioned references (`emery:typescript`), floating tags (`@latest`), or file paths (`./adapter.wasm`). Any non-conforming reference is rejected before loading with `adapter-reference` / `bad_request` (exit `1`).

In `emery.toml`, you can optionally pair an `adapter` with `digest = "sha256:<64-hex>"` to pin the exact SHA-256 content hash of the `.wasm` file.

---

## The local adapter store (`~/.emery/adapters`)

Emery stores all adapter releases flat inside a single directory on the host machine: `~/.emery/adapters`.

Each release is stored as a single raw `.wasm` file where the namespace and package name are joined by an underscore (`_`):

```text
~/.emery/adapters/
  emery_documentation@0.12.0.wasm
  emery_typescript@0.12.0.wasm
  emery_typescript@0.13.0-dev.wasm
  acme_ledger@2.1.0.wasm
```

Key store invariants:

- **One invertible filename convention:** `<namespace>_<name>@<version>.wasm` is the exact filename `wkg get <reference> -o ~/.emery/adapters/` writes. Files named any other way or placed in subdirectories are ignored.
- **Immutable once stored:** If `~/.emery/adapters/<namespace>_<name>@<version>.wasm` exists on disk, Emery reads it directly without contacting any network registry. To force a fresh download or update a custom `-dev` build, overwrite or remove the file in `~/.emery/adapters/`.
- **Raw Wasm only:** The loader accepts only uncompiled `.wasm` WebAssembly components. Precompiled `.cwasm` files are rejected with `invalid` (exit `3`), even if a `digest` pin matches.

---

## Resolution order and registry routing

When a command needs an adapter `namespace:name@version`, the host loader (`omnia:plugins/loader`) resolves it in two steps:

1. **Local store check:** Looks for `~/.emery/adapters/<namespace>_<name>@<version>.wasm`. If present, verifies its `digest` (if pinned) and loads the file with zero network traffic.
2. **Registry fetch (`emery` namespace only):** If the file is not in the store, the loader checks its compiled-in registry routing table:
   - The `emery` namespace routes to `augentic.io` (compiled into `src/wasm-pkg.toml`; `~/.emery/wasm-pkg.toml` is never read). The loader fetches the release, verifies the registry digest, writes the file to `~/.emery/adapters/`, and loads it.
   - Any namespace other than `emery` has no compiled-in route and fails immediately with `refused` (exit `1`) if missing from `~/.emery/adapters/`.

### Installing third-party or offline adapters

To use an adapter under a custom namespace (such as `acme:ledger@2.1.0`) or to pre-populate `~/.emery/adapters` for offline/air-gapped environments, fetch or copy the `.wasm` file into `~/.emery/adapters/`:

```bash
mkdir -p ~/.emery/adapters

# Fetch from a registry configured in ~/.config/wasm-pkg/config.toml:
wkg get acme:ledger@2.1.0 -o ~/.emery/adapters/

# Or copy a locally built component directly:
cp target/wasm32-wasip3/release/emery_typescript.wasm \
  ~/.emery/adapters/emery_typescript@0.13.0-dev.wasm
```

---

## Source adapters vs. target adapters

Every adapter is a `wasm32-wasip3` component implementing one of the two worlds in the `emery:adapter` WebAssembly Interface Types (WIT) package (`wit/emery.wit`). Before dispatching any call, Emery verifies that the loaded component exports the interface required by the command (`Axis::require`), at the exact `emery:adapter` version this `emery` binds. A component exporting that interface at another version is refused with `unsupported-version`, naming both versions and which is older. [Which changes raise the version](https://github.com/augentic/emery/blob/main/wit/README.md#versions).

### Source adapter contract (`emery:adapter/source`)

Used by [`emery change`](cli/change.md):

| Export | Purpose |
| --- | --- |
| `metadata() -> SourceMetadata` | Returns the adapter's name, version, `emery-version` compatibility pin, and source `kind` (`intent`, `documentation`, or `behaviour`), which sets its default authority rank (`1`, `2`, or `3`). |
| `extract(input: SourceInput) -> result<Evidence, Error>` | Inspects the read-only workspace directory or inline description text and returns an `Evidence` document of [typed claims](../explanation/synthesis-and-authority.md#typed-claim-kinds). |

An `endpoint` carries exactly one inbound `route` or `message`. It records what the source handles and binds nothing.

A `contract` carries an `id`, the required definition in `content` and a list of distinct requirement claim IDs in `requirements` (`[]` for system-wide). It cannot carry a `route` or `message`. The content cannot be blank or consist solely of a URL. The gate treats content as a URL when it is a single URI, internationalised forms included, with an authority (`https://host/…`) or the scheme `mailto:`, `urn:`, `tel:` or `data:`; a compact definition such as `HH:mm:ss` is content. The SDK checks the text against the cited UTF-8 file or inline value without changing whitespace, and accepts a `\r\n` line ending copied as `\n`. `emery change` proposes a contract from each one: it adds a contract or revises the one it states, with the content copied and the covered IDs resolved to requirement IDs.

### Target adapter contract (`emery:adapter/target`)

Used by [`emery build`](cli/build.md):

| Export / Task | Purpose |
| --- | --- |
| `metadata() -> TargetMetadata` | Returns the adapter's `emery-version` compatibility pin. |
| `run(..., Task::Init)` | Runs once before a new target's first build, in the working copy the build then runs in, cut at the first commit `emery change` made with an empty specification. Deterministically scaffolds missing project layout files with `create_new` (no model turn) and returns `Outcome::Initialised`. |
| `run(..., Task::Build { assignment, failures })` | Runs in a tree the build claims under `.emery/vcs/worktrees/`: a working copy cut at the proposal's base, which `Assignment::base` names for every target, a new one included. `failures` is empty on a first build. After a verdict that does not pass, the engine builds once more in a fresh tree at the base holding every path the failed build changed, and `failures` holds that verdict's checks that did not pass and each record no check judged (`Failure`), with the contract a missing check had to name or the recorded example it had to replay. The `Assignment` carries each requirement, decision, or contract the proposal adds, changes, or retires — the old record beside each change and retirement — the records the build keeps (on any build every untouched requirement, on a first build every untouched record, and every decision where a definition is added, changed, or retired), and the proposed specification whole as one `emery:spec` `specification` record. A check, a failure, and a repair name a requirement's scenario by its `scenario-id` (`SCN-NNN`), never its position; a check naming one its requirement does not hold is refused. A contract's definition binds exactly; a detail no contract or decision fixes is the adapter's to choose, and an obligation it cannot tell or satisfy is left out of `covered`. Implements the assignment, never under `spec/`, and returns `Outcome::Built(Report)` (`covered` record IDs and `written` file paths). |
| `run(..., Task::Verify(Assignment))` | Runs over a clean working copy of the candidate commit the engine made of the build and the proposed specification, which it may not change. Runs the checks the assignment needs and returns `Outcome::Verified(Verdict)`: one `check` per check, naming the record and scenario it judges, the `contracts` it shows that requirement honours, how it ended (`passed`, `failed`, `skipped`, or `unsupported`), and its `provenance`: `code` where the adapter's code decided it, `model` where a model read the tree. A scenario `Assignment::judged` lists against a contract needs a check naming it, with an expectation taken from the definition, never the code; a contract the adapter cannot test itself takes an `unsupported` check whose `output` names what it cannot check, which stands only when that output is not blank and every scenario judged against that contract has a passing check naming it. A check naming a contract that does not apply to its requirement is refused. Each [recorded example](#recorded-examples) `Assignment::judged` lists needs one replay: a check naming the requirement as `obligation` and the example as `example`, with no `scenario` and no `contracts`, decided by the adapter's code; a replay marked `model` fails. A check citing an example any other way is refused. The engine decides whether the verdict passes. |

### Recorded examples

A contract whose content's first fence has an info string starting with `emery-example` is reserved for a recorded example, which a target adapter replays when it verifies an [`emery build`](cli/build.md) ([why](../explanation/builds.md#recorded-examples)). Version 1 is the content below and nothing else: one fence with the info string `emery-example/1`, holding one JSON object. The contract names exactly one requirement. Anything else reserved is refused, never read as a definition. In Rust, `Contract::example` reads it as `emery_sdk::spec::Example`.

````markdown
```emery-example/1
{"given": {"records": [{"store": "orders", "key": "owner", "value": [{"id": "a"}, {"id": "b"}]}]},
 "when": {"request": {"method": "GET", "path": "/orders/export/json", "headers": {"x-test-operator": "owner"}}},
 "then": {"response": {"status": 200, "body": {"orders": [{"id": "a"}, {"id": "b"}], "orderCount": 2}}}}
```
````

| Field | Holds |
| --- | --- |
| `given.records` | Optional. Each record stored before the stimulus: `store`, `key`, and the JSON `value`. |
| `given.http` | Optional. Each upstream reply the service may receive: `method` (one nonempty word of uppercase ASCII letters), an absolute `http` or `https` `url`, and `response` (`status`, optional `headers`, optional JSON `body`). One method and URL appear at most once. |
| `when` | Exactly one of `request` (`method` is one nonempty word of uppercase ASCII letters, `path` led by `/`, optional `headers`, optional JSON `body`) or `message` (`topic`, JSON `payload`). |
| `then.response` | The reply: `status`, optional `headers`, optional JSON `body`. Required for a request, refused for a message. |
| `then.records` | Optional. Each record that must be stored afterwards. |
| `then.messages` | Optional. When present, the exact ordered list of messages sent, each `topic` and `payload`; `[]` means none. |

Values compare as JSON. A `body` of `null` means the JSON value `null`, not an omitted body. Header names compare case-insensitively, a header named twice is refused, and a header the reply carries that the example does not name is no mismatch. An unknown field is refused.

A target adapter answers each request the service sends to a recorded method and URL with its reply, as often as it is sent, and contacts no network. A request with no recorded reply leaves the replay `skipped`, with a reason naming the request.

Version 1 describes only what crosses the service's boundary. Generated values such as fresh IDs or timestamps, bodies that are not JSON, and sequences of exchanges are outside it. A new kind of exchange is added only when a delivery is blocked without it.

#### Example files

[`emery change <number> --example <file>`](cli/change.md#numbered-changes) adds examples to an open change with no source adapter and no model turn. An example file is a nonempty JSON array. Each entry gives `requirement`, `name`, `description` and `example`, the version 1 object kept as written. An unknown field is refused.

```json
[
  {
    "requirement": "REQ-002",
    "name": "Two orders exported",
    "description": "The owner exports both visible orders.",
    "example": {"when": {"request": {"method": "GET", "path": "/orders/export/json"}},
                "then": {"response": {"status": 200, "body": {"orderCount": 2}}}}
  }
]
```

| Field | Holds |
| --- | --- |
| `requirement` | A requirement the current specification holds (`REQ-NNN`), or a placeholder the change adds (`REQ-NEW-1`). It must stand once the change applies, so one the change retires is refused. |
| `name`, `description` | The contract's name and description. Neither may be blank. |
| `example` | One version 1 example object. Its bytes become the fence's body unchanged, so its layout and key order are kept. |

Each entry is added as a contract under a placeholder above the change's own (`CON-NEW-1`), naming its one requirement. Its content is one `emery-example/1` fence holding `example`. A file that is not such an array, a malformed example, or a requirement that does not stand refuses the run with `proposal-unresolved`. The message names every entry at fault, and nothing is saved.

---

## Shared specification records (`emery:spec`)

The `emery:spec` WIT package (`wit/spec/spec.wit`) defines the record types of a [system specification](../glossary.md#system-specification) independently of adapter operations. It is data only: one `types` interface with no function and no world, which a consumer imports into its own world. The `emery:adapter` target interface imports it for the assignment, so a target adapter receives these records as they are committed. A vendored copy of `emery.wit` therefore needs `spec/spec.wit` beside it.

| Type | Fields |
| --- | --- |
| `requirement-id`, `scenario-id`, `decision-id`, `contract-id` | Strings: `REQ-001`, `SCN-001`, `ADR-001`, and `CON-001`. A `scenario-id` is unique within its requirement alone. |
| `scenario` | `id` (a `scenario-id`), `name`, `given` (zero or more conditions), `when` (one action), `then` (one or more outcomes). |
| `requirement` | `id` (a `requirement-id`), `subject`, `statement`, `scenarios` (one or more). |
| `decision` | `id` (a `decision-id`), `title`, `context`, `decision` (the choice), `consequences` (zero or more). |
| `contract` | `id` (a `contract-id`), `name`, `description`, `requirements` (the `requirement-id`s it applies to; empty means system-wide), `content` (the definition, held inline as verbatim Markdown text). |
| `specification` | `requirements`, `decisions`, and `contracts`, each an ordered list that may be empty. One type carries a whole specification and the records a change affects. In such a subset, a contract may name a requirement the subset does not carry. |

A requirement carries no trigger and names no contract. A decision names no requirement. Rules WIT cannot express, such as the identifier formats and the lists that need at least one entry, are the consumer's to check.

In Rust, the records are `emery_sdk::spec` (from `emery_adapter::spec`). In JSON, each field carries its WIT name, and a record with an unknown field is refused.

---

## W^X separation between store and project

Emery enforces a strict Write XOR Execute (W^X) boundary:

- The project directory (`.`) is mounted writable for `.emery/storage/` and `.emery/vcs/` worktrees, and is **never** used to load executable WebAssembly components.
- The adapter store (`~/.emery/adapters`) is read by the host loader only and is **never** mounted into any guest or model worker.
- Running `emery` directly from `$HOME` (which would place `~/.emery/adapters` inside the writable `.` mount) is refused at startup.

See [Security, sandboxing, and gates](../explanation/security-and-sandbox.md#1-wx-separation-project-mount-vs-adapter-store).

---

## Refusals at a glance

| Condition | Error code | Exit | Recovery |
| --- | --- | --- | --- |
| Reference is missing namespace or `@<semver>` (or is a file path / `@latest`) | `adapter-reference` / `bad_request` | `1` | Use `namespace:name@version` syntax. |
| Two different versions of the same package in one run, or one version pinned to two different digests | `bad_request` | `1` | Align all entries of that package to one version and digest in `emery.toml`. |
| Component exports the wrong axis (for example, a source adapter passed to `emery build`) | `bad_request` | `1` | Pass a source adapter to `change` and a target adapter to `build`. |
| Non-`emery` namespace missing from `~/.emery/adapters` (or wrong store filename) | `not-found` | `3` | Run `wkg get <reference> -o ~/.emery/adapters/` or copy the file to the exact `<namespace>_<name>@<version>.wasm` name. |
| Stored or fetched bytes do not match `digest` in `emery.toml` | `refused` | `1` | Verify the `digest` value or replace the file in `~/.emery/adapters/`. |
| Stored or fetched file is precompiled (`.cwasm`) or has a mismatched WIT signature | `invalid` | `3` | Replace with a raw `.wasm` component built against the current WIT contract. |
| Two incompatible `digest` pins for the same package in one run | `conflict` | `5` | Align every `[[source]]` / `[target]` entry to one digest. |
| Component exports its axis interface at another `emery:adapter` version than the installed `emery` binds | `unsupported-version` | `1` | For an adapter built for an older contract, name a release built for this `emery`'s contract, or rebuild it against the `emery-sdk` this `emery` ships. For a newer one, upgrade `emery`. |
| Adapter's `emery-version` is newer than the installed `emery` binary | `unsupported-version` | `1` | Upgrade `emery` (`brew upgrade emery` or `cargo install`). |
| Registry (`augentic.io`) is unreachable or version is unpublished | `unavailable` | `4` | Check network and version number, or place the `.wasm` file in `~/.emery/adapters/`. |

---

## See also

- [Configuration (`emery.toml`)](config.md) — configuring `[[source]]` and `[target]` adapters and `digest` pins.
- [Deployment profiles](deployment-profiles.md) — host plugin loader configuration and worker grants.
- [Security, sandboxing, and gates](../explanation/security-and-sandbox.md) — W^X enforcement and worker confinement.
