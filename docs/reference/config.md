# Configuration (`emery.toml`)

This page is the complete reference for the `emery.toml` configuration file, including all `[[source]]`, `[target]`, and `[roadmap]` fields, discovery rules, and how CLI flags layer over configuration entries. It is for developers and operators configuring Emery projects or change files.

## Contents

- [File discovery and `--config`](#file-discovery-and---config)
- [CLI flag layering rules](#cli-flag-layering-rules)
  - [Source layering (`specify`)](#source-layering-specify)
  - [Target layering (`build`)](#target-layering-build)
- [The `[[source]]` table](#the-source-table)
  - [Source content modes](#source-content-modes)
  - [Authority rank defaults](#authority-rank-defaults)
- [The `[target]` table](#the-target-table)
  - [Target repository modes](#target-repository-modes)
- [The `[roadmap]` table](#the-roadmap-table)
- [Validation and error conditions](#validation-and-error-conditions)
- [Complete example](#complete-example)
- [See also](#see-also)

---

## File discovery and `--config`

`emery.toml` is an operator-owned TOML file. Emery never modifies or generates `emery.toml`.

How a command locates `emery.toml` depends on the flags you pass:

| Invocation style | Which file Emery reads |
| --- | --- |
| `--config <path>` (or `-c <path>`) | Reads the explicit project-relative file at `<path>`. If the file does not exist, the command fails (`server_error`, exit `3`). |
| `--config` (or `-c` with no value) | Explicitly selects `emery.toml` in the project root. |
| No `--config` and **no** CLI adapters or `--description` flags | Automatically discovers `emery.toml` in the project root if it exists. |
| No `--config`, **with** positional `<source>` or `--description` flags | Runs no `[[source]]` table: only the command-line sources are used. The `[target]` is still read from the project-root `emery.toml`, and its `[[source]]` tables resolve any source given by name. |

> [!IMPORTANT]
> Passing sources or `--description` on the command line stops the project's `[[source]]` tables from running, except a source you name. Add `--config` whenever you want command-line sources to combine with them.

The target is resolved separately from the sources. [`emery specify`](cli/specify.md) takes the `[target]` table of the file it read, else of the project-root `emery.toml`, so a change file naming only `[[source]]` tables inherits the project's target without replaying the project's sources. [`emery build`](cli/build.md) and [`emery show amendment`](cli/show.md) select the target the same way. A run that resolves no target is refused (`build-target-required`); there is no proposal without a target.

---

## CLI flag layering rules

When you combine `--config` with command-line arguments, the configuration file forms the base and CLI flags override or append to it.

### Source layering (`specify`)

Every positional `<source>` and `--description <source>=<text>` flag on the command line creates a source entry. A `<source>` spelled as a source name (lowercase kebab-case, such as `intent` or `order-docs`) selects a configured source. Any other `<source>` must be an exact adapter reference: its `name` is the adapter's package name (for example, `typescript` for `emery:typescript@1.2.0`), with default authority rank and `scope = "delta"`.

A source name must match exactly one `[[source]]` in the selected file (the project-root `emery.toml` when no `--config` is passed). No match is an `adapter-reference` error; multiple matches are a `bad_request`, even if one entry gets its name from its adapter. The matching entry supplies `name`, `adapter`, `digest`, `rank`, and `scope`. The command line supplies the input in place of its `path`, `description`, or `repository`.

For example, with this project file, `emery specify -d intent="Retire CSV order export."` runs the `intent` source alone, through `emery:intent@1.0.0` at rank 1, and `docs` does not run:

```toml
[[source]]
name = "intent"
adapter = "emery:intent@1.0.0"
rank = 1

[[source]]
name = "docs"
adapter = "emery:documentation@1.2.0"
path = "docs/"
```

Over `--config`, the command-line sources layer onto the file's:

1. **Base list:** Emery loads the `[[source]]` entries from the configuration file in declaration order.
2. **Replace matching name:** If a CLI source has the same `name` as an unreplaced `[[source]]` entry in the file, the CLI source **replaces that file entry completely** in place. An adapter reference drops the file entry's `path`, `digest`, `rank`, `scope`, and `repository`; a source given by name keeps its `adapter`, `digest`, `rank`, and `scope`.
3. **Append remaining:** Any CLI source whose `name` does not match an unreplaced file entry is appended to the end of the source list in CLI argument order.

### Target layering (`build`)

A change file with no `[target]` table builds the project-root `emery.toml`'s target, as `specify` and `show amendment` do.

1. **Positional `<adapter>` (`emery build <adapter> --config`):** Replaces `[target] adapter` and clears `[target] digest`, while preserving `[target] name` and `[target] repository` from the file.
2. **`--repository <url|.>` (`emery build`):** Replaces `[target] repository`, while preserving `[target] name`, `[target] adapter`, and `[target] digest`.

---

## The `[[source]]` table

Each `[[source]]` entry configures one input for [`emery specify`](cli/specify.md). Entries are evaluated in declaration order.

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `adapter` | String (`namespace:name@version`) | Yes | — | Exact WebAssembly adapter package reference (see [Adapters](adapters.md)). |
| `name` | String (kebab-case) | No | Adapter package name | Source identifier used in citations and diagnostics. Must not be `baseline`, the name the target's current documents contribute under. |
| `path` | String (relative path) | No | `"."` | Relative directory or file path for workspace-backed sources. Resolved relative to the directory containing the config file (or relative to the repository root when `repository` is set). Cannot be combined with `description`. |
| `description` | String | No | — | Inline text passed directly to the adapter (equivalent to `--description`). Cannot be combined with `path` or `repository`. |
| `repository` | String (Git URL) | No | — | Remote or local Git repository URL to clone/fetch under `.emery/vcs/repos/<key>`. A remote is named by host, never an IP address; a local repository lies beneath the project directory ([what each guest may reach](deployment-profiles.md#what-each-guest-may-reach)). Requires `revision`. Cannot be combined with `description`. |
| `revision` | String | Conditional | — | Branch, tag, or commit SHA to check out when `repository` is set. Required when `repository` is set; forbidden otherwise. |
| `digest` | String (`sha256:<64-hex>`) | No | — | Pins the adapter `.wasm` binary to an exact SHA-256 content hash. Verified by the host loader before execution. |
| `rank` | Positive integer (`>= 1`) | No | Adapter kind default | Source authority rank (`1` is highest authority). Used to resolve disagreements between sources. |
| `scope` | `"delta"` \| `"whole"` | No | `"delta"` | Read against an existing pair (ignored for a new target). When set to `"whole"` on a behaviour source, untouched existing requirements under stems covered by at least one `requirement` claim from this source are retired automatically. |

### Source content modes

Each `[[source]]` entry operates in one of three mutually exclusive content modes:

- **Local workspace (`path` or omitted):** Reads files from your project directory (read-only), rooted at `path` (or `"."` when omitted).
- **Inline text (`description`):** Passes the inline string directly to the adapter without lending any filesystem directory.
- **Remote Git repository (`repository` + `revision`, optional `path`):** Clones or fetches the repository into `.emery/vcs/repos/<key>`, creates a temporary Git worktree at `.emery/vcs/sources/<name>` checked out at `revision`, lends `<worktree>/<path>` to the adapter, and removes the worktree when extraction finishes.

SSH repository addresses (`ssh://`, `git+ssh://`, and `ssh+git://`) may name a login. For HTTP(S), Emery accepts a username-only URL but removes the username before cloning, logging, or recording it: even a username can be a token. For example, `https://org@dev.azure.com/org/project/_git/shop` is read as `https://dev.azure.com/org/project/_git/shop`. Configure transport credentials on the host. Passwords in URLs, queries, and fragments are refused.

### Authority rank defaults

When `rank` is omitted, Emery assigns the default rank for the source adapter's declared kind:

| Adapter kind | Default `rank` | Typical adapters |
| --- | --- | --- |
| `intent` | `1` (highest) | `emery:intent` |
| `documentation` | `2` | `emery:documentation` |
| `behaviour` | `3` | `emery:typescript`, `emery:python` |

Lower integers have higher authority (`1` outranks `2`). Equal ranks tie: two disagreeing claims tied at the top rank produce a `[conflict]`, while a single claim alone at the top rank wins as a `[divergence]`. See [Synthesis, authority, and the technology boundary](../explanation/synthesis-and-authority.md#3-authority-ranks-and-reconciliation).

---

## The `[target]` table

The single `[target]` table names the target [`emery specify`](cli/specify.md) proposes for, where [`emery show`](cli/show.md) and `emery specify` read what is current, and which target adapter [`emery build`](cli/build.md) uses.

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `adapter` | String (`namespace:name@version`) | Yes | — | Exact WebAssembly target adapter package reference (see [Adapters](adapters.md)). |
| `name` | String (kebab-case) | No | Adapter package name | Name of the directory under `.emery/vcs/repos/<name>` when using a cloned or engine-managed target repository. |
| `digest` | String (`sha256:<64-hex>`) | No | — | Pins the target adapter `.wasm` binary to an exact SHA-256 content hash. |
| `repository` | String (`"."` or Git URL) | No | Omitted (managed repo) | Target Git repository whose `spec/` is current and from which a build's working copy is cut. |

### Target repository modes

| `repository` value | Target repository location | Behaviour |
| --- | --- | --- |
| `"."` | Project root directory | Reads what is current from the result branch `emery/<target>` in your project's own Git repository, or its head before the branch exists; a build cuts its working copy there. Requires `.` to be a Git repository. A project of code is no new target for `emery specify` (`target-unmanaged`). |
| `"<url>"` | `.emery/vcs/repos/<name>` | Clones `<url>` on first use and fetches `origin/HEAD` on subsequent runs. A remote is named by host, never an IP address; a local repository lies beneath the project directory. The result branch `emery/<target>` is the clone's own. Never pushes, and never reads the origin's branch of that name. |
| Omitted | `.emery/vcs/repos/<name>` | A local Git repository Emery keeps at `.emery/vcs/repos/<name>`. `emery specify` creates it when it is absent or has no commit, with a first commit holding an empty pair; while it has no result branch over that empty pair, the target is new. Your project directory does not need to be a Git repository. |

See [Revision lifecycle](../explanation/revision-lifecycle.md#target-repository-modes) for details on how Emery manages target repositories.

---

## The `[roadmap]` table

The `[roadmap]` table names the GitHub destination [`emery roadmap`](cli/roadmap.md) publishes a target's work breakdown to. No other command reads it. Every key is required; none is inferred from a remote, a checkout path, or the target's name.

| Key | Type | Description |
| --- | --- | --- |
| `organization` | `string` | The GitHub organization that owns the Projects v2 board. |
| `project` | `integer` | The board's number within the organization, as its URL shows it. |
| `repository` | `string` | The issue repository, `owner/name`. Its issues are public when it is, whatever the board's visibility. |
| `lineage` | `string` | A kebab-case name for this breakdown. Keep it stable: Emery's saved breakdowns, destination confirmation, and publishing state are kept under the target and lineage. A lineage that has published never moves to another repository or board; name a new one instead. |

`emery roadmap` reads the `[target]` and `[roadmap]` tables of `--config [<path>]`, or of the project-root `emery.toml`. A change file lacking either table inherits the project's.

The GitHub token is never configured here. The runtime reads it from the `GITHUB_TOKEN` environment variable, and no guest or adapter sees it.

```toml
[roadmap]
organization = "acme"
project = 7
repository = "acme/orders-roadmap"
lineage = "orders"
```

---

## Validation and error conditions

Emery parses the entire configuration file strictly (`#[serde(deny_unknown_fields)]`) before loading any adapters:

| Condition | Error code | Exit code |
| --- | --- | --- |
| Unknown TOML key (such as `git`, `url`, `branch`, `remote`, or `registry`) | `bad_request` | `1` |
| Invalid `adapter` format (missing namespace or `@version`) | `adapter-reference` / `bad_request` | `1` |
| Duplicate `[[source]] name` entries, or `name = "baseline"` | `bad_request` | `1` |
| `rank` is `0`, negative, or non-integer | `bad_request` | `1` |
| `path` is absolute or escapes above the project root (`..`) | `bad_request` | `1` |
| Both `path` and `description` set on one `[[source]]` | `bad_request` | `1` |
| `repository` set without `revision`, `revision` set without `repository`, or `repository` combined with `description` | `bad_request` | `1` |
| Two different versions of the same adapter package in one run, or one package pinned to two different `digest` values | `bad_request` | `1` |
| `[target] name` is not kebab-case | `bad_request` | `1` |
| No `[roadmap]` table in the file read or the project-root `emery.toml`, for `roadmap` | `bad_request` | `1` |
| `[roadmap] lineage` is not kebab-case, `organization` is not a GitHub login, `project` is not a positive number, or `repository` is not `owner/name` | `bad_request` | `1` |
| No `[target]` table in the file read or the project-root `emery.toml`, for `specify`, `show`, or `roadmap`; no target adapter for `build` | `build-target-required` | `1` |

---

## Complete example

```toml
# 1. Read Markdown docs from the invocation directory (default path = ".").
[[source]]
name = "docs"
adapter = "emery:documentation@1.2.0"

# 2. Extract behaviour from a local subdirectory.
# Against an existing pair, scope = "whole" retires untouched requirements
# under stems covered by at least one requirement claim from this source.
[[source]]
name = "api-surface"
adapter = "emery:typescript@1.2.0"
path = "packages/api/src"
scope = "whole"

# 3. Inline intent description (the file equivalent of --description).
[[source]]
name = "intent"
adapter = "emery:intent@1.0.0"
description = "Orders must be idempotent by client request key."

# 4. Lower-ranked wiki (rank 4 sits below behaviour's default rank 3).
[[source]]
name = "wiki"
adapter = "emery:documentation@1.2.0"
path = "wiki"
rank = 4

# 5. Remote Git repository read at a pinned tag, with a pinned adapter digest.
[[source]]
name = "upstream-contracts"
adapter = "emery:typescript@1.2.0"
repository = "https://github.com/acme/contracts.git"
revision = "v2.3.0"
path = "src"
digest = "sha256:0000000000000000000000000000000000000000000000000000000000000000"

# The target proposals are for, the repository it lives in, and its build adapter.
[target]
name = "orders-service"
adapter = "emery:omnia@0.39.0"
repository = "."

# Where `emery roadmap` publishes the target's work breakdown.
[roadmap]
organization = "acme"
project = 7
repository = "acme/orders-roadmap"
lineage = "orders"
```

---

## See also

- [`emery specify`](cli/specify.md) — proposing a target's next specification and design.
- [`emery build`](cli/build.md) — building a sealed revision through the `[target]` adapter.
- [`emery roadmap`](cli/roadmap.md) — publishing a proposal's work breakdown to the `[roadmap]` destination.
- [Adapters](adapters.md) — package reference syntax and `~/.emery/adapters` store layout.
