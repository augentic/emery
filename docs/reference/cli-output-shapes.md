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
  - [`emery show <spec|design|amendment>`](#emery-show-specdesignamendment)
  - [`emery roadmap`](#emery-roadmap)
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
| `5` | `conflict` | Loader or store conflict (for example, two different digest pins for the same package), a `specify` run a later one superseded, or a `roadmap` publication that stopped on GitHub state it will not overwrite or guess at. |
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
| `build-target-required` | `1` | `specify`, `build`, `show`, `roadmap` | No `[target]` table in the file read or the project-root `emery.toml`, or no target adapter for `build`. |
| `adapter-reference` | `1` | `specify`, `build` | Adapter string is not an exact `namespace:name@version` package reference, or a `specify` source given by name matches no configured `[[source]]`. |
| `unsupported-version` | `1` | `specify`, `build` | Adapter component requires a newer `emery-version` than this binary supports. |
| `proposal-unresolved` | `1` | `specify` | Top-ranked sources disagree (including on bound data), a claim could revise or withdraw two records, a scenario lacks an evidenced outcome, or the record's data cannot be supplied. Correct the sources or ranks, inline a smaller range, or supply the referenced file in the target base. Nothing is staged. |
| `proposal-stale` | `1` | `build`, `roadmap` | The staged proposal no longer matches the target. If the branch moved during a build, the refusal names the observed standing and the candidate it did not publish. An already-published proposal succeeds for `build` but is stale for `roadmap`. Under `roadmap`, also: another proposal was staged in place of the one the call pinned while it ran; nothing more is saved or written. A breakdown saved for an earlier proposal is not stale: the call reconciles it. |
| `checkout-ahead` | `1` | `specify`, `build` | The repository's head (`HEAD`, or `origin/HEAD` for a clone) holds commits the result branch `emery/<target>` lacks, the tip among its ancestors. The message names both refs and both commits. |
| `checkout-diverged` | `1` | `specify`, `build` | The repository's head and the result branch each hold commits the other lacks. The message names both refs and both commits. |
| `target-unmanaged` | `1` | `specify`, `build`, `show` | The commit the target resolves to holds code and no `spec/`, so the target is neither new nor holds a specification. |
| `spec-legacy` | `1` | `specify`, `build` | The commit holds grammar 10 documents, which are never amended in place or adopted as a grammar 11 pair, however they were sealed or built. |
| `spec-incomplete` | `1` | All verbs reading the target | A required document is missing from the grammar 11 pair or grammar 12 system specification. |
| `spec-malformed` | `1` | All verbs reading the target | Invalid JSON, an unknown field, or a broken record or link in the specification. |
| `spec-unsupported` | `1` | All verbs reading the target | Unsupported or mixed grammar stamps. Also returned by `specify`, `build` and `roadmap` on a valid grammar 12 system specification, which is read-only. |
| `spec-ambiguous` | `1` | All verbs reading the target | Unexpected entries in `spec/`, a non-directory at `spec`, or a document that is not a regular file. |
| `retire-unmatched` | `1` | `specify` | A `retire` claim matches no standing requirement, or names a decision the current design does not hold. |
| `spec-mismatch` | `1` | All verbs reading the target | Grammar 10 documents at the target's commit read as no one revision: tampered JSON, or hand-merged conflict state. |
| `repository-required` | `1` | `specify`, `build`, `show` | `[target] repository = "."` is set, but the project directory is not a Git repository. |
| `base-not-sealed` | `1` | `specify`, `build` | `specify` or `build` found a project checkout (`repository = "."`) with no commit, which Emery never starts; or `build` found uncommitted changes outside `.emery/`. |
| `verify-failed` | `1` | `build` | The candidate copy lacks the exact staged pair or a file one of its records binds by digest, verification changed a tracked file, or the repair's verdict, like the first, has failed, skipped or missing checks. The message names the document, path or checks at issue, the candidate and its repository (and, after a repair, the candidate it repaired), and any copy left for inspection. |
| `secret-detected` | `1` | `build`, `roadmap` | Secret gate caught a credential filename or token pattern in what the build or the initialisation wrote, or in a document of the staged proposal; for `roadmap`, in `--feedback`, before any model turn or write, or in an issue's title or body, before it is sent. A staged document is checked before any adapter loads, and the message then says the proposal `as staged carries a credential`; only a new `specify` clears it. Nothing is committed. |
| `spec-rewritten` | `1` | `build` | What the build or the initialisation wrote touches root-level `spec/`. |
| `spec-not-generated` | `2` | `show` | The target's repository is absent or has no commit, as before `emery specify` first runs for a new target. The message names a proposal staged for it. |
| `nothing-staged` | `2` | `show amendment`, `build`, `roadmap` | No proposal is staged for the target. Where a run of `specify` claimed the target last, the message names it: one that has not finished or stopped early, or one whose sources change nothing. |
| `issue-conflict` | `5` | `roadmap` | An issue Emery would update no longer stands as it last applied it (title, body, repository, or card); the message names each issue. Nothing was written to GitHub. |
| `publish-uncertain` | `5` | `roadmap` | An issue whose create may have landed is carried by no issue, by several, or cannot be searched for, or its card on the board is archived. The message names how far each item got. |
| `projection-missing` | `5` | `roadmap` | This workspace holds no publishing state for the target, yet issues of the repository carry its markers, or more match than one search reads. Nothing was written. |
| `proposal-superseded` | `5` | `specify` | A later run of `specify` for the same target claimed it before this run finished. This run staged nothing, and the later run's claim and documents stand. |
| `revision-not-found` | `2` | `specify`, `build`, `show` | Remote Git repository URL or `revision` ref could not be found, or (`show amendment`) the target repository no longer holds the commit the proposal was drafted over, which the message names. |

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
| `proposal` | `string` | Optional | The staged proposal's ID: a SHA-256 over the target, the base commit, and both documents. Omitted when the sources change nothing and nothing is staged. |
| `changes` | `{ operation, id }[]` | Always | Each record the proposal adds, changes, or retires against the base, compared by ID: `operation` is `add`, `change`, or `retire`, and `id` is `REQ-NNN` or `ADR-NNN`. Requirements come first, then decisions, each in ID order. Empty when nothing is staged. |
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
      "scenario": 2,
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
| `keep` | `string[]` | Optional | On a target's first build over an existing pair, the records the proposal leaves as they were, kept standing; each kept requirement is among what the checks judged. |
| `initialised` | `string[]` | Optional | For a new target, the paths the initialisation scaffolded, sorted. |
| `covered` | `string[]` | Published | The record IDs the build reported satisfied. A report is never a verdict. |
| `uncovered` | `string[]` | Optional | The assignment's record IDs the build did not report satisfied. |
| `written` | `string[]` | Published | The paths the build changed, read from the tree rather than the report, sorted. The proposed pair is not among them. |
| `candidate` | `string` | Published | The commit verification judged; the same commit as `result`. |
| `checks` | `Check[]` | Published | Every check the verification reported, each passed: `{ name, obligation, scenario, command, status, output }`, `scenario` (1-based) omitted for a check of a record as a whole. |

---

### `emery show <spec|design|amendment>`

`show amendment` reads the proposal staged for the selected target, or fails with `nothing-staged`, and compares it with the pair at the commit it was drafted over:

```json
{
  "revision": "2c9f41d0…",
  "body": "---\nemery: 11\nproposal: 2c9f41d0…\ntarget: shop\nbase: 9f8e7d6c…\n---\n\n# Changes\n\n3 changes: retire REQ-001, change REQ-002, change ADR-001\n…",
  "document": {
    "target": "shop",
    "base": { "commit": "9f8e7d6c…", "result": null },
    "changes": [
      { "operation": "retire", "id": "REQ-001", "old": { "id": "REQ-001", "subject": "orders.export-csv", "…": "…" } },
      { "operation": "change", "id": "REQ-002", "old": { "…": "…" }, "new": { "…": "…" } },
      { "operation": "change", "id": "ADR-001", "old": { "…": "…" }, "new": { "…": "…" } }
    ],
    "spec": { "emery": 11, "requirements": ["…"] },
    "design": { "emery": 11, "decisions": ["…"] },
    "citations": { "REQ-001": [{ "source": "intent", "claim": "orders.export-csv", "path": null }] }
  }
}
```

| `document` field | Type | Description |
| --- | --- | --- |
| `target` | `string` | The target the proposal is for. |
| `base` | `{ commit, result }` | The commit the proposal was drafted over and where the result branch stood (`null` before it existed). |
| `changes` | `object[]` | One entry per record added, changed, or retired: `operation` (`add`, `change`, `retire`), `id`, `old` (the grammar 11 record at the base commit; absent for `add`), and `new` (the proposed record; absent for `retire`). Requirements come first, then decisions, each in ID order. |
| `spec`, `design` | `object` | The complete proposed documents, as staged. |
| `citations` | `object` | The source claims that explain each record in `changes`, by record ID, and no other record. They explain; they bind nothing. |

The following schemas describe **current** documents, not the proposal review.

```json
{
  "revision": "9f8e7d6c…",
  "body": "---\nemery: 10\nrevision: 9f8e7d6c…\n---\n\n# Specification\n…",
  "document": {
    "emery": 10,
    "parent": null,
    "preamble": ["…"],
    "requirements": [
      {
        "id": "REQ-001",
        "subject": "session.timeout",
        "status": "divergence",
        "covered": true,
        "trigger": { "http": { "method": "POST", "path": "/sessions/{id}/refresh" } },
        "sources": [
          { "source": "intent", "claim": "session.timeout", "path": null },
          { "source": "code", "claim": "session-expiry", "path": "src/session.ts#L12-L30" }
        ],
        "body": ["Sessions must expire after 30 minutes of inactivity."],
        "losers": [
          { "sources": ["code"], "kind": "behaviour", "rank": 3, "claim": "session-expiry", "statement": "…" }
        ],
        "scenarios": [
          { "name": "Session expires", "given": [], "when": "…", "then": "…", "and": [] }
        ]
      }
    ]
  }
}
```

#### Top-level `ShowOutput` fields

| Field | Type | Description |
| --- | --- | --- |
| `revision` | `string` | The Git commit read for grammar 11 or 12, or the SHA-256 ID of a grammar 10 revision. |
| `body` | `string` | Rendered Markdown projection (identical to `text` mode output). |
| `document` | `object` | For grammar 11 or 12, the typed `spec.json` or `design.json`. For grammar 10, see below. |

#### Grammar 12 `document` schema by artifact

Both views require a complete [system specification](../glossary.md#system-specification). The contracts document is validated but not included in either view. See [shared specification records](adapters.md#shared-specification-records-emeryspec) for the record fields.

| Artifact | Top-level `document` fields |
| --- | --- |
| `spec` | `emery: 12`, `requirements` (ordered requirements with named scenarios) |
| `design` | `emery: 12`, `decisions` (ordered architectural decisions) |

#### Grammar 10 `document` schema by artifact

| Artifact | Top-level `document` fields | Element structure |
| --- | --- | --- |
| `spec` | `emery` (`u32`), `parent` (`string \| null`), `preamble` (`string[]`), `requirements` (`Requirement[]`) | Each `Requirement` has `id` (`REQ-NNN`), `subject`, `status` (`"agreed"` \| `"divergence"` \| `"conflict"`), `covered` (`bool`), `trigger` (`{ "http": { "method", "path" } }` \| `{ "message": "<name>" }` \| `null`), `sources` (`{ source, claim, path }[]`), `body` (`string[]`), `losers` (`{ sources, kind, rank, claim, statement }[]`), and `scenarios` (`{ name, given, when, then, and }[]`). |
| `design` | `emery` (`u32`), `parent` (`string \| null`), `preamble` (`string[]`), `sections` (`Section[]`) | Each `Section` has `kind` (`"overview"` \| `"domain-model"` \| `"apis"` \| `"technical-logic"` \| `"ui-layout"` \| `"observability"`) and `blocks` (`{ "text": "<paragraph>" }` or `{ "type": { "key", "signature", "role": "data" \| "mechanism" } }`). |

---

### `emery roadmap`

A published breakdown (`"outcome": "published"`):

```json
{
  "outcome": "published",
  "breakdown": "refined",
  "trace": {
    "revision": "3f9a0c51…",
    "proposal": "2c9f41d0…",
    "published": "8d27b6e4…",
    "issues": [
      {
        "item": "ITEM-001",
        "issue": { "id": "I_kwDO…", "url": "https://github.com/acme/orders-roadmap/issues/21" },
        "proposal": "2c9f41d0…",
        "action": "report-only",
        "findings": [{ "kind": "flagged", "reason": "ITEM-002 now covers the CSV retirement" }]
      }
    ],
    "create": []
  },
  "published": {
    "revision": "3f9a0c51…",
    "project": "https://github.com/orgs/acme/projects/7",
    "repository": "acme/orders-roadmap",
    "public-issues": false,
    "items": [
      {
        "id": "ITEM-002",
        "title": "Replace CSV export with a counted JSON export",
        "progress": "published",
        "issue": { "id": "I_kwDO…", "url": "https://github.com/acme/orders-roadmap/issues/22" },
        "project-item": "PVTI_lADO…"
      }
    ],
    "flagged": ["ITEM-001"],
    "separated": [],
    "uncovered": []
  }
}
```

| Field | Type | Presence | Description |
| --- | --- | --- | --- |
| `outcome` | `string` | Always | `published`, or `asked` for feedback Emery could not apply. |
| `breakdown` | `string` | `published` | How the published revision was reached: `drafted`, `reconciled` (carried to a newly staged proposal), `refined`, or `resumed` (published again with no model turn). |
| `trace` | `object` | `published` | The trace taken before publishing: the `revision` traced, the `proposal` it was drafted for, the revision last `published` where one was, one entry per item Emery started to publish in `issues`, and the standing items it never started to publish in `create`. |
| `trace.issues[].action` | `string` | `published` | `update`, `unchanged`, `separated` (a record ID it was published with now names other work; left as it is), `report-only` (flagged or dropped; left as it is), or `pending` (a create that may have landed). |
| `trace.issues[].findings` | `object[]` | `published` | Why the issue needs attention, each with `kind`: `dropped`, `flagged` (`reason`), `changed`, `withdrawn`, `absent`, `unlinked` (each `record`), `replacement` (`record`), `moved` (`record`, `to`), or `linked` (`record`, `from`), where `to` and `from` are `{ item, issue? }[]`. |
| `published.revision` | `string` | `published` | The breakdown revision published. |
| `published.project` | `string` | `published` | The board's URL. |
| `published.repository` | `string` | `published` | The issue repository, `owner/name`. |
| `published.public-issues` | `boolean` | `published` | `true` when the issue repository is public, so anyone can read the issues, whatever the board's visibility. |
| `published.items` | `object[]` | `published` | One per item that stands as work, in the breakdown's order: `id`, `title`, `progress` (`published`, `pending-create`, `pending-membership`, `pending-update`, or `unattempted`), and `issue` (`id`, `url`) and `project-item` where known. |
| `published.flagged` | `string[]` | `published` | The flagged items, whose issues are left as they are. |
| `published.separated` | `object[]` | `published` | One per issue left as it is because a reused record ID names other work, and per such record: the `record`, the `original` item with its `issue`, and the `new` items that name the record now, each `{ item, issue? }`. |
| `published.uncovered` | `{ operation, id }[]` | `published` | Changes of the proposal no item names. |

Feedback Emery could not apply, on a first draft or a refinement (`"outcome": "asked"`), saves and publishes nothing and exits `0`:

```json
{
  "outcome": "asked",
  "revision": "8d27b6e4…",
  "question": { "ask": "specify", "text": "Keeping the CSV export changes REQ-001, which the proposal retires." }
}
```

| Field | Type | Presence | Description |
| --- | --- | --- | --- |
| `revision` | `string` | When a breakdown is saved | The breakdown that still stands. Omitted when the feedback guided a first draft. |
| `question.ask` | `string` | Always | `clarify` when the feedback cannot be grounded in the records; give clearer feedback on another call. `specify` when it would change a requirement or decision; make that change with `emery specify`. |
| `question.text` | `string` | Always | What is ambiguous, or which requirement or decision the feedback would change. |

A publication that stops partway fails with the error's own code and exit, and its `message` ends with how far each item got, such as ``Publishing stopped at item `ITEM-001`: `ITEM-001` pending-membership (https://github.com/acme/orders-roadmap/issues/21); `ITEM-002` unattempted``. Running the command again resumes it.

---

### `emery completions <shell>`

Writes the raw shell completion script for `<shell>` (`bash`, `zsh`, `fish`, `elvish`, `powershell`) directly to `stdout` without a JSON envelope.
