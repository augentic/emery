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
  - [`emery show <spec|design|plan|schedule|amendment>`](#emery-show-specdesignplanscheduleamendment)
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
| `5` | `conflict` | Loader or store conflict (for example, two different digest pins for the same package). |
| `64` | *(usage)* | Clap CLI usage error (unknown flag, missing required argument, or `--jobs 0`). Printed on `stderr` with no JSON envelope (`EX_USAGE`). |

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
| `adapter-reference` | `1` | `specify`, `build` | Adapter string is not an exact `namespace:name@version` package reference. |
| `unsupported-version` | `1` | `specify`, `build` | Adapter component requires a newer `emery-version` than this binary supports. |
| `proposal-unresolved` | `1` | `specify` | The sources leave the proposal unresolved: sources tied at the top rank disagree, a claim could revise or withdraw two standing records, or a scenario states no outcome a source evidences. The message names every item; nothing is staged. |
| `proposal-stale` | `1` | `build` | Another run moved the result branch after this run read it, so a verified wave does not land. |
| `checkout-ahead` | `1` | `specify`, `build` | The repository's head (`HEAD`, or `origin/HEAD` for a clone) holds commits the result branch `emery/<target>` lacks, the tip among its ancestors. The message names both refs and both commits. |
| `checkout-diverged` | `1` | `specify`, `build` | The repository's head and the result branch each hold commits the other lacks. The message names both refs and both commits. |
| `target-unmanaged` | `1` | `specify`, `build`, `show` | The commit the target resolves to holds code and no `spec/`, so the target is neither new nor holds a specification. |
| `spec-legacy` | `1` | `specify` | The commit holds grammar 10 documents, which are never amended in place or adopted as a grammar 11 pair, however they were sealed or built. |
| `spec-incomplete` | `1` | All verbs reading the target | `spec/` holds one document of the grammar 11 pair without its companion. |
| `spec-malformed` | `1` | All verbs reading the target | A pair document does not read, or a record or link breaks the pair's rules. |
| `spec-unsupported` | `1` | All verbs reading the target | A pair document carries a grammar this binary does not read, or the two carry different grammars. |
| `spec-ambiguous` | `1` | All verbs reading the target | `spec/` holds something beside the pair (a grammar 10 file left over, any other file), holds files and no pair, or `spec` or a document is not a regular file. |
| `retire-unmatched` | `1` | `specify` | A `retire` claim matches no standing requirement, or names a decision the current design does not hold. |
| `spec-mismatch` | `1` | All verbs reading the target | Grammar 10 documents at the target's commit read as no one revision: tampered JSON, or hand-merged conflict state. |
| `repository-required` | `1` | `specify`, `build`, `show` | `[target] repository = "."` is set, but the project directory is not a Git repository. |
| `base-not-sealed` | `1` | `specify`, `build` | `specify` found a project checkout (`repository = "."`) with no commit, which Emery never creates; or `build` found uncommitted changes outside `.emery/`. |
| `merge-unresolved` | `1` | `build` | Slice merge conflicted on a deleted/non-text path or AI merge resolution exhausted its rounds. |
| `verify-failed` | `1` | `build` | Wave verification (`Task::Verify`) returned `passed: false`. |
| `secret-detected` | `1` | `build` | Secret gate caught a credential filename or token pattern in pending changes. |
| `spec-rewritten` | `1` | `build` | A build or verification step modified files under root-level `spec/`. |
| `spec-not-generated` | `2` | `build`, `show` | The target is new: its repository is absent or has no commit. The message names a proposal staged for it. |
| `nothing-staged` | `2` | `show amendment` | No proposal is staged for the target. |
| `revision-not-found` | `2` | `specify`, `build`, `show` | Remote Git repository URL or `revision` ref could not be found, or (`show amendment`) the target repository no longer holds the commit the proposal was drafted over, which the message names. |

---

## Failure envelope

On any error (exit codes `1`–`5`), Emery writes a flat JSON object to `stderr` when `--format json` is active:

```json
{
  "error": "specify-source-required",
  "message": "no sources",
  "exit-code": 1,
  "hint": "pass one or more adapters to `emery specify`, or add `emery.toml`"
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
  hint: pass one or more adapters to `emery specify`, or add `emery.toml`
```

---

## Text-mode style

All text-mode formatters (`crates/cli/src/text.rs`) follow a uniform layout:

- **Result line first (lowercase, no trailing period):** `proposal 2c9f41d0… staged for target shop`, `built revision 9f8e7d6c…`.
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
| `base` | `string` | Optional | The commit the proposal was drafted over. Omitted for a new target with no commit. |
| `result` | `string` | Optional | Where the result branch stood. Omitted before the branch exists. |
| `proposal` | `string` | Optional | The staged proposal's ID: a SHA-256 over the target, the base commit, and both documents. Omitted when the sources change nothing and nothing is staged. |
| `changes` | `{ operation, id }[]` | Always | Each record the proposal adds, changes, or retires against the base, compared by ID: `operation` is `add`, `change`, or `retire`, and `id` is `REQ-NNN` or `ADR-NNN`. Requirements come first, then decisions, each in ID order. Empty when nothing is staged. |
| `repositories` | `object[]` | Optional | Remote Git sources read (`{ source, repository, revision, commit }`). Omitted when empty. |

---

### `emery build`

```json
{
  "revision": "9f8e7d6c…",
  "budget": 12,
  "budget-source": "adapter",
  "parts": [["PART-001", "PART-003"], ["PART-002"]],
  "schedule": [
    {
      "id": "SLICE-001",
      "part": "PART-001",
      "name": "authentication",
      "index": 1,
      "count": 1,
      "requirements": ["REQ-001", "REQ-002"],
      "over-budget": false
    },
    {
      "id": "SLICE-002",
      "part": "PART-002",
      "name": "orders",
      "index": 1,
      "count": 1,
      "requirements": ["REQ-003", "REQ-004"],
      "types": ["orders.line", "orders.order"],
      "over-budget": false
    },
    {
      "id": "SLICE-003",
      "part": "PART-003",
      "name": "catalogue",
      "index": 1,
      "count": 1,
      "requirements": ["REQ-005"],
      "over-budget": false
    }
  ],
  "waves": [["SLICE-001", "SLICE-003"], ["SLICE-002"]],
  "base": "1a2b3c4d…",
  "repository": "./.emery/vcs/repos/shop",
  "initialised": { "commit": "2b3c4d5e…", "paths": [".gitignore", "Cargo.toml", "src/lib.rs"] },
  "resumed": ["SLICE-001"],
  "slices": [
    {
      "id": "SLICE-003",
      "part": "PART-003",
      "name": "catalogue",
      "index": 1,
      "count": 1,
      "wave": 1,
      "covered": ["REQ-005"],
      "uncovered": [],
      "written": ["src/catalogue.rs"],
      "commit": "5e6f7a8b…"
    },
    {
      "id": "SLICE-002",
      "part": "PART-002",
      "name": "orders",
      "index": 1,
      "count": 1,
      "wave": 2,
      "covered": ["REQ-003"],
      "uncovered": ["REQ-004"],
      "written": ["src/lib.rs", "src/orders.rs", "src/orders/create.rs"],
      "resolved": ["src/lib.rs"],
      "commit": "9c0d1e2f…"
    }
  ],
  "verified": [
    { "wave": 1, "slices": ["SLICE-001", "SLICE-003"], "head": "5e6f7a8b…" },
    { "wave": 2, "slices": ["SLICE-002"], "head": "9c0d1e2f…" }
  ],
  "sealed": [{ "wave": 2, "commit": "7a8b9c0d…", "paths": ["Cargo.lock", "src/orders/create.rs"] }],
  "repaired": [2],
  "head": "9c0d1e2f…",
  "branch": "emery/shop"
}
```

| Field | Type | Presence | Description |
| --- | --- | --- | --- |
| `revision` | `string` | Always | SHA-256 ID of the sealed revision that was built. |
| `budget` | `number` | Always | Requirement budget per slice the schedule was cut under. |
| `budget-source` | `"flag"` \| `"config"` \| `"adapter"` \| `"default"` | Always | Where `budget` came from (`--budget` / `EMERY_BUDGET`, `[target] budget`, `TargetMetadata.budget`, or engine fallback `12`). |
| `parts` | `string[][]` | Always | Dependency waves of `PART-NNN` IDs from the sealed plan. |
| `schedule` | `ScheduledSlice[]` | Always | Slices in schedule order (`{ id, part, name, index, count, requirements, types, over-budget }`; `types` omitted when empty). |
| `waves` | `string[][]` | Always | Dependency waves of `SLICE-NNN` IDs. |
| `candidate` | `{ id }` | Optional | The proposal staged for the target, which the build did not read. |
| `base` | `string` | Always | Base commit SHA the build started from. |
| `repository` | `string` | Always | Target repository path (`"."` or `"./.emery/vcs/repos/<name>"`). |
| `initialised` | `{ commit, paths }` | Optional | `Initialise` commit SHA and sorted relative file paths scaffolded during `Task::Init` on this run. |
| `resumed` | `string[]` | Optional | Slice IDs skipped because they were already merged on the result branch `emery/<target>` or staged in `.emery/vcs/integration`. |
| `slices` | `BuiltSlice[]` | Always | Slices built during this run, in merge order (`{ id, part, name, index, count, wave, covered, uncovered, written, resolved, commit }`). `commit` is `null` if the slice changed no files; `resolved` is omitted when no AI merge resolution was needed. |
| `verified` | `object[]` | Optional | Waves verified during this run (`{ wave, slices, head }`). Omitted if all slices were resumed from the result branch. |
| `sealed` | `object[]` | Optional | Commits created by `Task::Verify` (`{ wave, commit, paths }`). Omitted when verification left no file changes. |
| `repaired` | `number[]` | Optional | 1-based wave numbers where verification modified paths not covered by an `ours` merge rule. |
| `head` | `string` | Always | Final integrated and verified commit SHA. |
| `branch` | `string` | Always | The target's result branch, `emery/<target>`, pointing to `head`. |

---

### `emery show <spec|design|plan|schedule|amendment>`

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
| `base` | `{ commit, result }` | The commit the proposal was drafted over (`null` for a new target) and where the result branch stood (`null` before it existed). |
| `changes` | `object[]` | One entry per record added, changed, or retired: `operation` (`add`, `change`, `retire`), `id`, `old` (the grammar 11 record at the base commit; absent for `add`), and `new` (the proposed record; absent for `retire`). Requirements come first, then decisions, each in ID order. |
| `spec`, `design` | `object` | The complete proposed documents, as staged. |
| `citations` | `object` | The source claims that explain each record in `changes`, by record ID, and no other record. They explain; they bind nothing. |

The following schemas describe **current** documents and schedules, not the proposal review.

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
| `revision` | `string` | SHA-256 ID of a grammar 10 revision; for the `spec` or `design` of a grammar 11 pair, the commit the pair was read at. |
| `body` | `string` | Rendered Markdown projection (identical to `text` mode output). |
| `document` | `Spec` \| `Design` \| `Plan` \| `Schedule` | For a grammar 11 pair, the pair's `spec.json` or `design.json` as committed. For grammar 10, see below. |

#### Grammar 10 `document` schema by artifact

| Artifact | Top-level `document` fields | Element structure |
| --- | --- | --- |
| `spec` | `emery` (`u32`), `parent` (`string \| null`), `preamble` (`string[]`), `requirements` (`Requirement[]`) | Each `Requirement` has `id` (`REQ-NNN`), `subject`, `status` (`"agreed"` \| `"divergence"` \| `"conflict"`), `covered` (`bool`), `trigger` (`{ "http": { "method", "path" } }` \| `{ "message": "<name>" }` \| `null`), `sources` (`{ source, claim, path }[]`), `body` (`string[]`), `losers` (`{ sources, kind, rank, claim, statement }[]`), and `scenarios` (`{ name, given, when, then, and }[]`). |
| `design` | `emery` (`u32`), `parent` (`string \| null`), `preamble` (`string[]`), `sections` (`Section[]`) | Each `Section` has `kind` (`"overview"` \| `"domain-model"` \| `"apis"` \| `"technical-logic"` \| `"ui-layout"` \| `"observability"`) and `blocks` (`{ "text": "<paragraph>" }` or `{ "type": { "key", "signature", "role": "data" \| "mechanism" } }`). |
| `plan` | `emery` (`u32`), `parent` (`string \| null`), `preamble` (`string[]`), `parts` (`Part[]`) | Each `Part` has `id` (`PART-NNN`), `name`, `requirements` (`REQ-NNN[]`), `types` (`string[]` of owned `data` type keys), `uses` (`string[]` of `data` type keys used without owning), `depends-on` (`PART-NNN[]`, engine-derived), and `brief` (`string[]`). |
| `schedule` | `budget` (`usize`), `source` (`"flag"` \| `"config"` \| `"adapter"` \| `"default"`), `slices` (`ScheduledSlice[]`), `waves` (`SLICE-NNN[][]`), `over-budget` (`SLICE-NNN[]`) | Each `ScheduledSlice` has `id` (`SLICE-NNN`), `part` (`PART-NNN`), `name`, `index` (`u32`), `count` (`u32`), `requirements` (`REQ-NNN[]`), `types` (`string[]`, omitted when empty), and `over-budget` (`bool`). |

---

### `emery completions <shell>`

Writes the raw shell completion script for `<shell>` (`bash`, `zsh`, `fish`, `elvish`, `powershell`) directly to `stdout` without a JSON envelope.
