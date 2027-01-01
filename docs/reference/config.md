# Configuration (`emery.toml`)

This page covers the `[[source]]`, `[target]`, `[change]` and `[plan]` tables in `emery.toml`, file discovery and how CLI flags layer over configuration entries.

## Contents

- [File discovery and `--config`](#file-discovery-and---config)
- [CLI flag layering rules](#cli-flag-layering-rules)
  - [Source layering (`change`)](#source-layering-change)
  - [Target layering (`build`)](#target-layering-build)
- [The `[[source]]` table](#the-source-table)
  - [Source content modes](#source-content-modes)
  - [Authority rank defaults](#authority-rank-defaults)
- [The `[target]` table](#the-target-table)
  - [Target repository modes](#target-repository-modes)
- [The `[change]` table](#the-change-table)
- [The `[plan]` table](#the-plan-table)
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

The target is resolved separately from the sources. [`emery change`](cli/change.md) takes the `[target]` table of the file it read, else of the project-root `emery.toml`, so a change file naming only `[[source]]` tables inherits the project's target without replaying the project's sources. [`emery build`](cli/build.md) and [`emery show change`](cli/show.md) select the target the same way, and all three select the change store that way too, each table inherited on its own (see [the `[change]` table](#the-change-table)). `emery show change` takes the [`[plan]` table](#the-plan-table) the same way. A run that resolves no target is refused (`build-target-required`); there is no change without a target.

---

## CLI flag layering rules

When you combine `--config` with command-line arguments, the configuration file forms the base and CLI flags override or append to it.

### Source layering (`change`)

Every positional `<source>` and `--description <source>=<text>` flag on the command line creates a source entry. A `<source>` spelled as a source name (lowercase kebab-case, such as `intent` or `order-docs`) selects a configured source. For `emery change`, a first argument of digits alone is the change's number, so a source named `142` must follow another argument. Any other `<source>` must be an exact adapter reference: its `name` is the adapter's package name (for example, `typescript` for `emery:typescript@1.2.0`), with default authority rank and `scope = "delta"`.

A source name must match exactly one `[[source]]` in the selected file (the project-root `emery.toml` when no `--config` is passed). No match is an `adapter-reference` error; multiple matches are a `bad_request`, even if one entry gets its name from its adapter. The matching entry supplies `name`, `adapter`, `digest`, `rank`, and `scope`. The command line supplies the input in place of its `path`, `description`, or `repository`.

For example, with this project file, `emery change -d intent="Retire CSV order export."` runs the `intent` source alone, through `emery:intent@1.0.0` at rank 1, and `docs` does not run:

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

A change file with no `[target]` table builds the project-root `emery.toml`'s target, as `change` and `show change` do.

1. **Positional `<adapter>` (`emery build <adapter> --change <number> --proposal <id> --config`):** Replaces `[target] adapter` and clears `[target] digest`, while preserving `[target] name` and `[target] repository` from the file.
2. **`--repository <url|.>` (`emery build`):** Replaces `[target] repository`, while preserving `[target] name`, `[target] adapter`, and `[target] digest`.

---

## The `[[source]]` table

Each `[[source]]` entry configures one input for [`emery change`](cli/change.md). Entries are evaluated in declaration order.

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
| `scope` | `"delta"` \| `"whole"` | No | `"delta"` | Read against an existing specification (ignored for a new target). When set to `"whole"` on a behaviour source, untouched existing requirements under stems covered by at least one `requirement` claim from this source are retired automatically. |

### Source content modes

Each `[[source]]` entry operates in one of three mutually exclusive content modes:

- **Local workspace (`path` or omitted):** Reads files from your project directory (read-only), rooted at `path` (or `"."` when omitted).
- **Inline text (`description`):** Passes the inline string directly to the adapter without lending any filesystem directory.
- **Remote Git repository (`repository` + `revision`, optional `path`):** Clones or fetches the repository into `.emery/vcs/repos/<key>`, claims a temporary Git worktree of its own at `.emery/vcs/reads/source-<name>.<n>` checked out at `revision`, lends `<worktree>/<path>` to the adapter, and removes the worktree when extraction finishes.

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

The single `[target]` table names the target [`emery change`](cli/change.md) authors changes for, where [`emery show`](cli/show.md) and `emery change` read what is current, and which target adapter [`emery build`](cli/build.md) uses.

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `adapter` | String (`namespace:name@version`) | Yes | — | Exact WebAssembly target adapter package reference (see [Adapters](adapters.md)). |
| `name` | String (kebab-case) | No | Adapter package name | Name of the directory under `.emery/vcs/repos/<name>` when using a cloned or engine-managed target repository. |
| `digest` | String (`sha256:<64-hex>`) | No | — | Pins the target adapter `.wasm` binary to an exact SHA-256 content hash. |
| `repository` | String (`"."` or Git URL) | No | Omitted (managed repo) | Target Git repository whose `spec/` is current and from which a build's working copy is cut. |

### Target repository modes

| `repository` value | Target repository location | Behaviour |
| --- | --- | --- |
| `"."` | Project root directory | Reads what is current from the result branch `emery/<target>` in your project's own Git repository, or its head before the branch exists; a build cuts its working copy there. Requires `.` to be a Git repository. A project of code is no new target for `emery change` (`target-unmanaged`). |
| `"<url>"` | `.emery/vcs/repos/<name>` | Clones `<url>` on first use and fetches `origin/HEAD` on subsequent runs. A remote is named by host, never an IP address; a local repository lies beneath the project directory. The result branch `emery/<target>` is the clone's own. Never pushes, and never reads the origin's branch of that name. |
| Omitted | `.emery/vcs/repos/<name>` | A local Git repository Emery keeps at `.emery/vcs/repos/<name>`. `emery change` creates it when it is absent or has no commit, with a first commit holding an empty specification; while it has no result branch over that empty specification, the target is new. Your project directory does not need to be a Git repository. |

See [Specification lifecycle](../explanation/revision-lifecycle.md#target-repository-modes) for details on how Emery manages target repositories.

---

## The `[change]` table

The optional `[change]` table names the store for requests to edit the specification. Omitting the table is equivalent to:

```toml
[change]
store = "local"
```

`store` is required when the table is present. The shipped host offers `local` and `github`; any other name is unavailable. Opening an unavailable store fails without falling back to another. The table accepts no credentials, permissions or other keys.

| Key | Type | Description |
| --- | --- | --- |
| `store` | string | `local` or `github`. |
| `repository` | string | For `github`, the repository that holds the requests, as `owner/repository`. The `local` store refuses it, and `github` requires it. |

The [local store](deployment-profiles.md#the-storage-boundary) keeps independently numbered requests under `.emery/storage/`. The limit is 8 MiB (8,388,608 bytes) per request in compact JSON.

The `github` store keeps each request in one issue of `repository`, numbered by the issue:

```toml
[change]
store = "github"
repository = "acme/orders-changes"
```

The runtime reads the GitHub token from `GITHUB_TOKEN` in its own environment; no guest sees it, and the project file cannot supply it. Reading and listing read each issue's edit history, so the token must be able to read it: a classic token with the `repo` scope can, and a fine-grained token with Issues read-only access is `[unknown]`. The shipped runtime reads and lists requests in the `github` store, and refuses to write to it (`bad_request`) until a token with only Issues read access is shown to read an issue's edit history, which each write's check reads. Where writing is enabled, `emery change`, and `emery build` for the completion it writes, refuse with `destination-unconfirmed`, naming the repository and who can see it, until the operator passes that destination as `--confirm`; a renamed or replaced repository, or one whose visibility changed, asks again. An issue body holds at most 65,536 characters, counted for an open change as it would stand completed. See [Keep change requests in GitHub Issues](../how-to/review-on-github.md).

[`emery change`](cli/change.md) saves, refines, lists, reads and abandons requests, [`emery show change <number>`](cli/show.md#reviewing-a-saved-change-emery-show-change) reviews one, and [`emery build`](cli/build.md) builds and completes one. Each takes the `[change]` table of the file it reads, else of the project-root `emery.toml`, as it takes the target. A change file naming no `[change]` table therefore keeps its changes in the project's store, even when it names its own `[target]`. A change file with its own `[change]` table uses that table whole, never the project's `repository` with its own `store`, so a change file that must keep its changes locally in a project using `github` says so:

```toml
[change]
store = "local"
```

---

## The `[plan]` table

The optional `[plan]` table divides a change too large to build at once into milestones: the ordered steps it would be delivered in. [`emery show change`](cli/show.md#reviewing-a-saved-change-emery-show-change) lists them for an open change. Nothing is saved, and the proposal the review shows is still the whole change. [`emery change <number> --milestone`](cli/change.md#numbered-changes) reads the same table to open the next milestone as a change of its own.

```toml
[plan]
budget = 6
order = ["customers", "orders"]
```

| Key | Type | Required | Description |
| --- | --- | --- | --- |
| `budget` | Positive integer (`>= 1`) | Yes | The most requirements one milestone adds, changes or retires. |
| `order` | Array of strings (lowercase kebab-case) | No | [Stems](../glossary.md#stem) the milestones take first, in this order. |

Without the table no change is divided, and a change that edits no more requirements than `budget` is one milestone. Each requirement goes with the stem of its subject:

- `order` lists stems. Milestones take the stems it lists first, in that order, then every other stem in the order the change holds them. A stem the change does not hold is skipped.
- A stem joins the current milestone when all its requirements fit within `budget`, and otherwise starts the next one.
- A stem with more requirements than `budget` is divided in the change's order, `budget` requirements at a time. The stem that follows can join what is left of its last milestone.

A change file inherits the project's `[plan]` table whole, as it inherits `[target]` and `[change]`, unless it names its own.

---

## Validation and error conditions

Emery parses the entire configuration file strictly (`#[serde(deny_unknown_fields)]`) before loading any adapters:

| Condition | Error code | Exit code |
| --- | --- | --- |
| Unknown TOML key (such as `git`, `url`, `branch`, `remote`, or `registry`), or an unknown table such as `[roadmap]` | `bad_request` | `1` |
| Invalid `adapter` format (missing namespace or `@version`) | `adapter-reference` / `bad_request` | `1` |
| Duplicate `[[source]] name` entries, or `name = "baseline"` | `bad_request` | `1` |
| `rank` is `0`, negative, or non-integer | `bad_request` | `1` |
| `path` is absolute or escapes above the project root (`..`) | `bad_request` | `1` |
| Both `path` and `description` set on one `[[source]]` | `bad_request` | `1` |
| `repository` set without `revision`, `revision` set without `repository`, or `repository` combined with `description` | `bad_request` | `1` |
| Two different versions of the same adapter package in one run, or one package pinned to two different `digest` values | `bad_request` | `1` |
| `[target] name` is not kebab-case | `bad_request` | `1` |
| No `[target]` table in the file read or the project-root `emery.toml`, for `change` or `show`; no target adapter for `build` | `build-target-required` | `1` |
| `[change] repository` with `store = "local"`, none with `store = "github"`, or one that is not `owner/repository` | `bad_request` | `1` |
| `[plan]` with no `budget`, a `budget` that is `0`, negative or not a whole number, or an `order` entry that is not a lowercase kebab-case stem | `bad_request` | `1` |

`[roadmap]` is not accepted: Emery no longer publishes to GitHub, so delete the table. Issues, boards and saved breakdowns an earlier build published are left as they are.

---

## Complete example

```toml
# 1. Read Markdown docs from the invocation directory (default path = ".").
[[source]]
name = "docs"
adapter = "emery:documentation@1.2.0"

# 2. Extract behaviour from a local subdirectory.
# Against an existing specification, scope = "whole" retires untouched requirements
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
adapter = "emery:omnia@0.12.0"
repository = "."
```

---

## See also

- [`emery change`](cli/change.md) — opening and refining numbered changes to a target's specification and design.
- [`emery build`](cli/build.md) — building an approved proposal through the `[target]` adapter.
- [Adapters](adapters.md) — package reference syntax and `~/.emery/adapters` store layout.
