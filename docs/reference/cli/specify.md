# `emery specify`

This page is the CLI reference for `emery specify`, which proposes a target's next system specification (`spec.json`, `design.json` and `contracts.json`) from configured source adapters and stages the proposal for review. It is for developers and operators starting a new target or changing an existing one.

## Contents

- [Synopsis](#synopsis)
- [Description](#description)
  - [The target](#the-target)
  - [What the target holds](#what-the-target-holds)
  - [What changes and what is kept](#what-changes-and-what-is-kept)
  - [When nothing is proposed](#when-nothing-is-proposed)
- [The `emery.toml` config](#the-emerytoml-config)
- [Options](#options)
- [JSON output](#json-output)
- [Text output](#text-output)
- [Errors and recovery](#errors-and-recovery)
- [See also](#see-also)

---

## Synopsis

```bash
emery specify -d intent="Retire CSV order export."  # one configured source, by name
emery specify <source>... [--description <source>=<text>]
emery specify --config [<path>]
emery specify <source>... --config  # CLI sources layered over emery.toml
emery specify                       # discovers the project-root emery.toml
```

---

## Description

`emery specify` resolves what is current for the target, runs your configured source adapters concurrently, and matches their claims to the target's requirements and decisions by record, under [authority rank](../../explanation/synthesis-and-authority.md). It stages both proposed documents whole for that target in `.emery/storage/`, outside the target's repository. The proposal is not committed. For a new target, `specify` first commits an empty specification and design to the repository Emery keeps for it. Review the proposal with [`emery show amendment`](show.md).

You can provide sources on the command line, in [`emery.toml`](../config.md), or both. A command-line `<source>` is either an exact adapter reference (`namespace:name@version`) or the `name` of a `[[source]]` the config file sets:

- **Positional `<source>`:** Adds a workspace-backed source that reads files from your project directory (read-only). An adapter reference's source name defaults to the adapter's package name (`typescript` for `emery:typescript@1.2.0`).
- **`--description <source>=<text>` (`-d`):** Adds an inline text source passed directly to the adapter without lending any filesystem directory.
- **A configured source by name:** `-d intent="…"` or a positional `docs` takes that `[[source]]` entry's `adapter`, `digest`, `rank`, and `scope`, with the command line's input in place of the entry's `path`, `description`, or `repository`. A name is lowercase kebab-case; one that no `[[source]]` sets is refused with `adapter-reference`, and one that two entries share is refused with `bad_request`. Anything else must be an exact adapter reference.
- **`--config [<path>]` (`-c`):** Reads `[[source]]` and `[target]` entries from `<path>` (or `emery.toml` when `<path>` is omitted). If you also pass positional adapters or `--description` flags, CLI sources replace matching `[[source]]` entries by name and append any new ones in CLI order (see [CLI flag layering rules](../config.md#cli-flag-layering-rules)).
- **Automatic discovery:** Running `emery specify` with no sources and no `--config` discovers `emery.toml` in the project root.

### The target

Every run proposes for one target: the `[target]` table of the file the run reads, else of the project-root `emery.toml`. A change file that names only `[[source]]` tables therefore inherits the project's target, and the project's own sources are never read with it. A run naming sources on the command line and no `--config` runs only those sources: the project file supplies the target and resolves any source given by name, and its other sources do not run. A run that resolves no target is refused with `build-target-required` before any source is extracted.

With an `intent` source configured in `emery.toml`, this is the one-line change:

```bash
emery specify -d intent="Retire CSV order export. Keep JSON export and its authorization."
emery build
```

Each target has one staging slot. Invalid arguments or a target with no valid base leave its earlier proposal intact. Once those checks pass, the run claims only that target's slot under the target's next run number, before reading ancestor commits or extracting sources. A failure after that point leaves no earlier proposal ready, and `show amendment` names the unfinished run. If the slot cannot be read, the run stops before drafting anything.

When two runs for one target overlap, the later claim wins. An earlier run that finds the later claim, or whose claim the later run replaced while it drafted, fails with `proposal-superseded` and stages nothing.

### What the target holds

Emery reads `spec/` at the tip of the target's result branch `emery/<target>` where the branch exists, else at the commit the repository stands at:

| What the commit holds | Outcome |
| --- | --- |
| Nothing: a target with no `repository` key whose managed repository is absent or has no commit | Emery creates the repository and makes a first commit, `Start target <name>`, holding the three documents with empty lists, before any source is read. It then reads that specification, a **new target**. |
| The empty specification of a new target's first commit, with no result branch | A **new target**. Every requirement and decision is new, and the sources must state at least one requirement. |
| A [system specification](../../glossary.md#system-specification) | The specification is the base the proposal changes. |
| Code and no `spec/` | Refused `target-unmanaged`. |
| A missing document, a record breaking the format's rules, a field the format lacks (such as a version), a document in another [layout](../../glossary.md#system-specification) than Emery writes, or something beside the three documents | Refused `spec-incomplete`, `spec-malformed`, or `spec-ambiguous`. |

The checkout is held to the branch too: a repository whose head holds commits the result branch lacks is refused `checkout-ahead`, or `checkout-diverged` where the branch holds commits the head lacks as well. Each refusal comes before any source is extracted, and none suggests regenerating, starting over, or deleting `spec/`.

### What changes and what is kept

- A requirement, decision, or contract no claim touches is carried through byte for byte.
- A matched requirement keeps its ID. Scenarios the change does not supersede stay in place, each keeping its `SCN-NNN`; a `criterion` alone can change scenarios without changing the statement. Emery numbers scenarios: one that replaces a standing scenario keeps its ID, and a new one takes the next ID above the highest its requirement holds. The model drafts each scenario's name and outcomes.
- A claim that says what a standing requirement already states, or only that the behaviour stays (`Keep JSON export`), leaves that requirement's subject and statement byte for byte.
- A claim that states no standing requirement is added under a new ID. New IDs are allocated per kind above the highest ID that kind held in `spec/` in the history reachable from the base, so a retired ID is never reused.
- A `retire` claim withdraws the requirement it matches, or the decision its statement names (`Withdraw ADR-001, …`), which leaves the behaviour standing. Decisions name no requirement, so none retires with one. A requirement a proposed contract names cannot retire: the run is unresolved, naming the contract, unless it states the contract without that requirement. Nor can a contract be withdrawn: a `retire` that names one (`Withdraw CON-001`) leaves the run unresolved.
- Silence retires nothing, except under a behaviour source with `scope = "whole"`: an untouched requirement under a stem its requirement claims cover is retired (see [Retire requirements](../../how-to/retire-requirements.md)).
- `decision` claims clarify standing decisions under their IDs, or state new ones. A clarified decision keeps its consequences. A new decision that supersedes a standing one retires it, and a `retire` of that decision agrees with it. Replacements are ranked among themselves, and two different ones tied at the top rank are unresolved. A new decision, a replacement included, states no consequence.
- `contract` claims revise the standing contract they state under its ID, or add a new one. The content is the top-ranked claim's, byte for byte. The requirements are those its covered requirement claim IDs name: the requirement a `requirement` claim of that ID states, else the one under that subject. `[]` is system-wide. The name and description are those the top-ranked claims behind that content give, or the standing contract's where they give none. A contract keeps its ID when its content or requirements change. See [How definitions become contracts](../../explanation/synthesis-and-authority.md#how-definitions-become-contracts).

Every source ranks above the current documents, whatever its configured rank.

### When nothing is proposed

The run is refused and nothing is staged when the sources leave the proposal unresolved (`proposal-unresolved`). A valid `endpoint` claim records a route or message the source handles and imposes no obligation. The message names every item at once:

- sources tied at the top rank that disagree, with their statements or definitions, sources, and ranks;
- sources tied at the top rank that state one contract's definition under different names or descriptions, with each name and description;
- a contract claim covering a requirement claim ID that names no requirement of the proposal, or several;
- a claim that could revise or withdraw two standing records sharing a subject, with their IDs;
- a scenario whose outcome no source evidences;
- a retirement of a requirement a proposed contract names, with the contract;
- a withdrawal that names a contract, with the claim and the contract.

Correct the named sources or their ranks, then run `emery specify` again. A withdrawal that matches no standing requirement or decision is `retire-unmatched`.

The proposed specification is compared with the base by record ID: each requirement, decision, or contract only the proposal holds is an `add`, each both hold differently a `change`, and each only the base holds a `retire`. A record both hold equal is no change, and neither is reordering records. The summary names every operation by ID. A run with no operations stages nothing and says nothing is ready to build; the target's earlier proposal stays cleared.

This is the CLI command invoked by the [`/emery:specify`](../../../plugins/emery/skills/specify/SKILL.md) agent skill.

---

## The `emery.toml` config

`emery specify` reads `[[source]]` entries (`name`, `adapter`, `path`, `description`, `repository`, `revision`, `digest`, `rank`, `scope`) and the `[target]` table (`name`, `adapter`, `digest`, `repository`). For the complete schema, field tables, and examples, see [Configuration (`emery.toml`)](../config.md).

```toml
[[source]]
name = "docs"
adapter = "emery:documentation@1.2.0"

[[source]]
name = "api-surface"
adapter = "emery:typescript@1.2.0"
path = "packages/api/src"

[target]
name = "shop"
adapter = "emery:omnia@0.39.0"
```

A change file beside it needs no target of its own:

```toml
# changes/export.toml
[[source]]
name = "intent"
adapter = "emery:intent@1.0.0"
description = "Retire CSV order export."
```

---

## Options

| Option | Short | Description |
| --- | --- | --- |
| `<source>...` | — | Workspace-backed sources, each an adapter reference (`namespace:name@version`) or the `name` of a configured `[[source]]`. Alongside `--config`, replaces the `[[source]]` entry with the same name or appends a new entry. |
| `--description <source>=<text>` | `-d` | Inline text source (`<source>=<text>`), the source being an adapter reference or a configured name. Repeatable. Layers over `--config` by name just like positional sources. |
| `--config [<path>]` | `-c` | Path to configuration file (defaults to `emery.toml` when `<path>` is omitted). |
| `--format <text\|json>` | — | Output format (`text` or `json`; env `EMERY_FORMAT`). |

---

## JSON output

When `--format json` is passed, `emery specify` writes a single JSON object to `stdout` (see [CLI output shapes](../cli-output-shapes.md#emery-specify)):

| Field | Type | When present | Description |
| --- | --- | --- | --- |
| `target` | `string` | Always | The target the proposal is for. |
| `branch` | `string` | Always | The target's result branch, `emery/<target>`. |
| `base` | `string` | When the target has a commit | The commit the proposal was drafted over. |
| `result` | `string` | When the result branch exists | Where the result branch stood. |
| `proposal` | `string` | When something is staged | The staged proposal's ID: a SHA-256 over the target, the base, and the three documents. |
| `changes` | `object[]` | Always | Each record the proposal adds, changes, or retires (`{ operation, id }`, `operation` being `add`, `change`, or `retire`): requirements, then decisions, then contracts, each in ID order. Empty when nothing is staged. |
| `repositories` | `object[]` | When at least one source uses `repository` | Resolved Git commits for remote sources (`{ source, repository, revision, commit }`). |

---

## Text output

```text
proposal 2c9f41d0… staged for target shop
  base 9f8e7d6c on emery/shop
  3 changes: retire REQ-001, change REQ-002, change ADR-001
  upstream-api read from https://github.com/acme/api.git at v2.3.0: 4e5f6a7b…
  ready to build with `emery build --config changes/csv.toml`; review it with `emery show amendment --config changes/csv.toml`
```

A target with no result branch yet, a new target included, reads `  base <commit8> (emery/<target> not created yet)`. The build and review commands carry the run's `--config` when it named a file other than `emery.toml`; both select the same target as the run, the project's when the file names none. A run that changes nothing reads `nothing staged for target <target>: the sources change nothing`, then `  0 changes`, and ends `  nothing is ready to build`.

---

## Errors and recovery

| Error code | Exit | Cause | Recovery |
| --- | --- | --- | --- |
| `specify-source-required` | `1` | No sources passed on the CLI and no `emery.toml` found at the project root. | Pass `<adapter>...` or create `emery.toml`. |
| `build-target-required` | `1` | No `[target]` table in the file the run read or the project-root `emery.toml`. | Add a `[target]` table to `emery.toml`, or pass `--config <path>` naming one. |
| `proposal-unresolved` | `1` | The sources conflict, cover a requirement no record or several records match, leave a gap, or retire a requirement a contract names or a contract. | Review the named claims and ranks. `specify` cannot withdraw contracts yet. |
| `retire-unmatched` | `1` | A `retire` withdraws a requirement or decision the target does not hold. | Compare the claim against `emery show spec` and `emery show design`, then reword or drop the withdrawal. |
| `target-unmanaged` | `1` | The target's commit holds code and no `spec/`. | Name a new `[target]`. |
| `spec-incomplete` / `spec-malformed` / `spec-ambiguous` | `1` | Missing documents, broken records, a field the format lacks, a document laid out otherwise than Emery writes it, or unexpected entries in `spec/`. | Restore a complete, valid set on a branch you own, then select that commit. |
| `checkout-ahead` / `checkout-diverged` | `1` | The repository's head holds commits the result branch lacks. | Verify the commit, then run the conditional `git update-ref` the hint names. |
| `bad_request` | `1` | In the repository Emery keeps, the result branch stands at its first commit, holding the empty specification: Git named the repository's initial branch `emery/<target>` (`init.defaultBranch`), so the first commit made the result branch. | Rename the branch with the `git -C <repository> branch -m emery/<target> main` the message names, then run again. |
| `adapter-reference` | `1` | An adapter argument is not an exact `namespace:name@version` reference, or a source given by name matches no configured `[[source]]`. | Specify the full reference (for example, `emery:typescript@1.2.0`), or the `name` of a `[[source]]` in the config file. |
| `refused` | `1` | Adapter missing from `~/.emery/adapters` under an unrouted namespace, digest mismatch, or invalid Wasm component. | Populate the store with `wkg get <reference> -o ~/.emery/adapters/` or fix the `digest` pin (see [Adapters](../adapters.md)). |
| `unsupported-version` | `1` | The adapter requires a newer `emery` binary version. | Upgrade `emery`. |
| `repository-required` | `1` | `[target] repository = "."` is set, but the project directory is not a Git repository. | For a new specification, omit `repository` from `[target]`. |
| `base-not-sealed` | `1` | `[target] repository = "."` has no commits. | Omit `repository` from `[target]` so Emery keeps a repository of its own. |
| `revision-not-found` | `2` | A source `repository` / `revision` or target `repository` URL could not be found. | Verify the URL and branch/tag/commit in `emery.toml`. |
| `server_error` | `3` | A source adapter emitted claims the claim gate rejected, a local I/O failure, the target's staging slot could not be read or claimed, or a new target's first commit failed, held nothing, or would have held anything but the two documents, naming the repository and each path. | Check `-v` logs; nothing was drafted. For a first commit, nothing was committed: fix the ignore rule or remove the file each path names, then run again. |
| `proposal-superseded` | `5` | A later `emery specify` for the same target claimed it before this run finished. This run staged nothing. | Review what the later run staged with `emery show amendment`, or run `emery specify` again once it finishes. |
| `bad_gateway` / `unavailable` | `4` | Upstream model backend error, Git remote failure, or adapter registry unreachable. | Check network connectivity and model credentials, then retry. |

---

## See also

- [Configuration (`emery.toml`)](../config.md) — full `[[source]]` and `[target]` configuration reference.
- [`emery show`](show.md) — review the proposal with `emery show amendment`.
- [Synthesis, authority, and the technology boundary](../../explanation/synthesis-and-authority.md) — how extraction, grouping, authority ranks, and the `Lexicon` gate work.
