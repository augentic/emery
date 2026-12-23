# Security, sandboxing, and gates

This page explains Emery's security model, including Write XOR Execute (W^X) separation between your project and the adapter store, WebAssembly guest isolation, kernel sandboxing for model workers, no-follow path guards, and the pre-commit gates that block specification tampering and secret leaks. It is for developers, security reviewers, and platform operators.

## Contents

- [Defense in depth overview](#defense-in-depth-overview)
- [1. W^X separation: project mount vs. adapter store](#1-wx-separation-project-mount-vs-adapter-store)
  - [Pinned registry routing and digest verification](#pinned-registry-routing-and-digest-verification)
- [2. WebAssembly guest isolation](#2-webassembly-guest-isolation)
- [3. Kernel confinement for model workers](#3-kernel-confinement-for-model-workers)
  - [Filesystem and network confinement](#filesystem-and-network-confinement)
  - [Target adapter worker grants](#target-adapter-worker-grants)
  - [A target adapter's own programs](#a-target-adapters-own-programs)
  - [Platform differences: macOS vs. Linux](#platform-differences-macos-vs-linux)
- [4. Safe file operations and symlink protection](#4-safe-file-operations-and-symlink-protection)
- [5. Build gates](#5-build-gates)
  - [The specification guard (`spec-rewritten`)](#the-specification-guard-spec-rewritten)
  - [The secret gate (`secret-detected`)](#the-secret-gate-secret-detected)
- [See also](#see-also)

---

## Defense in depth overview

Because Emery executes third-party or language-specific adapters and invokes language-model workers that run build toolchains (`cargo`, `npm`, test suites), it enforces five concentric security boundaries:

1. **W^X (Write XOR Execute) mount separation:** No directory that a run can write to is ever used to load executable adapter code.
2. **WebAssembly (Wasm) component sandbox:** Both the engine and all adapters run as WASI (WebAssembly System Interface) guests with no ambient host filesystem, network, or process access.
3. **Kernel worker confinement:** Every language-model worker process, and every program a target adapter runs through the host, runs inside an OS kernel sandbox (Seatbelt on macOS, Landlock and seccomp on Linux) with a private `HOME` directory and a loopback network proxy.
4. **No-follow path validation (`beneath` and `standing`):** File tools reject path traversal, reserved directories (`.git`, `.emery`, `spec`), and symbolic links along any write path.
5. **Build gates (`spec-rewritten` and `secret-detected`) and a read-only verification:** Before Emery verifies what an initialisation or a build wrote, it checks that `spec/` was not touched and scans all modified paths and symlink targets for credentials; a verification that changed the tree it judged is refused. The same credential patterns are checked in a change request before any change store saves it.

---

## 1. W^X separation: project mount vs. adapter store

The shipped `emery` runtime enforces a strict Write XOR Execute rule between your project directory and the package store where WebAssembly adapters live:

| Location | Host path | Guest mount | Access policy |
| --- | --- | --- | --- |
| **Project root** | Invocation directory (`.`) | Mounted as `.` | Writable by the engine guest (for `.emery/storage/` and `.emery/vcs/` worktrees), read-only to every adapter. Never used to load WebAssembly components. |
| **Working copy** | `.emery/vcs/worktrees/<target>.<n>` | Lent as `workspace`, or `init` to an init | Writable by the one target adapter the engine lends it to, for one init, build or verification call. A source adapter and a `metadata` call are lent nothing. |
| **Adapter store** | `~/.emery/adapters` | Not mounted | Read-only to the host plugin loader. Unreachable by the engine guest, adapters, or model workers. |

At startup, the Omnia runtime verifies that the plugin store does not sit inside any writable mount. If you invoke `emery` directly from `$HOME` (which would place `~/.emery/adapters` inside the writable `.` mount), the binary refuses to start before any command runs.

Lending a working copy for one call is what keeps an adapter out of the rest of the project. A target adapter that builds cannot plant a Git hook or rewrite a saved change request, and a verification is lent its own fresh copy of the candidate, never the tree the build used. The loader refuses to load code from a lent directory, as from any mount.

### Pinned registry routing and digest verification

A build turn can edit files inside its worktree, including `emery.toml`. To ensure a modified project configuration can never redirect network fetches or execute untrusted machine code:

- **Compiled-in registry routing:** `emery.toml` can name an adapter package (`namespace:name@version`) and an optional `sha256:` content `digest`, but it cannot configure registry URLs. The `emery` binary compiles in a single registry route (`emery` -> `augentic.io`) and ignores `~/.emery/wasm-pkg.toml`.
- **Raw Wasm only:** The plugin loader accepts only uncompiled `.wasm` components and rejects precompiled `.cwasm` artifacts (`invalid`, exit `3`), even if a digest matches.
- **Digest pinning:** When `digest = "sha256:..."` is set on a `[[source]]` or `[target]` entry, the host loader verifies the SHA-256 hash of the `.wasm` bytes—whether read from `~/.emery/adapters` or freshly fetched—before compiling and instantiating the component.

---

## 2. WebAssembly guest isolation

The Emery engine and every source or target adapter are compiled to `wasm32-wasip3` components:

- **No ambient host access:** Guests cannot spawn processes, open network sockets, or read environment variables unless explicitly provided through typed WIT interfaces.
- **Change requests (`emery:change/store`):** Only the engine guest can open a change store. The host grants no adapter this interface. The [project setting](../reference/config.md#the-change-table) names a store, not a provider to install or a permission to grant. The local backend needs neither a network connection nor credentials. The `github` backend is a native GitHub client: the runtime reads its token from `GITHUB_TOKEN` in its own environment, which no guest inherits, and writes only to the repository the operator confirms with `--confirm`, naming its visibility, a build's completion included. The shipped runtime opens it to read alone. No adapter can write the storage files either, since every adapter reaches the [project mount read-only](../reference/deployment-profiles.md#what-each-guest-may-reach).
- **Host-mediated Git (`omnia:vcs`):** Guests never hold Git credentials, host filesystem paths, or `git` subprocesses. The engine passes deployment-local relative paths (such as `.`, `.emery/vcs/repos/<name>`, or `.emery/vcs/worktrees/<target>.<n>`) to the `omnia:vcs` host capability, which resolves them against the project mount and invokes `git` on the host.

---

## 3. Kernel confinement for model workers

When the Cursor model backend (`omnia-cursor`) spawns a `cursor-sdk-bridge` worker process for a model turn (or when `emery-dev` runs a local `sh -c` shell turn under the `genai` feature), the worker is confined inside an operating-system kernel sandbox via `omnia-confine` (**Seatbelt** on macOS, **Landlock + seccomp** on Linux). If neither kernel mechanism is available, the runtime refuses to start.

### Filesystem and network confinement

Inside the kernel boundary, a model worker is restricted to the minimum surface needed for its turn:

- **Shell roots:** The runtime compiles in `shell_roots = [".emery/vcs/worktrees"]` (`CURSOR_SHELL_ROOTS` in the environment is ignored). Only turns lent a directory beneath that root—namely `Task::Build` and `Task::Verify`—receive the `shell` tool. Source extraction and survey turns are lent read-only views outside those roots and have no shell or write tools.
- **Writable paths:** During a build or verify turn, the worker can write **only** to the lent tree (`.emery/vcs/worktrees/<target>.<n>`, the tree the build claimed) and to a private per-turn scratch directory that replaces `HOME` and `TMPDIR`. A verify turn carries no write tool, and what its shell changes in the tree refuses its verdict. Your checked-out project files are never lent to a build worker.
- **Isolated `HOME` and environment:** Because `HOME` points to an empty private scratch directory, tools executed by the worker cannot read your personal `~/.ssh`, `~/.aws`, `~/.npmrc`, `~/.gitconfig`, or `~/.cargo/credentials.toml`, and operator environment variables are stripped except for those explicitly declared in the adapter's worker grant.
- **Loopback egress proxy:** Direct outbound network connections are blocked or routed through a per-worker loopback HTTP `CONNECT` proxy that permits only Cursor's relay hosts plus the exact registry hostnames declared in the target adapter's worker grant.

### Target adapter worker grants

A target adapter knows which compiler and package manager its prompts run, so it declares its required reach as owned `Grant` values in `TargetAdapter::metadata().grants` (`Vec<Grant>`, built with `Grant::new().egress(..).read(..).env(..)` in `emery_sdk::target`):

| Adapter | Granted egress hosts | Granted read-only `~/` roots | Granted environment variables |
| --- | --- | --- | --- |
| Source adapters (`intent`, `documentation`, `typescript`, `python`) | *(none)* | *(none)* | *(none)* |
| `emery:node` | `registry.npmjs.org` | `~/.nvm/versions/node`, `~/.volta`, `~/.local/share/fnm` | `VOLTA_HOME=~/.volta` |
| `emery:omnia` | `index.crates.io`, `static.crates.io`, `github.com` | `~/.rustup`, `~/.cargo/bin` *(never `~/.cargo` whole)* | `RUSTUP_HOME=~/.rustup` |

Before starting any turn, the SDK unites the grants (`Grant::union`) and validates every entry (`Grant::findings`), and the backend enforces its boundary:

- If a `~/` root does not exist on the host machine (for example, `~/.volta` on a machine using `nvm`), it is silently skipped.
- If a grant requests a root outside `~/`, overlaps a sensitive credential directory (`~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.azure`, `~/.kube`, `~/.docker`, `~/.config/gh`, `~/.config/gcloud`, `~/.password-store`, `~/Library/Keychains`, or any parent directory above them), or attempts to set `CURSOR_API_KEY`, the backend rejects the turn with `invalid-request`.

### A target adapter's own programs

A target adapter can run a program of its toolchain itself, with no model turn, through the host's `emery:toolchain` runner (`BuildContext::run` and `VerifyContext::run` in `emery_sdk::target`). The host admits it no wider than a model's worker:

- **Build and verification only:** The host runs a program only while the adapter's call holds one lent tree, named `workspace`, beneath the shell root `.emery/vcs/worktrees`. An init is lent its tree as `init`, and a source adapter, a `metadata` call and the engine are lent nothing, so each is refused (`denied`). A `metadata` call is synchronous and cannot ask at all.
- **The worker's grant:** The call states the adapter's grants, united as a turn's worker grant is. The host holds each entry to the same shape (`invalid`), refuses egress the adapter's own plugin grants do not cover, and prepares the same sandbox session, which refuses a read root over a credential store and a variable the sandbox sets, the loader reads, or that selects a repository (`denied`). It also refuses the model and GitHub credential names.
- **Nothing inherited:** The program inherits only `PATH`, `LANG`, `TZ`, `TERM` and `LC_*` from the host, beside the sandbox's private `HOME`, `TMPDIR` and proxy variables and the grant's own variables.
- **Bounded:** The program works in the lent tree's root. At the timeout (at most an hour, `timed-out`), the sandbox kills the program and everything it forked. Otherwise the host returns the exit code and up to the last 64 KiB of each captured stream. The sandbox discards anything beyond the first 16 MiB per stream, so a final diagnostic can be lost. The host logs no output.
- **No sandbox, no run:** Where the kernel sandbox is unavailable, the call is refused (`unavailable`). There is no other way to run a program.

The host restates the few checks a model completion makes of its worker grant, since Omnia keeps them private. The kernel sandbox, its credential-store and variable rules, and the shell root are the same ones the model's worker gets.

### Platform differences: macOS vs. Linux

Operators deploying on Linux should note three differences between macOS Seatbelt and Linux Landlock, which hold for a model's worker and an adapter's program alike:

1. **Cooperative TCP egress:** Landlock filters TCP by port rather than destination hostname, so hostname filtering on Linux relies on standard proxy environment variables (`HTTPS_PROXY`), which `cargo`, `npm`, `pip`, `git`, and `curl` honour.
2. **`/proc` visibility:** `/proc` remains readable inside the Linux sandbox, meaning environment variables of other processes running under the same OS user ID may be visible.
3. **Subdirectory exclusions:** macOS Seatbelt can deny `.git` and `.emery` subdirectories inside a writable mount, whereas Landlock grants access at the mount root and relies on Emery's build gates to catch unauthorized writes.

---

## 4. Safe file operations and symlink protection

All file writes performed by the SDK's `write_files` and `edit_files` tools and by the engine guest's `emery_engine::files` helpers pass through two shared guards in `emery-adapter`:

1. **Lexical path guard (`beneath`):** Every path must be a relative path containing no `..` segments, naming a file outside `.git/` and `.emery/` (`SKIP_DIRS`), outside `spec.md`, `design.md`, and `plan.md` (`SKIP_FILES`), and not starting with the root-level `spec/` directory (`SPECIFICATION`).*(A deeper directory such as `src/spec/` is permitted.)*
2. **No-follow filesystem walk (`standing`, `make_dirs`, `write_whole`):** Before creating parent directories or opening a file, Emery inspects every path component one segment at a time using `symlink_metadata` (`lstat`). If any parent directory or the target file itself is a symbolic link (`NoFollow::Link` or `NoFollow::Symlink`), the write is refused immediately. Parent directories are created one level at a time with `create_dir`, and new files are opened with `create_new`. This prevents a symlink planted by a repository or shell command from redirecting file writes outside the worktree.

---

## 5. Build gates

Even though the SDK's `write_files` and `edit_files` tools block prohibited paths, a build turn also has access to a shell inside its tree. To guarantee that shell commands cannot smuggle unauthorized changes or credentials into a result, Emery runs two gates (`build::gated` and `secrets::findings`) over what each step wrote, before anything is committed or verified:

- During `emery build` after `Task::Init`, for a new target.
- During `emery build` after `Task::Build`.

Emery then writes the proposed specification beside what the build left, holds its three documents to the secret gate as well, and commits everything as the private candidate. The verification runs in a clean copy of that commit with no write tool, and Emery refuses the verdict (`verify-failed`) when the verification changed a file the candidate tracks.

### The specification guard (`spec-rewritten`)

Before reading any file contents during a build, Emery checks the list of modified, added, or deleted paths in the worktree (`vcs::pending`). If any changed path falls under the root-level `spec/` directory (`BadPath::Specification`), Emery stops before verifying and fails with `spec-rewritten` (exit code `1`), listing every offending path. The tree is left intact for inspection.

### The secret gate (`secret-detected`)

Next, Emery scans every added or modified path in the worktree (`crates/engine/src/secrets.rs`). Each path is read through `emery_engine::files::read` exactly as Git would commit it—regular files as their raw bytes, and symbolic links as their link target string (never following the symlink)—so even a broken symlink whose target string contains a token is caught.

A change is rejected with `secret-detected` (exit code `1`) if it matches either rule:

#### 1. Credential carrier filenames

Any path whose filename matches a known credential file is rejected immediately without reading its contents:

- SSH private keys: `id_rsa`, `id_dsa`, `id_ecdsa`, `id_ed25519` *(public keys ending in `.pub` are allowed)*
- Package and tool credential files: `.npmrc`, `.netrc`, `.git-credentials`, `.pgpass`, `.pypirc`, `.env`
- Cloud credential files: `.aws/credentials`

#### 2. Credential content patterns

For all other added or modified files (and symlink targets), Emery scans the raw bytes for:

| Pattern | Detection rule | Reported finding |
| --- | --- | --- |
| `-----BEGIN <LABEL>-----` where `<LABEL>` ends in `PRIVATE KEY` on the same line | PEM header check (catches multi-line blocks and single-line escaped strings) | `a PEM private key block` |
| `AKIA` + 16+ uppercase/digit characters | Prefix + run | `an AWS access key id` |
| `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_` + 36+ alphanumeric characters | Prefix + run | `a GitHub token` |
| `github_pat_` + 22+ token characters (`[A-Za-z0-9_-]`) | Prefix + run | `a GitHub token` |
| `npm_` + 36+ alphanumeric characters | Prefix + run | `an npm token` |
| `_authToken=` + 20+ token characters (`$` excluded, so `_authToken=${NPM_TOKEN}` passes) | Prefix + run | `an npm _authToken line` |
| `xoxa-`, `xoxb-`, `xoxp-`, `xoxr-`, `xoxs-` + 10+ token characters | Prefix + run | `a Slack token` |
| `sk_live_`, `rk_live_` + 24+ alphanumeric characters | Prefix + run | `a Stripe live key` |
| `AIza` + 35+ token characters | Prefix + run | `a Google API key` |
| `glpat-` + 20+ token characters | Prefix + run | `a GitLab token` |

When any secret is detected, Emery stops before verifying, prints every offending `<path>: <what>`, and leaves the worktree on disk so you can inspect and remove the credential.

#### Before a change request is saved

Source text reaches a change request, and a change store keeps it outside Git: under `.emery/storage/`, or in a GitHub issue whose edit history keeps every body it held. So `emery change` holds the whole request it would save to the content patterns above, whatever the store, when it opens a change and when it refines one: the title, intent and notes, every record on both sides, each work item and each citation. A contract's definition is copied byte for byte from its source, so a configuration file stated as a contract is checked too. A request that carries a credential is refused with `secret-detected` before the store is asked to write, naming each part (`intent`, a record as `proposed CON-001`, or a work item or citation by position) and never the credential. Nothing is saved, so a refined change keeps its earlier version.

A `base` record is an original copied whole from the target's committed `spec/`, so a credential there came from Git, not the sources. When only `base` records carry one, the refusal says `the target's specification already carries a credential`, and the hint sends the operator to remove it from that record in `spec/` on a branch they own. Even the change that would rewrite the record is refused, because its `base` side still holds the old text, and saving it would copy the credential into the store.

The build's own checks still run, independently: a credential in a document of the proposal is refused when a build starts, whenever its change was saved. The build's proposal secret check scans only the proposed documents, not the request's words, notes, work items or citations.

---

## See also

- [Building and verifying a proposal](builds.md) — where a build and its read-only verification run.
- [Specification lifecycle](revision-lifecycle.md) — how `spec/` in the target repository decides what is current.
- [Adapters reference](../reference/adapters.md) — how `~/.emery/adapters` stores and resolves `.wasm` packages.
- [Deployment profiles](../reference/deployment-profiles.md) — runtime host bindings, storage mounts, and environment configuration.
