# `emery show`

This page is the CLI reference for `emery show`, which renders a Markdown projection (or typed JSON envelope) of `spec`, `design`, `plan`, or `schedule` from what is current for a target, or of the proposal staged for it as `amendment`. It is for developers and operators reviewing specifications, designs, build plans, build schedules, and proposals.

## Contents

- [Synopsis](#synopsis)
- [Description](#description)
  - [Reading what is current](#reading-what-is-current)
  - [Previewing the build schedule (`emery show schedule`)](#previewing-the-build-schedule-emery-show-schedule)
  - [Reviewing a proposal (`emery show amendment`)](#reviewing-a-proposal-emery-show-amendment)
  - [Output behaviour and front matter](#output-behaviour-and-front-matter)
- [Options](#options)
- [JSON output](#json-output)
- [Errors and recovery](#errors-and-recovery)
- [See also](#see-also)

---

## Synopsis

```bash
emery show spec
emery show design
emery show plan
emery show schedule                  # preview build slices under adapter/config budget
emery show schedule --budget 8       # preview build slices under an explicit budget
emery show spec --config [<path>]    # name the [target] in another file
emery show amendment                 # read the proposal emery specify staged for the target
```

---

## Description

`emery show` renders a read-only Markdown projection of one of five artifacts for the target the `[target]` table of `--config [<path>]` (or the project-root `emery.toml`) names. A run naming no target is refused with `build-target-required`.

- **`spec`:** The technology-neutral behavioural specification (`# Specification`), listing each requirement's ID, subject, status (`agreed`, `divergence`, `conflict`), inbound trigger (`Route:` or `Message:`), source citations, statement body, loser notes, and acceptance scenarios.
- **`design`:** The architectural design (`# Design`), including `## Overview`, `## Domain model` (`Type: <key>` and `Type: <key> (mechanism)` blocks), `## APIs and integrations` (where concrete technologies from `call` and `decision` claims appear), and other informed sections.
- **`plan`:** The dependency-ordered build plan (`# Plan`), listing each `## Part: <name>` block with its `ID:`, `Requirements:`, `Types:`, `Uses:`, `Depends on:`, and prose brief.
- **`schedule`:** The deterministic build schedule (`# Schedule`) cut from the current revision's plan under the resolved requirement budget, listing the budget and its source, the build waves, any over-budget slice IDs, and each `## Slice: <name>` block with its `ID:`, `Part:`, `Wave:`, `Requirements:`, and owned `Types:`.
- **`amendment`:** The proposal [`emery specify`](specify.md) staged for the target: both proposed documents whole.

### Reading what is current

`spec`, `design`, `plan`, and `schedule` read what is current for the target: the tip of its result branch `emery/<target>` where the branch exists, else the commit the repository stands at, whatever the checkout holds beyond it. Nothing in `.emery/storage/` decides it, so a fresh clone reads the same. A grammar 11 pair there is read by `spec` and `design`, under front matter naming the grammar and the commit; `plan` and `schedule` are a grammar 10 revision's alone.

### Previewing the build schedule (`emery show schedule`)

`emery show schedule` previews the exact slices and waves that [`emery build`](build.md) will execute over the current revision, with no model turn spent. It resolves the per-slice requirement budget in the same priority order as `emery build`:

1. `--budget <N>` / `-b <N>` (or `EMERY_BUDGET`) — reported as `flag`.
2. `[target] budget = <N>` in `emery.toml` — reported as `config`.
3. `TargetMetadata.budget` from the target adapter (loaded through the plugin loader only when neither flag nor config sets a budget) — reported as `adapter`.
4. The engine fallback (`12`) — reported as `default`.

### Reviewing a proposal (`emery show amendment`)

Use the review command printed by `emery specify`. With `--config changes.toml`, both commands use the target in `changes.toml`, or the project target if that file names only sources. Review does not run any sources.

`emery show amendment` reads the proposal staged for the target from `.emery/storage/`, never another target's, and touches no repository. Its Markdown projection is front matter naming the proposal, the target, and the commit it was drafted over (`none` for a new target), then the proposed specification and design whole:

```markdown
---
emery: 11
proposal: 2c9f41d0…
target: shop
base: 9f8e7d6c…
---

# Specification
…
```

The JSON `document` carries the `target`, the `base` (`{ commit, result }`), the typed `spec` and `design`, and `citations`: the source claims behind each record the proposal adds, changes, or retires, by record ID. A citation explains a change; it binds nothing. A stored document that no longer matches the proposal's ID is refused rather than shown.

### Output behaviour and front matter

In default `text` mode, `emery show` writes **only** the Markdown document to `stdout` with no status prefix line, so you can redirect it cleanly to a file (`emery show spec > spec.md`).

For a grammar 10 revision's `spec`, `design`, `plan`, and `schedule`, the Markdown begins with YAML front matter carrying the schema version and revision digest:

```markdown
---
emery: 10
revision: 9f8e7d6c…
---
```

*(A revision's `parent` ID is omitted from the Markdown projection; inspect it via `--format json` under `document.parent` or on the `Revision <id>` commit message with `git log -1 --format=%B emery/<target>`.)*

---

## Options

| Option | Short | Description |
| --- | --- | --- |
| `<spec\|design\|plan\|schedule\|amendment>` | — | Positional artifact name to render. |
| `--config [<path>]` | `-c` | Configuration file containing the `[target]` (defaults to `emery.toml` when `<path>` is omitted; discovered automatically for bare `show`). |
| `--budget <N>` | `-b` | Maximum number of requirements per build slice for `schedule` (env: `EMERY_BUDGET`); overrides `[target] budget` and the target adapter's default. |
| `--format <text\|json>` | — | Output format (`text` outputs raw Markdown; `json` wraps the Markdown and typed document in a JSON object). |

---

## JSON output

When `--format json` is passed, `emery show` writes a single JSON object to `stdout` (see [CLI output shapes](../cli-output-shapes.md#emery-show-specdesignplanscheduleamendment) for complete schemas):

| Field | Type | Description |
| --- | --- | --- |
| `revision` | `string` | The SHA-256 ID of a grammar 10 revision, the commit a grammar 11 pair was read at, or the proposal's ID (`amendment`). |
| `body` | `string` | Complete Markdown projection (identical to `text` mode output). |
| `document` | `object` | The underlying typed JSON document (`Spec`, `Design`, `Plan`, or `Schedule`), or the proposal (`amendment`). |

---

## Errors and recovery

| Error code | Exit | Cause | Recovery |
| --- | --- | --- | --- |
| `build-target-required` | `1` | No `[target]` table in `--config` or `emery.toml`. | Add `[target]` to `emery.toml`, or pass `--config <path>` naming one. |
| `spec-not-generated` | `2` | The target repository is absent or has no commit; the message names a proposal staged for it. | Review a staged proposal with `emery show amendment`. |
| `target-unmanaged` | `1` | The target's commit holds code and no `spec/`. | Name a new `[target]`. |
| `nothing-staged` | `2` | `emery show amendment` was run with no proposal staged for the target. | Run `emery specify` first. |
| `spec-mismatch` | `1` | Grammar 10 documents at the target's commit were edited by hand or have unresolved merge conflicts. | Keep one line's `spec/` whole (`git checkout <branch> -- spec/`) on a branch you own, then select that commit. |
| `spec-incomplete` / `spec-malformed` / `spec-unsupported` / `spec-ambiguous` | `1` | The target's `spec/` holds one pair document alone, a broken record, another grammar, or something beside the pair. | Fix what the message names on a branch you own, then select that commit. |
| `bad_request` | `1` | `plan` or `schedule` was asked of a grammar 11 pair, which has none. | Use `emery show spec` or `emery show design`. |
| `server_error` | `3` | A staged proposal's documents are missing, corrupted, or fail their ID. | Run `emery specify` again. |

---

## See also

- [`emery specify`](specify.md) — stage the proposal `emery show amendment` reads.
- [`emery build`](build.md) — build what is current for the target.
- [CLI output shapes](../cli-output-shapes.md#emery-show-specdesignplanscheduleamendment) — full JSON schemas for `Spec`, `Design`, `Plan`, `Schedule`, and the proposal.
