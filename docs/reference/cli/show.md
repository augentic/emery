# `emery show`

This page is the CLI reference for `emery show`, which renders a Markdown projection (or typed JSON envelope) of `spec` or `design` from what is current for a target, or of the proposal staged for it as `amendment`. It is for developers and operators reviewing specifications, designs, and proposals.

## Contents

- [Synopsis](#synopsis)
- [Description](#description)
  - [Reading what is current](#reading-what-is-current)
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
emery show spec --config [<path>]    # name the [target] in another file
emery show amendment                 # read the proposal emery specify staged for the target
```

---

## Description

`emery show` renders a read-only Markdown projection of one of three artifacts for the target the `[target]` table of `--config [<path>]` (or the project-root `emery.toml`) names. A run naming no target is refused with `build-target-required`.

- **`spec`:** Current behavioural requirements, each with its scenarios: ID, name, conditions, action and outcomes.
- **`design`:** Current architectural decisions with their context, choice and consequences.
- **`amendment`:** The proposal [`emery specify`](specify.md) staged for the target.

### Reading what is current

`spec` and `design` read the tip of the target's result branch `emery/<target>` if it exists. Otherwise they read the commit the repository stands at. Nothing in `.emery/storage/` decides it.

Both commands validate the whole [system specification](../../glossary.md#system-specification), `spec.json`, `design.json` and `contracts.json` together under `spec/`. A missing `contracts.json` is an error, not an empty list of contracts. A document carrying a field the format lacks, such as a version, or a field given twice, is malformed, and so is a document not laid out exactly as Emery writes it. A contract referencing an unknown requirement prevents either view. Neither command renders contract content or rewrites the files.

### Reviewing a proposal (`emery show amendment`)

Use the review command printed by `emery specify`. With `--config changes.toml`, both commands use the target in `changes.toml`, or the project target if that file names only sources. Review does not run any sources.

Only that target's proposal is eligible. If nothing is staged for it, the command fails with `nothing-staged`, even if another target has a proposal. Review does not change what is current, and [`emery build`](build.md) builds the same proposal.

The review compares the proposal with the specification at the commit it was drafted over, matching requirements, decisions and contracts by ID. That commit is read even after the result branch moves, so the same proposal always shows the same changes. A proposal for a new target is compared with an empty specification. If the target repository no longer holds that commit, the review fails with `revision-not-found`, naming it; it is never compared with a later commit instead.

The Markdown opens with front matter naming the proposal, the target, and the base commit. A `# Changes` section follows: the summary line `emery specify` printed, then one `##` section per operation. `## Add <ID>` shows the new record, `## Retire <ID>` the old one, and `## Change <ID>` both, under **Before** and **After**. Each record sits one level below its section: a requirement as `emery show spec` renders it (`### Requirement:`), a decision as `### ADR-NNN:` with its context and decision under `####`, and a contract as `### CON-NNN:` with the requirements it applies to and its definition under `####`. The complete proposed `# Specification`, `# Design` and `# Contracts` follow for reference.

### Output behaviour and front matter

In default `text` mode, `emery show` writes **only** the Markdown document to `stdout` with no status prefix line, so you can redirect it cleanly to a file (`emery show spec > spec.md`).

For `spec` and `design`, the Markdown begins with YAML front matter naming the Git commit read:

```markdown
---
commit: 9f8e7d6c…
---
```

---

## Options

| Option | Short | Description |
| --- | --- | --- |
| `<spec\|design\|amendment>` | — | Positional artifact name to render. |
| `--config [<path>]` | `-c` | Configuration file containing the `[target]` (defaults to `emery.toml` when `<path>` is omitted; discovered automatically for bare `show`). |
| `--format <text\|json>` | — | Output format (`text` outputs raw Markdown; `json` wraps the Markdown and typed document in a JSON object). |

---

## JSON output

For the current `spec` or `design`, `--format json` writes a single JSON object to `stdout` (see [CLI output shapes](../cli-output-shapes.md#emery-show-specdesignamendment)):

| Field | Type | Description |
| --- | --- | --- |
| `revision` | `string` | The commit read. |
| `body` | `string` | Complete Markdown projection (identical to `text` mode output). |
| `document` | `object` | The selected requirements or design document as typed JSON. |

For `amendment`, `revision` is the proposal ID and `document` holds `target`, `base` (`{ commit, result }`), `changes`, the complete proposed `spec`, `design` and `contracts`, and `citations`, the source claims behind each record in `changes`. Each entry of `changes` is `{ operation, id, old, new }`: `old` is the record as the base commit holds it (absent for an `add`), and `new` the record as proposed (absent for a `retire`). Requirements come first, then decisions, then contracts, each in ID order.

---

## Errors and recovery

| Error code | Exit | Cause | Recovery |
| --- | --- | --- | --- |
| `build-target-required` | `1` | No `[target]` table in `--config` or `emery.toml`. | Add `[target]` to `emery.toml`, or pass `--config <path>` naming one. |
| `spec-not-generated` | `2` | The target repository is absent or has no commit; the message names a proposal staged for it. A new target `emery specify` has started is not refused: its first commit holds an empty specification, which `show spec` prints. | Review a staged proposal with `emery show amendment`. |
| `target-unmanaged` | `1` | The target's commit holds code and no `spec/`. | Name a new `[target]`. |
| `nothing-staged` | `2` | `emery show amendment` was run with no proposal staged for the target. | Run `emery specify` first. |
| `revision-not-found` | `2` | `emery show amendment`: the target repository no longer holds the commit the proposal was drafted over, which the message names. Otherwise, the target `repository` URL could not be found. | Run `emery specify` again to propose against what is current; otherwise check `repository` in `emery.toml`. |
| `spec-incomplete` / `spec-malformed` / `spec-ambiguous` | `1` | A missing document, an invalid record, link or field, a document laid out otherwise than [Emery writes it](../../glossary.md#system-specification), or an unexpected entry in `spec/`. | Restore a complete, valid set of documents on a branch you own, then select that commit. |
| `server_error` | `3` | A staged proposal's documents are missing, corrupted, or fail their ID. | Run `emery specify` again. |

---

## See also

- [`emery specify`](specify.md) — stage the proposal `emery show amendment` reads.
- [`emery build`](build.md) — build and verify the proposal staged for the target.
- [CLI output shapes](../cli-output-shapes.md#emery-show-specdesignamendment) — the current documents and the staged proposal.
