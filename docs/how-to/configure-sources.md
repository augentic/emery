# Configure local, inline, and remote Git sources

This guide shows how to configure local workspace directories, inline text descriptions, and remote Git repositories as inputs for `emery change`, and how command-line flags combine with `emery.toml`.

## Contents

- [Read a local directory (`path`)](#read-a-local-directory-path)
- [Pass an inline text description (`description` / `--description`)](#pass-an-inline-text-description-description----description)
- [Read a remote Git repository at a tag, branch, or commit](#read-a-remote-git-repository-at-a-tag-branch-or-commit)
- [Combine CLI flags with `emery.toml` (`--config`)](#combine-cli-flags-with-emerytoml---config)
- [Use a separate change file](#use-a-separate-change-file)
- [See also](#see-also)

---

## Read a local directory (`path`)

To extract claims from files inside your project directory, add a `[[source]]` entry with a relative `path` (or omit `path` to read from `"."`):

```toml
[[source]]
name = "docs"
adapter = "emery:documentation@0.39.0"
path = "docs/"

[[source]]
name = "orders-api"
adapter = "emery:typescript@0.39.0"
path = "services/orders/src"
```

- `name` identifies the source in proposal citations and diagnostics. If you omit `name`, it defaults to the adapter's package name (`documentation`, `typescript`).
- If you run two `[[source]]` entries using the same adapter package, give at least one of them a distinct `name` so source names remain unique.
- `path` must be relative and cannot escape above the directory containing `emery.toml` (`..` is rejected).

---

## Pass an inline text description (`description` / `--description`)

When you want to state product intent or an architectural decision without creating a file on disk, use `description` in `emery.toml` or `--description` (`-d`) on the command line:

```toml
[[source]]
name = "intent"
adapter = "emery:intent@0.39.0"
description = "All order mutations must require an Idempotency-Key header. Store idempotency records in Redis."
```

Or directly on the command line, naming the configured `intent` source so it keeps its pinned adapter and rank, and no other source runs:

```bash
emery change -d intent="All order mutations must require an Idempotency-Key header."
```

A source named on the command line is lowercase kebab-case; Emery looks it up among the `[[source]]` entries of the project's `emery.toml` (or the `--config` file) and refuses a name none of them sets (`adapter-reference`). An exact adapter reference works too, with the adapter's default rank and no `digest`:

```bash
emery change -d "emery:intent@0.39.0=All order mutations must require an Idempotency-Key header."
```

> [!NOTE]
> A `[[source]]` entry cannot set both `description` and `path` (or `repository`).

---

## Read a remote Git repository at a tag, branch, or commit

To extract claims from another repository (such as an upstream API service or shared contract repository), set `repository` and `revision` together:

```toml
[[source]]
name = "upstream-contracts"
adapter = "emery:typescript@0.39.0"
repository = "https://github.com/acme/contracts.git"
revision = "v2.3.0"
path = "packages/orders/src"
```

How Emery handles remote sources:

1. Emery normalizes the `repository` URL and clones it once under `.emery/vcs/repos/<key>` (or fetches updates on subsequent runs).
2. It claims a temporary Git worktree of its own at `.emery/vcs/reads/source-<name>.<n>`, `n` the lowest free, checked out at `revision` (which can be a branch, tag, or commit SHA). A worktree another run holds is never removed or reused.
3. It lends the `path` subdirectory inside that worktree to the adapter (read-only), then removes the temporary worktree as soon as extraction finishes.
4. The resolved commit SHA is printed in terminal output and recorded under `repositories` in `--format json`.

Both `repository` and `revision` are required together—setting one without the other fails with `bad_request`.

---

## Combine CLI flags with `emery.toml` (`--config`)

When you name sources on the command line, Emery still discovers the project's `[target]`. It does not use the project's `[[source]]` entries unless you also pass `--config`:

```bash
# Read only this source, for the target in emery.toml:
emery change emery:typescript@0.39.0

# Read only the configured `intent` source, with this text:
emery change -d intent="Add rate limiting."

# Layer the CLI source over the sources in emery.toml, keeping the file's target:
emery change --config -d intent="Add rate limiting."
```

When `--config` is present alongside CLI sources:

- A CLI source given by name keeps that `[[source]]` entry's `name`, `adapter`, `digest`, `rank`, and `scope`; one given as an adapter reference gets the adapter's package name as its `name` (for example, `intent` for `emery:intent@0.39.0`).
- If `emery.toml` already has an unreplaced `[[source]]` with that `name`, the CLI source **replaces** that entry in place.
- Otherwise, the CLI source is **appended** after the file's `[[source]]` entries.

> [!CAUTION]
> Because a positional `<source>` and `--description <source>=<text>` for the same adapter both bind the same default source name, passing both on the CLI for the same adapter fails with duplicate source names. Define named `[[source]]` entries in `emery.toml` when using the same adapter twice.

---

## Use a separate change file

To change a target, you often want to run only the sources that changed rather than re-extracting every source in `emery.toml`. Create a dedicated TOML file (for example, `changes/cancel-order.toml`):

```toml
[[source]]
name = "cancel-rfc"
adapter = "emery:documentation@0.39.0"
path = "014-cancel-order.md"  # beside changes/cancel-order.toml
```

Then run:

```bash
emery change --config changes/cancel-order.toml
```

The change file omits a `[target]` table, so `emery change` takes the target from the project-root `emery.toml`, without reading the project's own `[[source]]` tables. Requirements, decisions and contracts the change does not touch stay as the target holds them.

A change file can carry a decision and an exact definition independently. A source that states a new technology choice changes only the design. A source whose adapter emits a `contract` claim, such as a revised tariff table, changes only the contract it states, and the requirements that contract covers stay as they are. See [How definitions become contracts](../explanation/synthesis-and-authority.md#how-definitions-become-contracts).

---

## See also

- [Configuration (`emery.toml`)](../reference/config.md) — full schema for `[[source]]` and `[target]`.
- [Set authority ranks and resolve source conflicts](resolve-conflicts.md) — control which source wins when sources disagree.
- [Retire requirements and decisions](retire-requirements.md) — withdraw records explicitly, or use `scope = "whole"` on behaviour sources.
