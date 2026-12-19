# CLI output shapes

This page defines the canonical JSON output schemas, exit codes, recovery error discriminants, and text-mode formatting rules for every `emery` command. It is for skill authors, CI scripts, and tool integrations consuming `--format json` or parsing error envelopes.

## Contents

- [Conventions](#conventions)
- [Exit codes](#exit-codes)
- [Recovery error codes](#recovery-error-codes)
- [Failure envelope](#failure-envelope)
- [Text-mode style](#text-mode-style)
- [Command output schemas](#command-output-schemas)
  - [`emery specify`](#emery-specify)
  - [`emery build`](#emery-build)
  - [`emery show <spec|design|amendment|change>`](#emery-show-specdesignamendmentchange)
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
| `2` | `not_found` | Missing revision, nothing staged, or Git repository/revision not found. |
| `3` | `server_error` | Claim gate or report gate violation, corrupted storage blob, or local I/O error. |
| `4` | `bad_gateway` | Upstream model backend error, Git remote error, or unreachable adapter registry. |
| `5` | `conflict` | Loader or store conflict (for example, two different digest pins for the same package), or a `specify` run a later one superseded. |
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
| `specify-source-required` | `1` | `specify` | No sources passed on the CLI and no `emery.toml` found. |
| `build-target-required` | `1` | `specify`, `build`, `show` | No `[target]` table in the file read or the project-root `emery.toml`, or no target adapter for `build`. |
| `adapter-reference` | `1` | `specify`, `build` | Adapter string is not an exact `namespace:name@version` package reference, or a `specify` source given by name matches no configured `[[source]]`. |
| `unsupported-version` | `1` | `specify`, `build` | Adapter component requires a newer `emery-version` than this binary supports. |
| `proposal-unresolved` | `1` | `specify`, `show change` | `specify`: top-ranked sources disagree, a top-ranked `contract` claim covers a requirement claim ID that names no requirement of the proposal or several, a claim could revise or withdraw two records, a scenario lacks an evidenced outcome, a retirement withdraws a requirement a proposed contract names, or a withdrawal names a contract. Correct the sources or ranks. Nothing is staged. `show change`: an edit the saved request makes conflicts with what is current (the current record matches neither its original nor its replacement, or the edited record is now retired), or the result breaks a link. The message opens `the change request for target` and names each conflicting record, or, when no edit conflicts, a broken link. Author the change again. |
| `proposal-stale` | `1` | `build` | The staged proposal no longer matches the target. If the branch moved during a build, the refusal names the observed standing and the candidate it did not publish. |
| `checkout-ahead` | `1` | `specify`, `build` | The repository's head (`HEAD`, or `origin/HEAD` for a clone) holds commits the result branch `emery/<target>` lacks, the tip among its ancestors. The message names both refs and both commits. |
| `checkout-diverged` | `1` | `specify`, `build` | The repository's head and the result branch each hold commits the other lacks. The message names both refs and both commits. |
| `target-unmanaged` | `1` | `specify`, `build`, `show` | The commit the target resolves to holds code and no `spec/`, so the target is neither new nor holds a specification. |
| `spec-incomplete` | `1` | All verbs reading the target | A document of the system specification is missing. |
| `spec-malformed` | `1` | All verbs reading the target | Invalid JSON, an unknown field (a version field among them), a broken record or link in the specification, or a document laid out otherwise than Emery writes it, naming the first line that differs. |
| `spec-ambiguous` | `1` | All verbs reading the target | Unexpected entries in `spec/`, a non-directory at `spec`, or a document that is not a regular file. |
| `retire-unmatched` | `1` | `specify` | A `retire` claim matches no standing requirement, or names a decision the current design does not hold. |
| `repository-required` | `1` | `specify`, `build`, `show` | `[target] repository = "."` is set, but the project directory is not a Git repository. |
| `base-not-sealed` | `1` | `specify`, `build` | `specify` or `build` found a project checkout (`repository = "."`) with no commit, which Emery never starts; or `build` found uncommitted changes outside `.emery/`. |
| `verify-failed` | `1` | `build` | The candidate copy lacks the exact staged documents, verification changed a tracked file, or the repair's verdict, like the first, has failed, skipped or missing checks. The message names the document, path or checks at issue, the candidate and its repository (and, after a repair, the candidate it repaired), and any copy left for inspection. |
| `secret-detected` | `1` | `build` | Secret gate caught a credential filename or token pattern in what the build or the initialisation wrote, or in a document of the staged proposal. A staged document is checked before any adapter loads, and the message then says the proposal `as staged carries a credential`; only a new `specify` clears it. Nothing is committed. |
| `spec-rewritten` | `1` | `build` | What the build or the initialisation wrote touches root-level `spec/`. |
| `spec-not-generated` | `2` | `show` | The target's repository is absent or has no commit, as before `emery specify` first runs for a new target. The message names a proposal staged for it. |
| `nothing-staged` | `2` | `show amendment`, `build` | No proposal is staged for the target. Where a run of `specify` claimed the target last, the message names it: one that has not finished or stopped early, or one whose sources change nothing. |
| `proposal-superseded` | `5` | `specify` | A later run of `specify` for the same target claimed it before this run finished. This run staged nothing, and the later run's claim and documents stand. |
| `revision-not-found` | `2` | `specify`, `build`, `show` | Remote Git repository URL or `revision` ref could not be found, or (`show amendment`) the target repository no longer holds the commit the proposal was drafted over, which the message names, or (`show change`) it no longer holds the commit the saved request was authored at, or what is current does not descend from it. |

---

## Failure envelope

On any error (exit codes `1`–`5`), Emery writes a flat JSON object to `stderr` when `--format json` is active:

```json
{
  "error": "specify-source-required",
  "message": "no sources",
  "exit-code": 1,
  "hint": "pass one or more sources to `emery specify`, or add `emery.toml`"
}
```

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `error` | `string` | Yes | Stable error discriminant (from the table above). |
| `message` | `string` | Yes | Human-readable description naming the specific rule, path, or adapter that failed. |
| `exit-code` | `number` | Yes | Process exit code (`1`, `2`, `3`, `4`, or `5`). |
| `hint` | `string` | Optional | Actionable recovery command or guidance. |

In `text` mode, the same failure is rendered on `stderr` as:

```text
error[specify-source-required]: no sources
  hint: pass one or more sources to `emery specify`, or add `emery.toml`
```

---

## Text-mode style

All text-mode formatters (`crates/cli/src/text.rs`) follow a uniform layout:

- **Result line first (lowercase, no trailing period):** `proposal 2c9f41d0… staged for target shop`, `built and verified proposal 5e1f9a0c… for target shop`.
- **Two-space indented detail lines:** `  base 9f8e7d6c on emery/shop`.
- **Explicit empty states:** Every empty state prints a lowercase line rather than silence.
- **Exception (`emery show`):** `emery show` outputs the raw Markdown projection alone with no status header so `emery show spec > spec.md` writes a clean Markdown file.

---

## Command output schemas

### `emery specify`

```json
{
  "target": "shop",
  "branch": "emery/shop",
  "base": "9f8e7d6c…",
  "result": "9f8e7d6c…",
  "proposal": "2c9f41d0…",
  "changes": [
    { "operation": "retire", "id": "REQ-001" },
    { "operation": "change", "id": "REQ-002" },
    { "operation": "change", "id": "ADR-001" }
  ],
  "repositories": [
    { "source": "upstream-api", "repository": "https://github.com/acme/api.git", "revision": "v2.3.0", "commit": "4e5f6a7b…" }
  ]
}
```

| Field | Type | Presence | Description |
| --- | --- | --- | --- |
| `target` | `string` | Always | The target the proposal is for. |
| `branch` | `string` | Always | The target's result branch, `emery/<target>`. |
| `base` | `string` | Always | The commit the proposal was drafted over: for a new target, the first commit this or an earlier run gave its repository. |
| `result` | `string` | Optional | Where the result branch stood. Omitted before the branch exists. |
| `proposal` | `string` | Optional | The staged proposal's ID: a SHA-256 over the target, the base commit, and the three documents. Omitted when the sources change nothing and nothing is staged. |
| `changes` | `{ operation, id }[]` | Always | Each record the proposal adds, changes, or retires against the base, compared by ID: `operation` is `add`, `change`, or `retire`, and `id` is `REQ-NNN`, `ADR-NNN` or `CON-NNN`. Requirements come first, then decisions, then contracts, each in ID order. Empty when nothing is staged. |
| `repositories` | `object[]` | Optional | Remote Git sources read (`{ source, repository, revision, commit }`). Omitted when empty. |

---

### `emery build`

```json
{
  "outcome": "published",
  "result": "7c1d2e3f…",
  "proposal": "5e1f9a0c…",
  "target": "shop",
  "repository": "./.emery/vcs/repos/shop",
  "branch": "emery/shop",
  "base": "1a2b3c4d…",
  "changes": [
    { "operation": "retire", "id": "REQ-001" },
    { "operation": "change", "id": "REQ-002" },
    { "operation": "change", "id": "ADR-001" }
  ],
  "keep": ["REQ-003"],
  "covered": ["REQ-001", "REQ-002", "ADR-001", "REQ-003"],
  "written": ["src/exports.mjs", "src/exports.test.mjs"],
  "candidate": "7c1d2e3f…",
  "checks": [
    {
      "name": "CSV route is gone",
      "obligation": "REQ-001",
      "command": "node --test exports.test.mjs",
      "status": "passed",
      "output": "ok 1 - csv export answers 404"
    },
    {
      "name": "count of two",
      "obligation": "REQ-002",
      "scenario": "SCN-002",
      "command": "node --test exports.test.mjs",
      "status": "passed",
      "output": "ok 3 - reports a count of 2"
    }
  ]
}
```

| Field | Type | Presence | Description |
| --- | --- | --- | --- |
| `proposal` | `string` | Always | ID of the proposal built. |
| `target` | `string` | Always | The target it was built for. |
| `repository` | `string` | Always | Target repository path (`"."` or `"./.emery/vcs/repos/<name>"`). |
| `branch` | `string` | Always | The target's result branch, `emery/<target>`. |
| `base` | `string` | Always | The commit the proposal was drafted over and the build started from. |
| `outcome` | `string` | Always | `published` or `already-published`. A rerun returns just this discriminator, `proposal`, `target`, `repository`, `branch`, `base` and `result`. |
| `result` | `string` | Always | Where the local result branch stands after the run. |
| `changes` | `{ operation, id }[]` | Published | Each record the proposal adds, changes, or retires, as `emery specify` reported it. |
| `keep` | `string[]` | Optional | On a target's first build over an existing specification, the records the proposal leaves as they were, kept standing; each kept requirement is among what the checks judged. |
| `initialised` | `string[]` | Optional | For a new target, the paths the initialisation scaffolded, sorted. |
| `covered` | `string[]` | Published | The record IDs the build reported satisfied. A report is never a verdict. |
| `uncovered` | `string[]` | Optional | The assignment's record IDs the build did not report satisfied. |
| `written` | `string[]` | Published | The paths the build changed, read from the tree rather than the report, sorted. The proposed documents are not among them. |
| `candidate` | `string` | Published | The commit verification judged; the same commit as `result`. |
| `checks` | `Check[]` | Published | Every check the verification reported, each passed: `{ name, obligation, scenario, command, status, output }`, `scenario` (the `SCN-NNN` of the requirement's scenario) omitted for a check of a record as a whole. |

---

### `emery show <spec|design|amendment|change>`

`show amendment` reads the proposal staged for the selected target, or fails with `nothing-staged`, and compares it with the specification at the commit it was drafted over:

```json
{
  "revision": "2c9f41d0…",
  "body": "---\nproposal: 2c9f41d0…\ntarget: shop\nbase: 9f8e7d6c…\n---\n\n# Changes\n\n3 changes: retire REQ-001, change REQ-002, change ADR-001\n…",
  "document": {
    "target": "shop",
    "base": { "commit": "9f8e7d6c…", "result": null },
    "changes": [
      { "operation": "retire", "id": "REQ-001", "old": { "id": "REQ-001", "subject": "orders.export-csv", "…": "…" } },
      { "operation": "change", "id": "REQ-002", "old": { "…": "…" }, "new": { "…": "…" } },
      { "operation": "change", "id": "ADR-001", "old": { "…": "…" }, "new": { "…": "…" } }
    ],
    "spec": { "requirements": ["…"] },
    "design": { "decisions": ["…"] },
    "contracts": { "contracts": ["…"] },
    "citations": { "REQ-001": [{ "source": "intent", "claim": "orders.export-csv", "path": null }] }
  }
}
```

| `document` field | Type | Description |
| --- | --- | --- |
| `target` | `string` | The target the proposal is for. |
| `base` | `{ commit, result }` | The commit the proposal was drafted over and where the result branch stood (`null` before it existed). |
| `changes` | `object[]` | One entry per record added, changed, or retired: `operation` (`add`, `change`, `retire`), `id`, `old` (the record at the base commit; absent for `add`), and `new` (the proposed record; absent for `retire`). Requirements come first, then decisions, then contracts, each in ID order. |
| `spec`, `design`, `contracts` | `object` | The complete proposed documents, as staged. |
| `citations` | `object` | The source claims that explain each record in `changes`, by record ID, and no other record. They explain; they bind nothing. |

#### `emery show change <number>`

`show change` reads one saved change request whole from the change store and resolves it against what is current for the selected target. `revision` is the proposal ID, the value a later approval names. The body opens with front matter naming the change, its state, the proposal, the target, `authored-at` and `base`.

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
    "notes": [],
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
    "numbered": { "REQ-NEW-1": "REQ-006" },
    "intervening": ["REQ-005"],
    "work-items": [{ "id": "csv", "title": "Retire CSV export", "description": "…", "records": ["REQ-001"], "depends-on": [] }],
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
| `target`, `title`, `intent`, `notes` | `string`, `string[]` | As the saved request holds them. |
| `authored-at` | `string` | The commit the request was first reconciled against. The review never changes it. |
| `base` | `string` | The commit the request was resolved against: what is current for the target. |
| `proposal` | `string` | The proposal ID, over the target, `base` and the three proposed documents. A new `base` gives a new ID, even when every operation still applies. Regrouping work items does not. |
| `moved` | `boolean` | Whether `base` differs from `authored-at`. |
| `already-applied` | `object[]` | The request's operations that change nothing at `base`, because what is current holds them already, each `{ operation, id }` as the request names it. Empty when every operation still applies. |
| `changes` | `object[]` | As for `amendment`. A requirement `change` also carries `scenarios`: the `SCN-NNN` IDs `added`, `revised` and `withdrawn`, which a reordering alone leaves empty. A contract `change` whose `content` differs also carries `diff`, a line diff of it in which each line opens with a space, `-` or `+`. Lines compare with their endings, and a line with no final newline is followed by `\ No newline at end of file`. |
| `affected` | `string[]` | Every requirement a contract edit applies to, before or after the change, edited or not, in ID order. |
| `numbered` | `object` | The permanent ID each placeholder addition took, by placeholder. |
| `intervening` | `string[]` | The records `base` holds that `authored-at` lacked: requirements, then decisions, then contracts. They are listed beside the request's additions for review and never matched to them. |
| `work-items`, `citations` | `object[]` | As the saved request holds them. Work items divide the work. They do not divide the review. |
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
