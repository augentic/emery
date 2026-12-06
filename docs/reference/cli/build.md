# `emery build`

This page is the CLI reference for `emery build`, which builds the proposal [`emery specify`](specify.md) staged for a target through a target adapter, then verifies the result without changing it. It is for developers and operators building and verifying code from a reviewed proposal.

## Contents

- [Synopsis](#synopsis)
- [Description](#description)
  - [What is current, and the proposal](#what-is-current-and-the-proposal)
  - [The assignment](#the-assignment)
  - [The build and its verification](#the-build-and-its-verification)
  - [Worker sandbox and gates](#worker-sandbox-and-gates)
- [The `[target]` table](#the-target-table)
- [Options](#options)
- [JSON output](#json-output)
- [Text output](#text-output)
- [Errors and recovery](#errors-and-recovery)
- [See also](#see-also)

---

## Synopsis

```bash
emery build <adapter>
emery build --config [<path>]
emery build <adapter> --config       # CLI adapter replaces [target] adapter
emery build <adapter> --repository . # the target lives in the project repository
emery build                          # discovers the project-root emery.toml
```

---

## Description

`emery build` reads what is current for the target and the proposal staged over it, loads the configured **target adapter** (`namespace:name@version`), and puts one build and one verification to it in the same tree. Nothing is committed, the result branch `emery/<target>` does not move, and the checkout is never touched. Committing the verified result and publishing it come with the follow-up issues #423 and #424.

### What is current, and the proposal

The target and its repository come from `[target]` in [`emery.toml`](../config.md) (or `--repository`):

- **`repository = "."` (project repository):** The directory must be a Git repository (`repository-required`) with **no uncommitted changes outside `.emery/` and `.git/`** (`base-not-sealed`, listing any dirty paths). Add `.emery/` to your `.gitignore`.
- **`repository = "<url>"` (remote clone):** Clones `<url>` into `.emery/vcs/repos/<name>` on first use and fetches `origin/HEAD` on later runs. Nothing is pushed.
- **Omitted (engine-managed repository):** The repository Emery keeps at `.emery/vcs/repos/<name>`; a new target has none yet, and a build does not create it.

What is current is the tip of the result branch `emery/<target>` where it exists, else the commit the repository stands at. A checkout holding commits the branch lacks is refused (`checkout-ahead`, `checkout-diverged`). The commit must hold a grammar 11 pair or nothing at all: code with no `spec/` is `target-unmanaged`, grammar 10 documents are `spec-legacy`, and a malformed `spec/` is refused under its own `spec-*` code.

The build then reads the proposal staged for the target (`nothing-staged` when there is none). The proposal must have been drafted over what is current — the same commit and the same standing of the result branch — or it is `proposal-stale`, and nothing is loaded. Run `emery specify` again to propose against what is current.

### The assignment

The adapter is assigned the proposal's change list against the pair it was drafted over, the same list `emery show amendment` reviews:

- each requirement or decision the proposal **adds**;
- each it **changes**, with the record as the base held it;
- each it **retires**, with the record as the base held it.

The proposed specification and design come whole beside them, for reference. On a target's **first build** — no result branch yet, over an existing pair — every record the change list leaves alone is **kept**: the build keeps it standing and the verification judges it too. Once a result exists, a build keeps nothing.

### The build and its verification

1. **The tree:** Each run claims a tree of its own under `.emery/vcs/worktrees/`, named `<target>.<n>` for the lowest `n` nothing stands at, so a tree an earlier or a concurrent run holds is never removed or reused. A working copy of the target's repository is cut at the proposal's base there. A new target has no commit to cut one at, so the build runs in a throwaway repository there instead, which the adapter first initialises (`Task::Init`, no model turn), and which is given a `.gitignore` of `.emery/` where the layout holds none. Only a repository Emery keeps starts a new target: a project checkout with no commit is `base-not-sealed`. After each task the tree must still stand on the commit it was cut at, or on none for a throwaway repository; an adapter that made or moved commits there is refused (`server_error`).
2. **The build (`Task::Build`):** The adapter implements the assignment in the tree and reports what it covered and wrote. A report is never a verdict. A build that fails upstream or runs out of the model's time is put once more, in a fresh tree.
3. **The gates:** What the build changed may not touch `spec/` (`spec-rewritten`) or carry a credential (`secret-detected`). Neither is verified.
4. **The verification (`Task::Verify`):** The adapter runs its checks over the same tree with no tool that writes it, and answers one result per check, naming the record — and, for a requirement, the scenario — it judges. A verification that changed a file the build left, or a file the base tracks, is refused whatever it answered; a new file it wrote is its checks' own output. Emery passes the verdict only when no check failed or was skipped and every record the assignment needs judged has a check: each scenario of an added or changed requirement, each retired requirement as a whole, each added or changed decision, and each kept requirement. Otherwise it is `verify-failed`, naming each.

A build that passes removes its tree. One that fails leaves it for inspection, its path named in the message, and the next run claims the next name beside it. Remove a tree you are done with yourself: `git -C <repository> worktree remove <tree>` for a working copy, or the directory for a throwaway repository.

For the design behind this, see [Building and verifying a proposal](../../explanation/builds.md).

### Worker sandbox and gates

Every build and verification turn runs inside an OS kernel sandbox (`omnia-confine`) with shell access restricted to the lent tree, network egress restricted to the target adapter's declared worker grants, and tool calls capped by `CURSOR_MAX_TOOL_CALLS` (default `128`). See [Security, sandboxing, and gates](../../explanation/security-and-sandbox.md).

This is the CLI command invoked by the [`/emery:build`](../../../plugins/emery/skills/build/SKILL.md) Cursor skill.

---

## The `[target]` table

`emery build` reads `[target]` (`name`, `adapter`, `digest`, `repository`) from `emery.toml`. Passing a positional `<adapter>` alongside `--config` overrides `adapter` (and drops `digest`), and passing `--repository` overrides `repository`.

For full `[target]` field definitions and layering rules, see [Configuration (`emery.toml`)](../config.md#the-target-table).

```toml
[target]
name = "shop"                                # optional directory under .emery/vcs/repos/
adapter = "emery:omnia@0.39.0"
digest = "sha256:0000000000000000000000000000000000000000000000000000000000000000"
repository = "git@github.com:acme/shop.git"  # URL clone, "." for project checkout, or omitted
```

---

## Options

| Option | Short | Description |
| --- | --- | --- |
| `<adapter>` | — | Target adapter reference (`namespace:name@version`). Alongside `--config`, replaces `[target] adapter` and clears `[target] digest`. |
| `--repository <url\|.>` | — | The repository the target lives in (`"."` for the project checkout, or a Git URL cloned under `.emery/vcs/repos/<name>`). Overrides `[target] repository`. |
| `--config [<path>]` | `-c` | Path to configuration file (defaults to `emery.toml` when `<path>` is omitted; discovered automatically when no `<adapter>` is passed). |
| `--format <text\|json>` | — | Output format (`text` or `json`; env `EMERY_FORMAT`). |

---

## JSON output

When `--format json` is passed, `emery build` writes a single JSON object to `stdout` (see [CLI output shapes](../cli-output-shapes.md#emery-build) for a full example):

| Field | Type | When present | Description |
| --- | --- | --- | --- |
| `proposal` | `string` | Always | ID of the proposal built. |
| `target` | `string` | Always | The target it was built for. |
| `repository` | `string` | Always | Target repository path (`"."` or `"./.emery/vcs/repos/<name>"`). |
| `branch` | `string` | Always | The target's result branch, `emery/<target>`. |
| `base` | `string` | When the target has a commit | The commit the proposal was drafted over and the build started from. |
| `result` | `string` | When the result branch exists | Where the result branch stands; the build did not move it. |
| `changes` | `object[]` | Always | Each record the proposal adds, changes, or retires: `{ operation, id }`. |
| `keep` | `string[]` | On a first build over an existing pair | The records the proposal leaves as they were, kept standing; each kept requirement is among what the checks judged. |
| `initialised` | `string[]` | For a new target | The paths the initialisation scaffolded, sorted. |
| `covered` | `string[]` | Always | The record IDs the build reported satisfied. |
| `uncovered` | `string[]` | When any | The assignment's record IDs the build did not report satisfied. |
| `written` | `string[]` | Always | The paths the build changed, read from the tree, sorted. |
| `checks` | `object[]` | Always | Every check the verification reported, each passed: `{ name, obligation, scenario?, command, status, output }`. |

---

## Text output

```text
built and verified proposal 5e1f9a0c… for target shop
  base 1a2b3c4d
  repository ./.emery/vcs/repos/shop
  3 changes: retire REQ-001, change REQ-002, change ADR-001
  kept: REQ-003
  covered 4/4, written 2 files
  verified: 6 checks passed
  result branch emery/shop not created
```

---

## Errors and recovery

| Error code | Exit | Cause | Recovery |
| --- | --- | --- | --- |
| `build-target-required` | `1` | No target adapter passed and no `[target]` table found in `emery.toml`. | Pass `<adapter>` or configure `[target]` in `emery.toml`. |
| `nothing-staged` | `2` | No proposal is staged for the target. | Run `emery specify` for the target. |
| `proposal-stale` | `1` | The proposal was drafted over another commit or result-branch standing than what is current. | Run `emery specify` again to propose against what is current. |
| `target-unmanaged` | `1` | The target's commit holds code and no `spec/`. | Name a new `[target]`. |
| `spec-legacy` | `1` | The target's commit holds a grammar 10 revision. | Name a new target with no `repository` key and run `emery specify`. |
| `checkout-ahead` / `checkout-diverged` | `1` | The repository's head holds commits the result branch lacks. | Verify the commit, then run the conditional `git update-ref` the hint names. |
| `base-not-sealed` | `1` | Under `repository = "."`, the project working tree has uncommitted changes outside `.emery/`, or it has no commit and the proposal is for a new target. | Commit or stash pending changes (and add `.emery/` to `.gitignore`), then re-run. |
| `repository-required` | `1` | Under `repository = "."`, the project directory is not a Git repository. | Initialize Git (`git init`) and commit, or remove `repository = "."`. |
| `spec-mismatch` / other `spec-*` | `1` | `spec/` is inconsistent, malformed, unsupported, or ambiguous. | Fix what the message names on a branch you own, then select that commit. |
| `spec-rewritten` | `1` | What the build wrote touches root-level `spec/`. | Correct the target adapter or its prompt and re-run `emery build`. |
| `secret-detected` | `1` | What the build wrote carries a credential file or token. | Inspect the named path in the tree the message names under `.emery/vcs/worktrees/`, keep the credential out, and re-run. |
| `verify-failed` | `1` | The verification changed the tree it judged, or a check failed or was skipped, or a record the assignment needs judged has no check. | Inspect the tree the message names under `.emery/vcs/worktrees/`, then re-run `emery build`; a needed repair is the build's to make. |
| `bad_gateway` | `4` | The model backend failed twice on one turn, or the remote Git repository failed. | Re-run `emery build`, which builds the same proposal from its base again. |

---

## See also

- [Building and verifying a proposal](../../explanation/builds.md) — the assignment, the read-only verification, and the verdict.
- [Security, sandboxing, and gates](../../explanation/security-and-sandbox.md) — worker grants, kernel sandboxing, `spec-rewritten`, and `secret-detected`.
- [Configuration (`emery.toml`)](../config.md#the-target-table) — `[target]` configuration reference.
- [`emery specify`](specify.md) — propose a target's next specification and design.
