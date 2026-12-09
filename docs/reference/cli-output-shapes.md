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
  - [`emery show <spec|design|plan|amendment>`](#emery-show-specdesignplanamendment)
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
| `adapter-reference` | `1` | `specify`, `build` | Adapter string is not an exact `namespace:name@version` package reference. |
| `unsupported-version` | `1` | `specify`, `build` | Adapter component requires a newer `emery-version` than this binary supports. |
| `proposal-unresolved` | `1` | `specify` | Top-ranked sources disagree (including on bound data), a claim could revise or withdraw two records, a scenario lacks an evidenced outcome, or the record's data cannot be supplied. Correct the sources or ranks, inline a smaller range, or supply the referenced file in the target base. Nothing is staged. |
| `proposal-stale` | `1` | `build` | The proposal staged for the target was drafted over another commit or result-branch standing than what is current. Nothing is loaded or built. |
| `checkout-ahead` | `1` | `specify`, `build` | The repository's head (`HEAD`, or `origin/HEAD` for a clone) holds commits the result branch `emery/<target>` lacks, the tip among its ancestors. The message names both refs and both commits. |
| `checkout-diverged` | `1` | `specify`, `build` | The repository's head and the result branch each hold commits the other lacks. The message names both refs and both commits. |
| `target-unmanaged` | `1` | `specify`, `build`, `show` | The commit the target resolves to holds code and no `spec/`, so the target is neither new nor holds a specification. |
| `spec-legacy` | `1` | `specify`, `build` | The commit holds grammar 10 documents, which are never amended in place or adopted as a grammar 11 pair, however they were sealed or built. |
| `spec-incomplete` | `1` | All verbs reading the target | `spec/` holds one document of the grammar 11 pair without its companion. |
| `spec-malformed` | `1` | All verbs reading the target | A pair document does not read, or a record or link breaks the pair's rules. |
| `spec-unsupported` | `1` | All verbs reading the target | A pair document carries a grammar this binary does not read, or the two carry different grammars. |
| `spec-ambiguous` | `1` | All verbs reading the target | `spec/` holds something beside the pair (a grammar 10 file left over, any other file), holds files and no pair, or `spec` or a document is not a regular file. |
| `retire-unmatched` | `1` | `specify` | A `retire` claim matches no standing requirement, or names a decision the current design does not hold. |
| `spec-mismatch` | `1` | All verbs reading the target | Grammar 10 documents at the target's commit read as no one revision: tampered JSON, or hand-merged conflict state. |
| `repository-required` | `1` | `specify`, `build`, `show` | `[target] repository = "."` is set, but the project directory is not a Git repository. |
| `base-not-sealed` | `1` | `specify`, `build` | `specify` or `build` found a project checkout (`repository = "."`) with no commit, which never starts a new target; or `build` found uncommitted changes outside `.emery/`. |
| `verify-failed` | `1` | `build` | The candidate copy lacks the exact staged pair or a file one of its records binds by digest, verification changed a tracked file, or the verdict has failed, skipped or missing checks. The message names the document, path or checks at issue, the candidate and its repository, and any copy left for inspection. |
| `secret-detected` | `1` | `build` | Secret gate caught a credential filename or token pattern in what the build or the initialisation wrote, or in a document of the staged proposal. A staged document is checked before any adapter loads, and the message then says the proposal `as staged carries a credential`; only a new `specify` clears it. Nothing is committed. |
| `spec-rewritten` | `1` | `build` | What the build or the initialisation wrote touches root-level `spec/`. |
| `spec-not-generated` | `2` | `show` | The target is new: its repository is absent or has no commit. The message names a proposal staged for it. |
| `nothing-staged` | `2` | `show amendment`, `build` | No proposal is staged for the target. Where a run of `specify` claimed the target last, the message names it: one that has not finished or stopped early, or one whose sources change nothing. |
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
| `base` | `string` | Optional | The commit the proposal was drafted over. Omitted for a new target with no commit. |
| `result` | `string` | Optional | Where the result branch stood. Omitted before the branch exists. |
| `proposal` | `string` | Optional | The staged proposal's ID: a SHA-256 over the target, the base commit, and both documents. Omitted when the sources change nothing and nothing is staged. |
| `changes` | `{ operation, id }[]` | Always | Each record the proposal adds, changes, or retires against the base, compared by ID: `operation` is `add`, `change`, or `retire`, and `id` is `REQ-NNN` or `ADR-NNN`. Requirements come first, then decisions, each in ID order. Empty when nothing is staged. |
| `repositories` | `object[]` | Optional | Remote Git sources read (`{ source, repository, revision, commit }`). Omitted when empty. |

---

### `emery build`

```json
{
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
| `base` | `string` | Optional | The commit the proposal was drafted over and the build started from. Omitted for a new target. |
| `result` | `string` | Optional | Where the result branch stands; the build did not move it. Omitted before the branch exists. |
| `changes` | `{ operation, id }[]` | Always | Each record the proposal adds, changes, or retires, as `emery specify` reported it. |
| `keep` | `string[]` | Optional | On a target's first build over an existing pair, the records the proposal leaves as they were, kept standing; each kept requirement is among what the checks judged. |
| `initialised` | `string[]` | Optional | For a new target, the paths the initialisation scaffolded, sorted. |
| `covered` | `string[]` | Always | The record IDs the build reported satisfied. A report is never a verdict. |
| `uncovered` | `string[]` | Optional | The assignment's record IDs the build did not report satisfied. |
| `written` | `string[]` | Always | The paths the build changed, read from the tree rather than the report, sorted. The proposed pair is not among them. |
| `candidate` | `string` | Always | The candidate commit the verification judged. No target branch names it; a new target's is discarded with its throwaway repository. |
| `checks` | `Check[]` | Always | Every check the verification reported, each passed: `{ name, obligation, scenario, command, status, output }`, `scenario` (1-based) omitted for a check of a record as a whole. |

---

### `emery show <spec|design|plan|amendment>`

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
| `revision` | `string` | SHA-256 ID of a grammar 10 revision; for the `spec` or `design` of a grammar 11 pair, the commit the pair was read at. |
| `body` | `string` | Rendered Markdown projection (identical to `text` mode output). |
| `document` | `Spec` \| `Design` \| `Plan` | For a grammar 11 pair, the pair's `spec.json` or `design.json` as committed. For grammar 10, see below. |

#### Grammar 10 `document` schema by artifact

| Artifact | Top-level `document` fields | Element structure |
| --- | --- | --- |
| `spec` | `emery` (`u32`), `parent` (`string \| null`), `preamble` (`string[]`), `requirements` (`Requirement[]`) | Each `Requirement` has `id` (`REQ-NNN`), `subject`, `status` (`"agreed"` \| `"divergence"` \| `"conflict"`), `covered` (`bool`), `trigger` (`{ "http": { "method", "path" } }` \| `{ "message": "<name>" }` \| `null`), `sources` (`{ source, claim, path }[]`), `body` (`string[]`), `losers` (`{ sources, kind, rank, claim, statement }[]`), and `scenarios` (`{ name, given, when, then, and }[]`). |
| `design` | `emery` (`u32`), `parent` (`string \| null`), `preamble` (`string[]`), `sections` (`Section[]`) | Each `Section` has `kind` (`"overview"` \| `"domain-model"` \| `"apis"` \| `"technical-logic"` \| `"ui-layout"` \| `"observability"`) and `blocks` (`{ "text": "<paragraph>" }` or `{ "type": { "key", "signature", "role": "data" \| "mechanism" } }`). |
| `plan` | `emery` (`u32`), `parent` (`string \| null`), `preamble` (`string[]`), `parts` (`Part[]`) | Each `Part` has `id` (`PART-NNN`), `name`, `requirements` (`REQ-NNN[]`), `types` (`string[]` of owned `data` type keys), `uses` (`string[]` of `data` type keys used without owning), `depends-on` (`PART-NNN[]`, engine-derived), and `brief` (`string[]`). |

---

### `emery completions <shell>`

Writes the raw shell completion script for `<shell>` (`bash`, `zsh`, `fish`, `elvish`, `powershell`) directly to `stdout` without a JSON envelope.
