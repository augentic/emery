# CLI output shapes

This page defines the canonical JSON output schemas, exit codes, recovery error discriminants, and text-mode formatting rules for every `emery` command. It is for skill authors, CI scripts, and tool integrations consuming `--format json` or parsing error envelopes.

## Contents

- [Conventions](#conventions)
- [Exit codes](#exit-codes)
- [Recovery error codes](#recovery-error-codes)
- [Failure envelope](#failure-envelope)
- [Text-mode style](#text-mode-style)
- [Command output schemas](#command-output-schemas)
  - [`emery change`](#emery-change)
  - [`emery build`](#emery-build)
  - [`emery show <spec|design|change>`](#emery-show-specdesignchange)
  - [`emery completions <shell>`](#emery-completions-shell)

---

## Conventions

- **Flat JSON objects:** Every `--format json` success response is a single flat JSON object carrying command-specific fields at the top level. There is no `ok` boolean or `data` wrapper.
- **Key naming:** All JSON keys use `kebab-case`.
- **Relative paths:** File paths inside JSON envelopes are `/`‑separated strings relative to the repository root unless noted otherwise.
- **Stream separation:**
  - `stdout`: Semantic command result (text or JSON).
  - `stderr`: Failure envelopes and live tracing logs (`info` by default; adjusted via `-v`, `-q`, or `RUST_LOG`).

---

## Exit codes

`omnia_sdk::Error::exit_code` maps error classes 1:1 to process exit codes:

| Exit code | Error class | Meaning |
| --- | --- | --- |
| `0` | *(success)* | Command succeeded. |
| `1` | `bad_request` | Invalid input, configuration error, precondition failure, or gate rejection. |
| `2` | `not_found` | Missing revision, a change the store does not hold, or Git repository/revision not found. |
| `3` | `server_error` | Claim gate or report gate violation, corrupted storage blob, or local I/O error. |
| `4` | `bad_gateway` | Upstream model backend error, Git remote error, or unreachable adapter registry. |
| `5` | `conflict` | Loader or store conflict (for example, two different digest pins for the same package), a change another run wrote after this run read it (`change-moved`), or a write that landed over another edit (`change-overwritten`). |
| `64` | *(usage)* | Clap CLI usage error (unknown flag, a removed flag such as `--budget`, or a missing required argument). Printed on `stderr` with no JSON envelope (`EX_USAGE`). |

---

## Recovery error codes

When a command fails with exit code `1`–`5`, the `error` field in the failure envelope carries either one of the engine-specific `kebab-case` recovery codes below, a plugin loader code (`refused`, `not-found`, `invalid`, `unavailable`, `internal`, `conflict`), or a generic class (`bad_request`, `not_found`, `server_error`, `bad_gateway`, `conflict`):

### Plugin loader codes

| `error` | Exit | When it occurs |
| --- | --- | --- |
| `not-found` | `3` | The adapter is missing from `~/.emery/adapters/` and the `emery` registry fetch did not apply (unrouted namespace, wrong store filename, or unpublished `emery:*` version). |
| `invalid` | `3` | The bytes are not a loadable raw Wasm component (for example, a precompiled `.cwasm` artifact or a mismatched WIT export). |
| `refused` | `1` | A configured `digest` pin does not match the stored or fetched `.wasm` bytes, or the loader rejected the package for another policy reason. |
| `unavailable` | `4` | The registry is unreachable or the requested release is not published. |
| `conflict` | `5` | The run names incompatible pins for the same package (for example, two different digests). |
| `internal` | `3` | An unexpected loader failure after the bytes were read. |

### Engine recovery codes

| `error` discriminant | Exit | Raised by | When it occurs |
| --- | --- | --- | --- |
| `change-source-required` | `1` | `change` | No sources passed on the CLI and no `emery.toml` found. |
| `build-target-required` | `1` | `change`, `build`, `show` | No `[target]` table in the file read or the project-root `emery.toml`, or no target adapter for `build`. |
| `adapter-reference` | `1` | `change`, `build` | Adapter string is not an exact `namespace:name@version` package reference, or a `change` source given by name matches no configured `[[source]]`. |
| `unsupported-version` | `1` | `change`, `build` | Adapter component exports its axis interface at another `emery:adapter` version than this binary binds, and the message names both and says which is older; or it requires a newer `emery-version` than this binary supports. |
| `proposal-unresolved` | `1` | `change`, `show change`, `build` | `change`: top-ranked sources disagree, a top-ranked `contract` claim covers a requirement claim ID that names no requirement of the proposal or several, a claim could revise or withdraw two records, a scenario lacks an evidenced outcome, no scenario shows a default a claim states for an input left out, a `keep-only` claim lands on no standing requirement, a retirement withdraws a requirement a proposed contract names, a withdrawal names a contract beside another record, or a withdrawal names a decision or contract beside a behaviour it names by no record ID. Correct the sources or ranks. Ordinary refinement refuses changed originals. Reconciliation refuses unrelated edits: make those separately with ordinary refinement. Nothing is saved. `change --example`: a file that is not a nonempty array of entries, an unknown field, a malformed example, or a requirement neither current nor added by the change, or one it retires; the message opens `the example files leave the change unresolved, so nothing was saved` and names every entry at fault (`` `orders.json` entry 2 ``). `show change`, `build` and `change --milestone`: an edit conflicts with what is current or breaks a link. For overlapping edits of an open local change, use `emery change <number> --reconcile <source>...` and review again. `show change`: an open change still holds records a completed milestone delivered; the message opens `the change still holds records a completed milestone delivered`, names the milestone, and closes with the `emery change <number> --milestone` command that brings it up to date, carrying the run's `--config`. |
| `change-reconcile-unsupported` | `1` | `change` | The opened store lacks conditional updates. Reconciliation refuses before authoring or writing. Read the request and author a new change on a writable store. |
| `proposal-stale` | `1` | `build` | The change resolves to another proposal than the one `--proposal` names, because it was edited or what is current moved since the review; the message names both IDs and the commit. Or the result branch moved during the build: the refusal names the observed standing and the candidate it did not publish. Or the change was delivered as another proposal: the message names that proposal, its commit, and the one `--proposal` names. `detail` carries the IDs and commits named ([Failure detail](#failure-detail)). |
| `checkout-ahead` | `1` | `change`, `build` | The repository's head (`HEAD`, or `origin/HEAD` for a clone) holds commits the result branch `emery/<target>` lacks, the tip among its ancestors. The message names both refs and both commits. |
| `checkout-diverged` | `1` | `change`, `build` | The repository's head and the result branch each hold commits the other lacks. The message names both refs and both commits. |
| `target-unmanaged` | `1` | `change`, `build`, `show` | The commit the target resolves to holds code and no `spec/`, so the target is neither new nor holds a specification. |
| `spec-incomplete` | `1` | All verbs reading the target | A document of the system specification is missing. |
| `spec-malformed` | `1` | All verbs reading the target | Invalid JSON, an unknown field (a version field among them), a broken record or link in the specification, or a document laid out otherwise than Emery writes it, naming the first line that differs. |
| `spec-ambiguous` | `1` | All verbs reading the target | Unexpected entries in `spec/`, a non-directory at `spec`, or a document that is not a regular file. |
| `retire-unmatched` | `1` | `change` | A `retire` claim matches no standing requirement, or names a scenario, decision or contract the current specification does not hold. |
| `repository-required` | `1` | `change`, `build`, `show` | `[target] repository = "."` is set, but the project directory is not a Git repository. |
| `checkout-uncommitted` | `1` | `change`, `build` | `change` or `build` found a project checkout (`repository = "."`) with no commit, which Emery never starts; or `build` found uncommitted changes outside `.emery/`. |
| `verify-failed` | `1` | `build` | The candidate copy lacks the exact proposed documents, verification changed a tracked file, or the repair's verdict, like the first, has failed, skipped, unsupported or missing checks, a missing one including a scenario check that names no contract it is judged against and a recorded example no check replays. The message names the document, path or checks at issue, the candidate and its repository (and, after a repair, the candidate it repaired), and any copy left for inspection. `detail` carries the same as data, with every check of the last verdict ([Failure detail](#failure-detail)). |
| `secret-detected` | `1` | `change`, `build` | Secret gate caught a credential. For `change`, a token pattern in the request the run would save, in any part a store keeps: the message says the change request `carries a credential, so nothing was saved` and names each part (`title`, `intent`, a record as `base REQ-001` or `proposed CON-NEW-1`, `work item N` or `citation N`). For `change --example`, a credential in an entry is named by the contract it would be added as (`proposed CON-NEW-1`). When only `base` records carry it, as Git holds them, the message instead says `the target's specification already carries a credential in the records this change edits`, since no source can clear it. No request is saved, and a refined change keeps its earlier version. For `build`, a credential filename or token pattern in what the build or the initialisation wrote, or in a document of the proposal. A proposed document is checked before any adapter loads, and the message then says the proposal `as proposed carries a credential`; only a refined change, reviewed again, clears it. A refused build commits nothing. |
| `spec-rewritten` | `1` | `build` | What the build or the initialisation wrote touches root-level `spec/`. |
| `spec-not-generated` | `2` | `show`, `build`, `change --milestone` | The target's repository is absent or has no commit, as before `emery change` first runs for a new target. |
| `change-closed` | `1` | `change`, `build` | The numbered change is completed or abandoned, so it cannot be refined, abandoned or divided into milestones (`--milestone`). An abandoned change cannot be built; a completed one is refused by `build` only when the result branch does not hold its recorded commit, or that commit carries no receipt of that delivery or does not recompute to its proposal, which the message names. It stays readable. |
| `change-moved` | `5` | `change`, `build` | Another run wrote the numbered change after this run read it, and that version stands; nothing was saved over it. A build checks again just before publication and then publishes nothing; if the write lands just after publication, the message says the result branch moved and the change was not completed. A retry of a delivered change edited since refuses the same way, naming the delivered commit. |
| `destination-unconfirmed` | `1` | `change`, `build` | The `github` store would write to a repository this run has not confirmed, a build's completion included. The message names it, says whether it is public, internal or private, and gives the value to pass as `--confirm`; when `--confirm` named another, it says so. A renamed or replaced repository, or one whose visibility changed since, asks again. Nothing is written, a new change is refused before any source runs, and a build before any adapter loads. A destination that changes during a build is refused at the completion's re-read, after publication: the message opens by naming the published commit, and the change was not completed. |
| `change-uncertain` | `3` | `change`, `build` | The `github` store cannot tell whether a write landed: the reply was lost and the issue's history shows no edit holding the body sent, shows several, or cannot be read. The message names the change written, or says it was a new change; the write may be an earlier run's, which this run settled before its own. Read the change, or list the target's changes, before writing again. The store keeps the write in its journal and never writes or creates it again blind. A lost creation is settled by the next creation of the same request; a lost edit by the next write to the repository, which reports an outcome the history still cannot show once more. For a build, the write is the change's completion and the message names the published commit; the same build run again completes the change only if it is still open. |
| `change-overwritten` | `5` | `change`, `build` | The write landed, over an edit, close, reopen or rename another hand made after this run read the change. The message names the change, what happened, who did it and when, and whether the issue's history still holds what the write replaced. For a build, the message names the published commit and says whether the change was completed: by this completion; not, when the write was an earlier one the store settled first; or unknown, when the change could not be read back afterwards. |
| `revision-not-found` | `2` | `change`, `build`, `show` | Remote Git repository URL or `revision` ref could not be found, or (`show change`, `build`) the target repository no longer holds the commit the saved request was authored at, or what is current does not descend from it. Or (`show change`) the result branch no longer reaches the commit that delivered a completed change, or (`change --milestone`) a completed milestone the change would be carried forward past: the message names the change and the proposal and commit the store records, and closes `no longer holds, so its delivery cannot be shown`. |

---

## Failure envelope

On any error (exit codes `1`–`5`), Emery writes a flat JSON object to `stderr` when `--format json` is active:

```json
{
  "error": "change-source-required",
  "message": "no sources",
  "exit-code": 1,
  "hint": "pass one or more sources to `emery change`, or add `[[source]]` tables to `emery.toml`"
}
```

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `error` | `string` | Yes | Stable error discriminant (from the table above). |
| `message` | `string` | Yes | Human-readable description naming the specific rule, path, or adapter that failed. |
| `exit-code` | `number` | Yes | Process exit code (`1`, `2`, `3`, `4`, or `5`). |
| `detail` | `object` | Optional | The failure as data, for the codes that carry it ([Failure detail](#failure-detail)). Absent on every other failure. |
| `hint` | `string` | Optional | Actionable recovery command or guidance. |

In `text` mode, the same failure is rendered on `stderr` as:

```text
error[change-source-required]: no sources
  hint: pass one or more sources to `emery change`, or add `[[source]]` tables to `emery.toml`
```

Text mode prints the message and hint alone, never the detail.

### Failure detail

`verify-failed` and `proposal-stale` carry a `detail` object, so a client relays what failed without parsing the message. The message stays as it was. Other codes carry no `detail`.

A `verify-failed` detail:

| Field | Type | Present | Description |
| --- | --- | --- | --- |
| `proposal` | `string` | Always | The proposal ID built. |
| `base` | `string` | Always | The commit the build started from. |
| `candidate` | `string` | Always | The candidate commit judged. |
| `repository` | `string` | Always | The repository holding the candidate, as a path beneath the project root. |
| `tree` | `string` | When a tree is left | The verification copy left for inspection. |
| `repaired` | `string` | After a repair | The failed candidate the judged one repaired. |
| `checks` | `array` | When the verdict did not pass | Every check of the last verdict, each shaped as in [`emery build`](#emery-build)'s `checks`, whatever its `status`. |
| `failed` | `array` | When the verdict did not pass | Zero-based indices into `checks` of the checks that prevented the verdict from passing, in order. Use these rather than filtering by `status`: a contract check can be `unsupported` yet [proven by its consumers](../explanation/builds.md#evidence-of-conformance). |
| `unjudged` | `array` | When the verdict did not pass | Each record, or scenario of one, no check judged: `obligation`, and `scenario` and `contract` where the check had to name them, or `example` where it had to replay that [recorded example](../explanation/builds.md#recorded-examples). |
| `rewritten` | `array` | When the verification changed the tree | Each tracked path the verification changed. |
| `document` | `string` | When the copy lacks a document | The `spec/` document the candidate copy does not hold byte for byte as approved. |

```json
{
  "error": "verify-failed",
  "message": "the verification of proposal `5b7df6d6…` did not pass:\n…",
  "detail": {
    "proposal": "5b7df6d6…",
    "base": "9f8e7d6c…",
    "candidate": "3ea1ed01…",
    "repaired": "c4add1da…",
    "repository": ".",
    "tree": "./.emery/vcs/worktrees/builder.1",
    "checks": [
      {"name": "count", "obligation": "REQ-002", "scenario": "SCN-002", "command": "npm test", "status": "failed", "provenance": "code", "output": "expected count 2, got undefined"}
    ],
    "failed": [0],
    "unjudged": [
      {"obligation": "REQ-002", "scenario": "SCN-001", "contract": "CON-001"},
      {"obligation": "ADR-001"}
    ]
  },
  "exit-code": 1,
  "hint": "inspect the tree the message names under `.emery/vcs/worktrees/`, then re-run `emery build`; a needed repair is the build's to make, never the verification's"
}
```

A `proposal-stale` detail names what the refusal compared, by where it arose:

| Arose | Fields |
| --- | --- |
| The change resolves to another proposal | `proposal` (the ID `--proposal` names), `resolved` (the ID the change resolves to now), `base` (the commit it resolved against), and `approved-base` (the commit the approval was resolved over) only where the change's own authored-at commit and the resolved documents give the approved ID. |
| The change was delivered as another proposal | `proposal` (the ID `--proposal` names), `delivered` (the proposal the delivery names), `commit` (the delivering commit). |
| The result branch moved before publication | `branch`, `tip` (where it stands now, `null` when absent), `candidate` (the verified commit left unpublished), `repaired` (the failed candidate, after a repair), `repository`, and `tree` when the verification copy is left. |

---

## Text-mode style

All text-mode formatters (`crates/cli/src/text.rs`) follow a uniform layout:

- **Result line first (lowercase, no trailing period):** `opened change 3 for target shop`, `published change 3 (proposal 5e1f9a0c…) for target shop`, `already published change 3 (proposal 5e1f9a0c…) for target shop`.
- **Two-space indented detail lines:** `  authored at 9f8e7d6c`.
- **Explicit empty states:** Every empty state prints a lowercase line rather than silence.
- **Exception (`emery show`):** `emery show` outputs the raw Markdown projection alone with no status header so `emery show spec > spec.md` writes a clean Markdown file.

---

## Command output schemas

### `emery change`

Every result is tagged by `outcome`. Opening or refining a change:

```json
{
  "outcome": "opened",
  "change": 3,
  "version": "8b1a…",
  "target": "shop",
  "authored-at": "9f8e7d6c…",
  "changes": [
    { "operation": "retire", "id": "REQ-001" },
    { "operation": "change", "id": "REQ-002" },
    { "operation": "add", "id": "REQ-NEW-1" }
  ],
  "uncovered": [],
  "repositories": [
    { "source": "upstream-api", "repository": "https://github.com/acme/api.git", "revision": "v2.3.0", "commit": "4e5f6a7b…" }
  ]
}
```

| `outcome` | Field | Type | Description |
| --- | --- | --- | --- |
| `opened`, `refined` | `change` | `number` | The change's number, the same through every edit. |
| | `milestone-of` | `number` | Only for `opened` by `--milestone`: the change this one was opened from as a milestone. Absent for any other change. |
| | `carried` | `number[]` | Only for `opened` by `--milestone`: the completed milestones the run brought the larger change up to date with first, in number order. Absent when there are none. |
| | `version` | `string` | The version saved, which the next write must observe. |
| | `target` | `string` | The target. |
| | `authored-at` | `string` | The commit the change was opened or last reconciled against. Ordinary refinement keeps it. |
| | `dropped` | `string[]` | Only when reconciliation drops conflicting edits: their record IDs. `changes` can be empty in this case. |
| | `added-in-git` | `object` | Only when reconciliation, or a carry by `--milestone`, advances past additions in Git (a carry leaving out what its milestones delivered): permanent IDs mapped to requirement subjects, decision titles or contract names. |
| | `added-by-change` | `object` | When `added-in-git` is present and the request keeps additions: placeholders mapped to subjects, titles or names for comparison. |
| | `changes` | `{ operation, id }[]` | Each record the run added, changed, or retired against what it refined, compared by ID: `operation` is `add`, `change`, or `retire`, and `id` a permanent ID or, for an addition, its placeholder (`REQ-NEW-1`). Requirements come first, then decisions, then contracts. |
| | `uncovered` | `{ operation, id }[]` | Each operation of the change no work item names. |
| | `repositories` | `object[]` | Remote Git sources read (`{ source, repository, revision, commit }`). Omitted when empty. |
| `unchanged` | `target`, `change`, `repositories` | | The sources change nothing, so nothing was saved; `change` is the number a refinement named. |
| `read` | `change`, `version`, `state`, `delivery`, `digest`, `milestone-of`, `milestones`, `request` | | One change, read whole without resolving it: `state` is `open`, `completed` or `abandoned`, `delivery` (`{ id, digest, proposal, commit }`, the change, the digest of the request built, the proposal and the commit that delivered it) is present for a completed change, and `request` is the saved [change request](../glossary.md#change-request). `milestone-of` (`number`) is the change this one was opened from as a milestone, absent for any other change. `milestones` (`object[]`) is each milestone opened from this change, as `{ change, state }`, in number order, absent when none was opened. |
| `milestone-open` | `target`, `change`, `milestones` | | A milestone opened from `change` is still open, so nothing was saved: `milestones` lists each open one, as `{ change, state }`. |
| `milestone-last` | `target`, `change`, `carried`, `added-in-git`, `added-by-change` | | The `[plan]` table does not divide `change`, so nothing was opened: it is its own last milestone, reviewed and built under its own number. `carried` (`number[]`) lists the completed milestones the run brought it up to date with, in number order, empty when there were none. `added-in-git` and `added-by-change` are as for `opened`. |
| `listed` | `target`, `changes` | | The target's open changes in number order, each `{ id, version, title }`. |
| `abandoned` | `target`, `change` | | The change abandoned. Git is unchanged. |

---

### `emery build`

```json
{
  "change": 3,
  "proposal": "5e1f9a0c…",
  "result": "7c1d2e3f…",
  "target": "shop",
  "repository": "./.emery/vcs/repos/shop",
  "branch": "emery/shop",
  "base": "1a2b3c4d…",
  "outcome": "published",
  "changes": [
    { "operation": "retire", "id": "REQ-001" },
    { "operation": "change", "id": "REQ-002" },
    { "operation": "change", "id": "ADR-001" }
  ],
  "keep": ["REQ-003"],
  "unproven": ["REQ-002", "REQ-003"],
  "covered": ["REQ-001", "REQ-002", "ADR-001", "REQ-003"],
  "written": ["src/exports.mjs", "src/exports.test.mjs"],
  "checks": [
    {
      "name": "CSV route is gone",
      "obligation": "REQ-001",
      "command": "node --test exports.test.mjs",
      "status": "passed",
      "provenance": "code",
      "output": "ok 1 - csv export answers 404"
    },
    {
      "name": "count of two",
      "obligation": "REQ-002",
      "scenario": "SCN-002",
      "command": "node --test exports.test.mjs",
      "status": "passed",
      "provenance": "model",
      "output": "ok 3 - reports a count of 2"
    }
  ]
}
```

| Field | Type | Presence | Description |
| --- | --- | --- | --- |
| `change` | `number` | Always | The change delivered, now completed. |
| `proposal` | `string` | Always | ID of the approved proposal delivered. |
| `target` | `string` | Always | The target it was built for. |
| `repository` | `string` | Always | Target repository path (`"."` or `"./.emery/vcs/repos/<name>"`). |
| `branch` | `string` | Always | The target's result branch, `emery/<target>`. |
| `base` | `string` | Always | The commit the change was resolved against and the build started from. |
| `result` | `string` | Always | The candidate commit verification judged, on the local result branch: its tip after a `published` build, and reachable from it after `already-published`. |
| `outcome` | `string` | Always | `published` when this run built, verified and published `result`; `already-published` when the result branch already delivered the change, proven from Git, so this run built nothing and only completed the change if it was open. The fields below are present only for `published`. |
| `changes` | `{ operation, id }[]` | `published` | Each record the proposal adds, changes, or retires, by permanent ID. |
| `keep` | `string[]` | Optional | The records the proposal leaves as they were that the build kept standing: on any build, every requirement; on a target's first build over an existing specification, every one; and on a build that adds, changes, or retires a definition contract, every decision. The checks judged each kept requirement, with a replay of each of its recorded examples, and each kept decision where a definition changed. |
| `unproven` | `string[]` | Optional | For `published`, every added, changed or kept requirement without a passing replay decided by code, in ID order: its checks rest on the build's own tests or a model's reading. Omitted when empty. Publication does not depend on it. |
| `initialised` | `string[]` | Optional | For a new target, the paths the initialisation scaffolded, sorted. |
| `covered` | `string[]` | `published` | The record IDs the build reported satisfied. A report is never a verdict. |
| `uncovered` | `string[]` | Optional | The assignment's record IDs the build did not report satisfied. |
| `written` | `string[]` | `published` | The paths the build changed, read from the tree rather than the report, sorted. The proposed documents are not among them. |
| `checks` | `Check[]` | `published` | Every check the verification reported, each passed, or `unsupported`, naming what it cannot check, for a contract its consumers' checks proved: `{ name, obligation, scenario, contracts, example, command, status, provenance, output }`, `provenance` (who decided the check: `code` where the adapter's code decided it, from a rule or a command it ran, or `model` where a model read the tree; a replay marked `model` fails the verdict), `scenario` (the `SCN-NNN` of the requirement's scenario) omitted for a check of a record as a whole, `contracts` (the `CON-NNN` IDs the check shows its requirement honours) omitted when empty, and `example` (the `CON-NNN` of the [recorded example](../explanation/builds.md#recorded-examples) the check replays) omitted for any check but a replay. |

A retry that finds the change already published reports the delivery alone:

```json
{
  "change": 3,
  "proposal": "5e1f9a0c…",
  "result": "7c1d2e3f…",
  "target": "shop",
  "repository": "./.emery/vcs/repos/shop",
  "branch": "emery/shop",
  "base": "1a2b3c4d…",
  "outcome": "already-published"
}
```

---

### `emery show <spec|design|change>`

#### `emery show change <number>`

`show change` reads one saved change request whole from the change store and resolves an open or abandoned one against what is current for the selected target. A completed one is shown as delivered: once Git proves the commit the store records delivered it, the request is resolved against that commit's first parent, as its build was, and must yield the recorded proposal ([reviewing a completed change](cli/show.md#reviewing-a-completed-change)). A recorded commit the result branch reaches that carries no receipt of the delivery, or does not resolve to its proposal, is refused with `bad_request`: the delivery cannot be confirmed. `revision` is the proposal ID, the value `emery build --proposal` names. For an open change alone, the text output ends with a command: the build command for that ID, or, for a change the `[plan]` table divides, the `emery change <number> --milestone` command that opens its next milestone; the JSON `body` holds the Markdown alone. The body opens with front matter naming the change, its state, the proposal, the target, `authored-at`, `base` and, for a completed change, the delivery `commit`.

```json
{
  "revision": "19c30c59…",
  "body": "---\nchange: 142\nstate: open\nproposal: 19c30c59…\ntarget: shop\nauthored-at: 1a2b3c4d…\nbase: 9f8e7d6c…\n---\n\n# Change 142: Retire CSV and count exported orders\n…",
  "document": {
    "change": 142,
    "state": "open",
    "target": "shop",
    "title": "Retire CSV and count exported orders",
    "intent": "Retire CSV export. Show how many orders the JSON export returned, including zero.",
    "authored-at": "1a2b3c4d…",
    "base": "9f8e7d6c…",
    "proposal": "19c30c59…",
    "moved": true,
    "already-applied": [],
    "changes": [
      { "operation": "retire", "id": "REQ-001", "old": { "…": "…" } },
      { "operation": "change", "id": "REQ-002", "old": { "…": "…" }, "new": { "…": "…" },
        "scenarios": { "added": ["SCN-004"], "revised": ["SCN-002"], "withdrawn": ["SCN-003"] } },
      { "operation": "add", "id": "REQ-006", "new": { "…": "…" } },
      { "operation": "change", "id": "CON-003", "old": { "…": "…" }, "new": { "…": "…" },
        "diff": "-A JSON object with an `orders` array.\n+A JSON object with an `orders` array and an integer `orderCount` equal to its length.\n" }
    ],
    "affected": ["REQ-002"],
    "unproven": ["REQ-002", "REQ-006"],
    "numbered": { "REQ-NEW-1": "REQ-006" },
    "intervening": ["REQ-005"],
    "work-items": [{ "id": "csv", "title": "Retire CSV export", "description": "…", "records": ["REQ-001"] }],
    "citations": [],
    "spec": { "requirements": ["…"] },
    "design": { "decisions": ["…"] },
    "contracts": { "contracts": ["…"] }
  }
}
```

| `document` field | Type | Description |
| --- | --- | --- |
| `change` | `number` | The change's number in the store. |
| `state` | `string` | `open`, `completed` or `abandoned`. |
| `target`, `title`, `intent` | `string` | As the saved request holds them. |
| `authored-at` | `string` | The commit the request was opened or last reconciled against. The review never changes it. |
| `base` | `string` | The commit the request was resolved against: what is current for the target, or, for a completed change, the first parent of the commit that delivered it. |
| `commit` | `string` | A completed change alone: the commit that delivered it, which the result branch reaches. |
| `milestone-of` | `number` | A milestone alone: the change it was opened from. |
| `proposal` | `string` | The proposal ID, over the target, `base` and the three proposed documents. A new `base` gives a new ID, even when every operation still applies. Regrouping work items does not. |
| `moved` | `boolean` | Whether `base` differs from `authored-at`. |
| `already-applied` | `object[]` | The request's operations that change nothing at `base`, because what is current holds them already, each `{ operation, id }` as the request names it. Empty when every operation still applies. |
| `changes` | `object[]` | One entry per record added, changed, or retired: `operation` (`add`, `change`, `retire`), `id`, `old` (the record as `base` holds it; absent for `add`), and `new` (the proposed record; absent for `retire`). Requirements come first, then decisions, then contracts, each in ID order. A requirement `change` also carries `scenarios`: the `SCN-NNN` IDs `added`, `revised` and `withdrawn`, which a reordering alone leaves empty. A contract `change` whose `content` differs also carries `diff`, a line diff of it in which each line opens with a space, `-` or `+`. Lines compare with their endings, and a line with no final newline is followed by `\ No newline at end of file`. |
| `affected` | `string[]` | Every requirement a contract edit applies to, before or after the change, edited or not, in ID order. |
| `unproven` | `string[]` | Every requirement in the proposed specification that no recorded example names, in ID order. Empty when every requirement has an example. A retired requirement is never listed. |
| `numbered` | `object` | The permanent ID each placeholder addition took, by placeholder. |
| `intervening` | `string[]` | The records `base` holds that `authored-at` lacked: requirements, then decisions, then contracts. They are listed beside the request's additions for review and never matched to them. |
| `work-items`, `citations` | `object[]` | As the saved request holds them. Work items divide the work. They do not divide the review. |
| `milestones` | `object[]` | Only for an open change the `[plan]` table divides: each milestone in delivery order as `{ records, requirements, scenarios, examples }`. `records` lists the IDs it holds as the request names them, and the rest are counts of what it adds. |
| `spec`, `design`, `contracts` | `object` | The complete proposed documents. |

The following schemas describe **current** documents, not the proposal review.

```json
{
  "revision": "9f8e7d6c…",
  "body": "---\ncommit: 9f8e7d6c…\n---\n\n# Specification\n…",
  "document": {
    "requirements": [
      {
        "id": "REQ-001",
        "subject": "session.timeout",
        "statement": "Sessions expire after 30 minutes of inactivity.",
        "scenarios": [
          {
            "id": "SCN-001",
            "name": "Expire an idle session",
            "given": ["a session idle for 30 minutes"],
            "when": "the session is used",
            "then": ["the session is refused as expired"]
          }
        ]
      }
    ]
  }
}
```

#### Top-level `ShowOutput` fields

| Field | Type | Description |
| --- | --- | --- |
| `revision` | `string` | The Git commit read. |
| `body` | `string` | Rendered Markdown projection (identical to `text` mode output). |
| `document` | `object` | The typed `spec.json` or `design.json`. |

#### `document` schema by artifact

Both views require a complete [system specification](../glossary.md#system-specification). The contracts document is validated but not included in either view. See [shared specification records](adapters.md#shared-specification-records-emeryspec) for the record fields.

| Artifact | Top-level `document` fields |
| --- | --- |
| `spec` | `requirements` (ordered requirements with named scenarios) |
| `design` | `decisions` (ordered architectural decisions) |

---

### `emery completions <shell>`

Writes the raw shell completion script for `<shell>` (`bash`, `zsh`, `fish`, `elvish`, `powershell`) directly to `stdout` without a JSON envelope.
