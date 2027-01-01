# Deployment profiles

This page is the reference for how the `emery` runtime binds WebAssembly System Interface (WASI) storage, version control, filesystem mounts, and model worker sandboxes, and how custom host deployments can swap those backings. It is for platform engineers and operators deploying or embedding Emery.

## Contents

- [Host capability bindings](#host-capability-bindings)
- [The storage boundary](#the-storage-boundary)
- [The shipped profile: local filesystem and Git](#the-shipped-profile-local-filesystem-and-git)
  - [Filesystem mounts and W^X policy](#filesystem-mounts-and-wx-policy)
  - [Directory layout under `.emery/`](#directory-layout-under-emery)
  - [What each guest may reach](#what-each-guest-may-reach)
- [What a build's worker may reach](#what-a-builds-worker-may-reach)
- [What an adapter's program may reach](#what-an-adapters-program-may-reach)
- [Environment variables](#environment-variables)
  - [Shipped binary (`emery`)](#shipped-binary-emery)
  - [Local-model development binary (`emery-dev`, `--features genai`)](#local-model-development-binary-emery-dev---features-genai)
- [Alternative and remote backings](#alternative-and-remote-backings)
- [See also](#see-also)

---

## Host capability bindings

A deployment profile is defined by a single `omnia::runtime!` macro invocation (in [`src/main.rs`](../../src/main.rs) for the shipped binary). It binds the engine guest's capability imports and declares filesystem mounts without changing any engine crate code.

| Capability | Guest API (`emery-engine`) | Shipped host implementation (`src/main.rs`) |
| --- | --- | --- |
| Key-value store (`wasi:keyvalue`) | `omnia_sdk::StateStore` | `omnia_filesystem::Client` at `.emery/storage/keyvalue/` |
| Blob store (`wasi:blobstore`) | `omnia_sdk::BlobStore` | `omnia_filesystem::Client` at `.emery/storage/blobstore/` |
| Change store (`emery:change/store`) | `emery_engine::change::Store` | `WasiChange` opens `emery-change-local` over the filesystem key-value and blob stores. |
| Version control (`omnia:vcs`) | `omnia_sdk::Vcs` | `omnia_git::Client` (invokes host `git` subprocesses) |
| Plugin loader (`omnia:plugins/loader`) | `omnia_sdk::Plugins` | Host Wasmtime loader reading `~/.emery/adapters` and routing `emery` -> `augentic.io` |
| Language model (`omnia:model`) | `omnia_sdk::Model` | `omnia_cursor::Client`, or with `--features genai` the backend `EMERY_MODEL` names (`omnia_genai::Client` by default) |
| Project filesystem (`wasi:filesystem`) | `emery_engine::Files` | Preopened `.` directory via `std::fs` no-follow helpers |
| Directory lending (`omnia:mounts`) | `omnia_sdk::mounts` | `omnia_wasi_mounts::WasiMounts` lends one call's working copy to the target adapter it calls |
| Toolchain runner (`emery:toolchain/runner`) | none: a target adapter's, through `emery_sdk::target::BuildContext::run` and `VerifyContext::run` | `emery_toolchain_host::WasiToolchain` runs one program in a build's or verification's lend, in the kernel sandbox ([what an adapter's program may reach](#what-an-adapters-program-may-reach)) |

---

## The storage boundary

The engine keeps its own state only in the [change store](config.md#the-change-table). The shipped `local` store keeps it under the storage root with fixed, deployment-neutral identifiers:

| Surface | Capability | Container / Bucket | Key / Object name | Description |
| --- | --- | --- | --- | --- |
| Change counter | `StateStore` | default bucket | `change-number` | Store-wide counter that hands out each new change its number. Never reset. |
| Change pointer | `StateStore` | default bucket | `change.<number>` | The digest of the change's current version. Replaced only by a conditional write over the version a run observed. |
| Change versions | `BlobStore` | `changes` | `<number>/<digest>` | Each immutable version of a change: its state, the whole request, and for a milestone the number of the change it was opened from. |

Reading, listing and opening the store write nothing; the first save creates the `changes` container. The host writes the whole version before replacing the pointer conditionally. A competing edit or interrupted write can leave an unreferenced blob, never a partially visible request. A failed creation can leave a gap in the numbers.

A store keeps, beside a request and outside its digest, the number of the change it was opened from as a milestone. The `local` store keeps the link in each version, so a refinement keeps it, and reads a version written before milestones as having none. Listing the milestones of one change leaves out any change the store cannot read whole, so one damaged change never stops another from being read. A version that holds a milestone link cannot be read by an Emery built before milestones, which reports it as incomplete, so do not run an older Emery over a store a newer one has written. The `github` store refuses to open a milestone.

The engine lists open requests by target. Editing, abandoning or completing one requires its observed version. Every mutation advances the version, even an edit restoring earlier content. Completed and abandoned requests remain readable but cannot be edited or built.

If the reply to a completion is lost, the engine can retry the same delivery without reading the request again. The store accepts the version immediately before or after completion without another write. An older version or a different delivery conflicts.

Reading an unknown number returns `not-found`. Missing or inconsistent data behind a pointer returns `incomplete`. An `interrupted` save can be retried with the observed version. On `conflict`, read the request again before editing. `too-large` reports the actual and maximum counts and their unit, bytes for the local store. The store does not fall back to another backend on `denied` or `unavailable`.

The `github` store keeps each request in an issue of the repository `[change] repository` names, and only its journal under the storage root:

| Surface | Capability | Container / Bucket | Key / Object name | Description |
| --- | --- | --- | --- | --- |
| Write journal | `StateStore` | default bucket | `github.<repository-id>.<digest>` | One write to the repository's issues, recorded before it is sent and cleared once GitHub's history settles it. |

Its version of a change names the issue's newest body edit and its newest close, reopen or rename. Besides the failures above, it reports `unconfirmed` for a destination the operator has not confirmed, `uncertain` for a write the history cannot show, and `overwritten` for one that landed over another hand's edit or event. Its `too-large` counts the issue body's characters, at most 65,536, an open change's as it would stand completed by the longest delivery. A completion records the delivery in the request and closes the issue, and is written only with the operator's confirmation, as an edit is. The shipped runtime opens it to read alone, so it refuses a build of a change it keeps. See [Keep change requests in GitHub Issues](../how-to/review-on-github.md).

> [!NOTE]
> A target's specification does **not** live in `.emery/storage/`. What is current lives in the target Git repository under `spec/` on the target's result branch `emery/<target>`. Nothing in `.emery/storage/` decides it.

---

## The shipped profile: local filesystem and Git

### Filesystem mounts and W^X policy

The shipped `src/main.rs` profile configures one guest mount, writable by the engine alone, and one host-only adapter store under a strict Write XOR Execute (W^X) rule:

| Location | Host path | Access | Purpose |
| --- | --- | --- | --- |
| Project mount (`.`) | Current working directory | Writable by the engine guest, read-only to every adapter ([what each guest may reach](#what-each-guest-may-reach)) | Reading workspace sources and managing `.emery/storage/` and `.emery/vcs/`. |
| Working copy lend (`workspace`, or `init` to an init) | `.emery/vcs/worktrees/<target>.<n>` | Writable by the one target adapter it is lent to, for one call | The tree a target adapter initialises, builds or verifies in. |
| Adapter store | `~/.emery/adapters` | Host-only (unmounted) | Loading `.wasm` adapter components. Unreachable by guests and model workers. |

If you invoke `emery` from `$HOME` itself, the runtime refuses to start because `~/.emery/adapters` would sit inside the writable `.` mount.

### Directory layout under `.emery/`

All local state created by Emery inside your project directory sits under `.emery/` (which should be listed in your `.gitignore`):

| Path | Lifecycle | Purpose |
| --- | --- | --- |
| `.emery/storage/` | Persistent state | Deleting it loses all locally saved changes, including completed and abandoned ones. What is current in Git is unchanged. |
| `.emery/vcs/repos/<key>` | Persistent cache | Bare/cached Git clones for remote `[[source]] repository` URLs (keyed by normalized URL hash). |
| `.emery/vcs/repos/<name>` | Persistent repo | Target Git repository when `[target] repository` is a URL clone or omitted (engine-managed repo). When omitted, this directory holds the target's specification and its result branch—do not delete it unless you want to discard them. |
| `.emery/vcs/reads/<stem>.<n>` | Per-read worktree | Each copy claims the lowest free `n`. `revision` reads a specification at a selected commit and `source-<name>` reads a repository source at its configured `revision`. Only the run that claimed the worktree attempts to remove it, on success or error. [Historical ID discovery](../explanation/revision-lifecycle.md#record-identity) reads Git directly and creates no worktree. |
| `.emery/vcs/worktrees/<target>.<n>` | Ephemeral worktree | The tree one build claims for itself, `n` the lowest free: a Git worktree of the target's repository cut at the proposal's base. Removed by its own run when the verification passes; kept on disk for inspection when anything fails, and never removed or reused by another run. |

An interrupted run can leave a read worktree and its Git registration behind.
Later runs skip it because they cannot tell whether another reader is still using it.
Once all Emery runs in the project have stopped, `git worktree list` in the owning target or source repository shows its registered worktrees.
For a confirmed abandoned copy under `.emery/vcs/reads/`, `git worktree remove <absolute-path>` in that repository removes both the copy and its registration.

### What each guest may reach

The shipped profile compiles in one grant table for the engine guest and one, `[plugins.grants]`, for every adapter it loads. An adapter runs within both.

| Grant | Engine guest | Adapters |
| --- | --- | --- |
| Mounts | `.`, writable | `.`, read-only, for the tree a source adapter reads; a target call is lent its working copy |
| Hosts | `*`, for a `repository` cloned from any host | `*`, for the egress a target adapter's worker grant names |
| Guests | `*`, since an adapter is any package the project names | none |
| Interfaces | `wasi:cli`, `wasi:clocks`, `wasi:random`, `wasi:filesystem`, `wasi:io`, `omnia:otel`, `omnia:keyvalue`, `omnia:blobstore`, `omnia:vcs`, `omnia:plugins`, `omnia:model`, `omnia:mounts`, `emery:adapter`, `emery:change`, `emery:toolchain` | `wasi:cli`, `wasi:clocks`, `wasi:random`, `wasi:filesystem`, `wasi:io`, `omnia:otel`, `omnia:model`, `emery:adapter`, `emery:toolchain` |

The engine holds `emery:toolchain` only so its adapters may: it is lent no tree, so the host runs no program for it.

Three consequences follow:

- No adapter writes the project directory, `.git/` and `.emery/` included. A mount grant is read-only unless it asks for write, and only the engine's asks. The engine lends each target adapter call (an init, each build attempt and each verification attempt) that call's working copy, writable, and the lend ends when the call returns: a build or a verification as the preopen `workspace`, an init as `init`. A verification is lent its own fresh copy of the candidate. A source adapter and a `metadata` call are lent nothing. An adapter is still trusted as the package and digest the project names.
- A host pattern matches host names alone. A `repository` URL whose host is an IP address is refused before anything connects.
- `omnia-git` holds every local address a clone or fetch dials to the guest's mounts. A local `repository` (a path or a `file://` URL) must lie beneath the project directory. One outside it is refused, and the error carries the backend's reason.

---

## What a build's worker may reach

Every model completion worker (`cursor-sdk-bridge` under the default `omnia-cursor` backend, or `sh -c` under `--features genai`) runs inside an OS kernel sandbox (`omnia-confine`: Seatbelt on macOS, Landlock + seccomp on Linux).

1. **Compiled-in shell roots:** `src/main.rs` compiles in `shell_roots: [".emery/vcs/worktrees"]` (`CURSOR_SHELL_ROOTS` in the environment is ignored). Only `Task::Build` and `Task::Verify` turns run inside this directory and receive the `shell` tool; source extraction and survey turns have no shell or file-write tools. Read worktrees stand under `.emery/vcs/reads/`, outside the shell root, so no build or verify shell reaches them.
2. **Writable scope:** A worker can write only to its lent worktree and a private per-turn scratch directory that replaces `HOME` and `TMPDIR`. A verify turn carries no write tool, and what its shell changes in the tree refuses its verdict.
3. **Target adapter worker grants (`TargetAdapter::metadata().grants`):** Each target adapter declares the exact registry hosts, read-only `~/` toolchain paths, and environment variables its toolchain requires:

| Target adapter | Egress hosts (via loopback proxy) | Read-only `~/` roots (granted if present on host) | Environment variables |
| --- | --- | --- | --- |
| `emery:node` | `registry.npmjs.org` | `~/.nvm/versions/node`, `~/.volta`, `~/.local/share/fnm` | `VOLTA_HOME=~/.volta` |
| `emery:omnia` | `index.crates.io`, `static.crates.io` | `~/.rustup`, `~/.cargo/bin` | `RUSTUP_HOME=~/.rustup` |

Any grant requesting a path outside `~/`, overlapping a credential directory (`~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.kube`, `~/.docker`, `~/.config/gh`, `~/.config/gcloud`, `~/.password-store`, `~/Library/Keychains`), or setting `CURSOR_API_KEY` is rejected with `invalid-request` before the turn starts. For full security details and macOS vs. Linux differences, see [Security, sandboxing, and gates](../explanation/security-and-sandbox.md#3-kernel-confinement-for-model-workers).

## What an adapter's program may reach

A target adapter may run a program of its toolchain with no model turn, through `emery:toolchain`. The host admits it no wider than a model's worker, and runs it in the same kernel sandbox:

1. **The lend:** The adapter's call must hold one lent tree, `workspace`, beneath the compiled-in shell root `.emery/vcs/worktrees`: a build or a verification. An init (`init`), a source adapter and a `metadata` call are refused, as is the engine, which is lent nothing. The program works in that tree's root, which it writes as a build's worker does.
2. **The grant:** The call carries the target adapter's metadata grants, united. The host checks their shape and refuses egress the adapter's plugin grants do not cover. The sandbox refuses credential directories and variables it sets, the loader reads, or that select a repository. The host also refuses `GITHUB_TOKEN` and all names either model backend reserves or inherits explicitly, including provider API keys, Cursor settings and certificate paths. A grant cannot set these names even though the program does not inherit their values.
3. **The environment:** Only `PATH`, `LANG`, `TZ`, `TERM` and `LC_*` pass from the host, beside the sandbox's private `HOME` and `TMPDIR`, its proxy variables, and the grant's variables.
4. **The bounds:** A run has a timeout of 1 ms to one hour. The sandbox captures the first 16 MiB of each stream and discards the rest. The host returns the exit code and up to the last 64 KiB of each capture as UTF-8. It replaces invalid sequences and keeps the resulting text within the same limit. `truncated` is true if either stream was cut. The host logs the program and its exit code, never its output.
5. **No fallback:** Where the kernel sandbox is unavailable, the host refuses the call and runs nothing.

A refusal reaches the adapter as `denied`, `invalid`, `timed-out`, `unavailable` or `other`. The SDK returns a `bad_request` with that code so the engine does not retry the task as an upstream failure.

---

## Environment variables

### Shipped binary (`emery`)

| Variable | Default | Description |
| --- | --- | --- |
| `CURSOR_API_KEY` | *(required)* | API key for the Cursor model backend (`omnia-cursor`). |
| `CURSOR_MODEL` | Backend default | Override the model slug used by `omnia-cursor`. |
| `CURSOR_TIMEOUT_SECS` | Backend default | Wall-clock timeout in seconds for a single model turn. |
| `CURSOR_INACTIVITY_SECS` | Backend default | Inactivity timeout in seconds for a model turn stream. |
| `CURSOR_MAX_AGENTS` | `8` | Maximum concurrent model turns. |
| `CURSOR_MAX_TOOL_CALLS` | `128` | Maximum guest tool calls (`write_files`, `edit_files`, `read_doc`, `list_docs`) per turn before failing with `budget-exhausted`. |
| `EMERY_FORMAT` | `text` | Default CLI output format (`text` or `json`; equivalent to `--format`). |
| `GIT_BINARY` | `git` (on `PATH`) | Path to the host `git` executable used by `omnia-git` (requires Git 2.5+). `omnia-git` runs it inside the kernel boundary, held to the guest's mounts. |
| `GIT_TIMEOUT_SECS` | `600` | Longest one version-control call may take, a wait for a mirror included, before it fails as unavailable. |
| `GIT_MAX_OUTPUT_BYTES` | `268435456` (256 MiB) | Most bytes one `git` process may write to a stream before its call fails as invalid. |
| `GITHUB_TOKEN` | *(none)* | Token the `github` change store sends GitHub, read by the host alone; no guest inherits it. Without one, opening that store is denied. Reading reads each issue's edit history, as writing does. Whether a fine-grained token with Issues read-only access can read it is `[unknown]`; a classic token with the `repo` scope can. The shipped runtime does not write to GitHub. |
| `PACKAGE_TIMEOUT_MS` | `30000` | Longest the loader may take to get an adapter from the store or the registry. |
| `PACKAGE_MAX_BYTES` | `268435456` (256 MiB) | Largest adapter the loader fetches. A larger one is refused while it streams, and nothing is stored. |
| `RUST_LOG` | `info` | Tracing filter when neither `-v` nor `-q` is passed. |

### Local-model development binary (`emery-dev`, `--features genai`)

When compiled with `cargo build --release --features genai`, the binary carries both model backends and connects the one `EMERY_MODEL` names at startup: `omnia-genai` by default, or `omnia-cursor` under `EMERY_MODEL=cursor`. The shipped binary carries Cursor alone and refuses `EMERY_MODEL=genai`.

| Variable | Description |
| --- | --- |
| `EMERY_MODEL` | The model backend: `genai` (the default) or `cursor`, which reads the variables of the shipped binary. |
| `GENAI_MODEL` | Model identifier (bare name for Ollama, or `openai::<name>` for vLLM / OpenAI-compatible servers). |
| `GENAI_ENDPOINT` | Base URL for the local model server. |
| `OPENAI_API_KEY` | API key when using an `openai::<name>` model. |
| `GENAI_MAX_ROUNDS` | Maximum correction rounds per question. |
| `GENAI_MAX_TOOL_CALLS` | Maximum tool calls per completion turn. |
| `GENAI_SHELL_TIMEOUT_SECS` | Per-command timeout in seconds for `sh -c` shell calls. |

---

## Alternative and remote backings

Custom deployments can replace `omnia-filesystem` in the `hosts:` block of `omnia::runtime!` with other clients from `omnia-backends`:

| Backend crate | `wasi:keyvalue` | `wasi:blobstore` | `omnia:vcs` | Default environment variable |
| --- | --- | --- | --- | --- |
| `omnia-filesystem` | Yes | Yes | — | `FILESYSTEM_ROOT` *(ignored when compiled in, as in `emery`)* |
| `omnia-redis` | Yes | — | — | `REDIS_URL` |
| `omnia-nats` | Yes | Yes | — | `NATS_ADDR` |
| `omnia-mongodb` | — | Yes | — | `MONGODB_URL` |
| `omnia-azure-blob` | — | Yes | — | `AZURE_BLOB_ENDPOINT` |
| `omnia-git` | — | — | Yes | `GIT_BINARY` |

Multi-tenant deployments sharing a single backing store can isolate projects by rewriting bucket and container names at the `KeyValueClient` and `BlobStoreClient` boundary (verified by the `multi_project` test in `tests/change.rs`). Note that `omnia-filesystem` forbids `/` inside bucket/container names, so filesystem-backed prefixing must use a single-segment delimiter such as `<project>--changes`.

---

## See also

- [Security, sandboxing, and gates](../explanation/security-and-sandbox.md) — W^X separation, kernel confinement, and pre-commit security gates.
- [Adapters](adapters.md) — adapter package references and `~/.emery/adapters` resolution.
- [`emery build`](cli/build.md) — how builds use worktrees, worker grants, and concurrency limits.
