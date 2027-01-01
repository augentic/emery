# `emery build`

This page is the CLI reference for `emery build`, which builds exactly the proposal a review of a numbered [change](change.md) approved, through a target adapter, commits it as a private candidate, verifies a clean copy of that commit without changing it, and completes the change once it publishes. It is for developers and operators building and verifying code from a reviewed change.

## Contents

- [Synopsis](#synopsis)
- [Description](#description)
  - [What is current, and the approved proposal](#what-is-current-and-the-approved-proposal)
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
emery build --change <number> --proposal <id>
emery build --change <number> --proposal <id> --config [<path>]
emery build <adapter> --change <number> --proposal <id> --config       # CLI adapter replaces [target] adapter
emery build <adapter> --change <number> --proposal <id> --repository . # the target lives in the project repository
emery build --change <number> --proposal <id> --confirm <destination>   # complete a change the github store keeps
```

---

## Description

`emery build` builds one numbered change through the configured **target adapter** (`namespace:name@version`), and only at the proposal a reviewer approved. Emery commits what the build left together with the proposed specification, verifies a clean copy of that **candidate**, publishes the same commit to the local result branch on a pass, and completes the change. The operator's checkout does not move and nothing is pushed.

### What is current, and the approved proposal

The target and its repository come from `[target]` in [`emery.toml`](../config.md) (or `--repository`):

- **`repository = "."` (project repository):** The directory must be a Git repository (`repository-required`) with **no uncommitted changes outside `.emery/` and `.git/`** (`checkout-uncommitted`, listing any dirty paths). Add `.emery/` to your `.gitignore`.
- **`repository = "<url>"` (remote clone):** Clones `<url>` into `.emery/vcs/repos/<name>` on first use and fetches `origin/HEAD` on later runs. Nothing is pushed.
- **Omitted (engine-managed repository):** The repository Emery keeps at `.emery/vcs/repos/<name>`. `emery change` starts it with a first commit holding an empty specification; a build never creates it.

What is current is the tip of the result branch `emery/<target>` where it exists, else the commit the repository stands at. A checkout holding commits the branch lacks is refused (`checkout-ahead`, `checkout-diverged`). The commit must hold a [system specification](../../glossary.md#system-specification) or nothing at all: code with no `spec/` is `target-unmanaged`, and an incomplete, malformed or ambiguous `spec/` is refused under its own `spec-*` code.

The build reads the numbered change from the change store. If the result branch already delivers it, the build finishes that delivery instead of building (see [Retrying a published change](#retrying-a-published-change)). Otherwise it resolves the change against what is current by the same rule [`emery show change`](show.md) reviews it with. The change must be open and the selected target's (`change-closed`, `bad_request`), and it must resolve to exactly the proposal ID `--proposal` names: an edit to the change after its review, or a move of what is current, resolves to another ID and is refused `proposal-stale`, naming the approved ID, the resolved ID, and the commit; the failure's `detail` carries them as data. Regrouping the change's work items keeps its proposal ID. Every one of these checks comes before any adapter loads or any tree is claimed. A change whose repository is gone is `spec-not-generated`, and one authored at a commit what is current does not descend from is `revision-not-found`.

### The assignment

The adapter is assigned the proposal's change list against what is current, the same list `emery show change` reviews:

- each requirement, decision, or contract the proposal **adds**;
- each it **changes**, with the record as the base held it;
- each it **retires**, with the record as the base held it.

The proposed specification comes whole beside them, for reference: requirements with their named scenarios, decisions, and contracts. A check names a scenario by its requirement and its `SCN-NNN`, never by its position, so reordering or inserting a scenario never changes which one a check judges.

Every build **keeps** each requirement the change list leaves alone, and its verification judges each one, with a replay of each of its [recorded examples](../../explanation/builds.md#recorded-examples). On a target's **first build** — no result branch yet, over an existing specification — every decision and contract the change list leaves alone is kept too. On any build, editing a definition also keeps every untouched decision, and judges each kept requirement scenario by scenario. Editing a recorded example does neither. A later build keeps no contract.

### The build and its verification

1. **The tree:** Each run claims a tree of its own under `.emery/vcs/worktrees/`, named `<target>.<n>` for the lowest `n` nothing stands at, so a tree an earlier or a concurrent run holds is never removed or reused. A working copy of the target's repository is cut at the proposal's base there. For a new target — a repository Emery keeps, with no result branch, whose specification is empty — that base is the first commit `emery change` made, and the adapter first initialises the copy (`Task::Init`, no model turn), which is given a `.gitignore` of `.emery/` where the layout holds none. A project checkout with no commit is `checkout-uncommitted`. After each task the tree must still stand on the commit it was cut at; an adapter that made or moved commits there is refused (`server_error`).
2. **The build (`Task::Build`):** The adapter implements the assignment in the tree and reports what it covered and wrote. A report is never a verdict. A build that fails upstream or runs out of the model's time is put once more, in a fresh tree.
3. **The gates:** What the build changed may not touch `spec/` (`spec-rewritten`) or carry a credential (`secret-detected`). Neither is committed or verified.
4. **The candidate:** Emery writes the proposed `spec/spec.json`, `spec/design.json` and `spec/contracts.json` beside what the build left, holds them to the secret gate (`secret-detected`; the proposed documents are already checked before the adapter loads), and commits everything pending as `Build proposal <id>`, a child of the base in a detached working copy. The commit's trailers are the delivery's receipt: `Emery-Proposal` (the proposal ID), `Emery-Store` (the change store), `Emery-Change` (the change number) and `Emery-Request` (the digest of the change version built). Before lending a fresh copy, Emery checks the three documents in it against the proposed bytes. If any is missing or differs, the build is `verify-failed` without dispatching verification.
5. **The verification (`Task::Verify`):** The adapter runs checks in a clean working copy of the candidate with no tool that writes it. It reports one result per check, each marked as its code's or a model's reading (`provenance`); a model reads only what its code left undecided, and no model turn runs where code decides everything. A verification that changed a tracked file is refused whatever it answered; a new file it wrote is its checks' own output. Emery requires passing checks for each scenario of an added or changed requirement, each retired requirement as a whole, and each added or changed decision or definition. A kept requirement is judged as a whole unless a definition is added, changed, or retired. In that case each kept requirement is judged scenario by scenario and each kept decision is judged too. A scenario judged against an added or changed definition needs a check naming it. The definition's own check may be `unsupported` only with [evidence of conformance](../../explanation/builds.md#evidence-of-conformance). Each recorded example of an added, changed, or kept requirement needs a separate passing replay naming the requirement as `obligation` and the example as `example`, with no `scenario` or `contracts`, that the adapter's code decided.
6. **The repair:** A failed verdict is repaired once. The failed candidate's copy is removed, and a fresh tree is cut at the base, holding every path the first build changed as its candidate carried it, deletions and links included. The adapter builds again (`Task::Build`), handed the verdict's failures, and steps 3 to 5 run over that build: its candidate, committed with an `Emery-Attempt: 2` trailer, is another child of the base. A second failed verdict is `verify-failed`, naming each failure of that verdict, the second candidate and the one it repaired; its copy is left for inspection. Each check among those failures is listed with its output where it gives one, a skipped check's reason included; a replay a model decided is named as a model's reading instead. Under `--format json` the failure's `detail` carries every check of that verdict, each record no check judged, the candidates, the repository and the copy as data ([Failure detail](../cli-output-shapes.md#failure-detail)). Running `emery build` again builds from the base. Nothing else is repaired.

7. **Publication and completion:** Emery first reads the change again. If another run edited or abandoned it while it was built, the run fails `change-moved` and names the verified candidate, which is not published. From the passing verification copy, Emery then moves `emery/<target>` to the verified commit only if the branch is still absent or matches the tip the change was resolved against. A competing move is `proposal-stale`; the error names the observed standing and the unpublished candidate. A branch checked out by another working copy cannot be moved. Once published, Emery completes the change at the version the build read, recording the proposal and the commit. A change another run edited or abandoned in the moment between that read and the completion is never overwritten: the run fails `change-moved`, saying the branch moved and the change was not completed. The exception is the `github` store, which re-reads the issue just before it writes but cannot refuse a write that lands over another: an edit, close or abandonment in the instant after that re-read is found in the issue's history and named (`change-overwritten`), and the message says whether the change stands completed. The receipt is committed before verification, so it exists before the branch can move; only a candidate on the result branch is evidence that it was delivered.

A verification that times out or fails upstream is retried once, in a fresh copy of the same candidate. A passing build removes its trees. A post-commit error names the full candidate ID, repository and any working copy left for inspection. If cleanup fails after publication, the result stands and the change is completed; a rerun reports `already-published`. Remove a tree you are done with yourself: `git -C <repository> worktree remove <tree>`.

### Retrying a published change

A run can stop after it publishes but before it completes the change, for example when the change store is unavailable. Run the same `emery build --change <number> --proposal <id>` again. It needs no fresh review, even if later builds have moved the result branch since.

Before it holds the change to anything else, the build looks for the change's delivery. A commit delivers the change only when all of these hold:

- it is reachable from the local result branch, through any parent;
- its `Emery-Store` and `Emery-Change` trailers name the change;
- the proposal ID recomputed from its first parent and its `spec/` is the one its `Emery-Proposal` trailer names.

For a completed change, the commit its delivery records must be reachable, carry the receipt of that delivery, and recompute to the proposal recorded. Similar documents, an unpublished candidate or the change store alone prove nothing. These checks come before any adapter loads or any tree is claimed.

| The change | The result branch holds | `--proposal` | Outcome |
| --- | --- | --- | --- |
| Open | a proven delivery of its current version | that delivery's | The change is completed at the version the run read, and nothing else: `already-published`. |
| Open | a proven delivery of its current version | another | `proposal-stale`, naming both IDs and the commit. Nothing is written. |
| Open | a proven delivery of an earlier version | that delivery's | `change-moved`, naming the published commit. The edited change stays open. |
| Open | no delivery the approval names | any | The ordinary build. |
| Open | a receipt for the change that does not recompute, as after a rebase | any | `bad_request`, naming the commit and both IDs, since the delivery cannot be established. |
| Completed | its recorded commit, proven | the recorded one | `already-published`. Nothing is written. |
| Completed | anything | another | `proposal-stale`, naming both IDs and the commit. |
| Completed | its recorded commit, unreachable or not recomputing | the recorded one | `change-closed`, naming the commit. |
| Abandoned | anything | any | `change-closed`. |

The change's current version is the digest of its request, work items included, so regrouping them after the delivery is an edit. A completion another run races is never overwritten (`change-moved`). If the change store fails again, the error names the published commit and the change stays open for the next retry.

With the `github` store, completing a change is one write to its issue, which records the proposal and the commit and closes the issue; it needs `--confirm`, like any write there, and confirming approves nothing. If its reply is lost and the issue's history cannot show whether it landed, the run fails `change-uncertain`, naming the published commit. Run the same build again: a completion that landed reports `already-published` and writes nothing, and one that did not is written once. Only the request in the issue decides the change's state: an issue closed by hand is neither completed nor withdrawn, and completing its change leaves it closed.

For the design behind this, see [Building and verifying a proposal](../../explanation/builds.md).

### Worker sandbox and gates

Every build and verification turn runs inside an OS kernel sandbox (`omnia-confine`) with shell access restricted to the lent tree, network egress restricted to the target adapter's declared worker grants, and tool calls capped by `CURSOR_MAX_TOOL_CALLS` (default `128`). See [Security, sandboxing, and gates](../../explanation/security-and-sandbox.md).

This is the CLI command invoked by the [`/emery:build`](../../../plugins/emery/skills/build/SKILL.md) agent skill.

---

## The `[target]` table

`emery build` reads `[target]` (`name`, `adapter`, `digest`, `repository`) from `emery.toml`. A change file passed with `--config` that has no `[target]` builds the project-root `emery.toml`'s target, the one `emery change --config <file>` saved for, so the build command `emery show change` prints selects the same target and change store. Passing a positional `<adapter>` alongside `--config` overrides `adapter` (and drops `digest`), and passing `--repository` overrides `repository`.

For full `[target]` field definitions and layering rules, see [Configuration (`emery.toml`)](../config.md#the-target-table).

```toml
[target]
name = "shop"                                # optional directory under .emery/vcs/repos/
adapter = "emery:omnia@0.12.0"
digest = "sha256:0000000000000000000000000000000000000000000000000000000000000000"
repository = "git@github.com:acme/shop.git"  # URL clone, "." for project checkout, or omitted
```

---

## Options

| Option | Short | Description |
| --- | --- | --- |
| `<adapter>` | — | Target adapter reference (`namespace:name@version`). Alongside `--config`, replaces `[target] adapter` and clears `[target] digest`. |
| `--change <number>` | — | The change to build, in the configured change store. Required. |
| `--proposal <id>` | — | The proposal ID a reviewer approved, as `emery show change` printed it. Required. |
| `--repository <url\|.>` | — | The repository the target lives in (`"."` for the project checkout, or a Git URL cloned under `.emery/vcs/repos/<name>`). Overrides `[target] repository`. |
| `--config [<path>]` | `-c` | Path to configuration file (defaults to `emery.toml` when `<path>` is omitted; discovered automatically when no `<adapter>` is passed). |
| `--confirm <destination>` | — | Confirm completing the change in the `github` store's repository, as a `destination-unconfirmed` refusal names it: `owner/repository:visibility:id`. It approves no build; only `--proposal` does. The `local` store needs none. |
| `--format <text\|json>` | — | Output format (`text` or `json`; env `EMERY_FORMAT`). |

---

## JSON output

With `--format json`, the receipt identifies the change, the proposal, the target, repository, branch, base, and `result`, the verified commit. Its `outcome` is `published`, with the build and verification reported, or `already-published` for a retry that built nothing. See [CLI output shapes](../cli-output-shapes.md#emery-build) for the fields and an example.

---

## Text output

```text
published change 3 (proposal 5e1f9a0c…) for target shop
  base 1a2b3c4d
  repository ./.emery/vcs/repos/shop
  3 changes: retire REQ-001, change REQ-002, change ADR-001
  kept: REQ-003
  unproven: REQ-002, REQ-003
  covered 4/4, written 2 files
  verified: 6 checks passed
  result branch emery/shop at 7c1d2e3f77777777777777777777777777777777
  change 3 completed
  git -C ./.emery/vcs/repos/shop diff 1a2b3c4d11111111111111111111111111111111 7c1d2e3f77777777777777777777777777777777
  the checkout did not move
```

A published build lists [unproven](../../glossary.md#unproven) requirements after any `kept:` line. It omits the line when there are none.

A retry that finds the change already published reports the delivery Git proves:

```text
already published change 3 (proposal 5e1f9a0c…) for target shop
  base 1a2b3c4d
  repository ./.emery/vcs/repos/shop
  result branch emery/shop holds 7c1d2e3f77777777777777777777777777777777
  change 3 completed
  git -C ./.emery/vcs/repos/shop diff 1a2b3c4d11111111111111111111111111111111 7c1d2e3f77777777777777777777777777777777
  nothing was built, and the checkout did not move
```

---

## Errors and recovery

| Error code | Exit | Cause | Recovery |
| --- | --- | --- | --- |
| `build-target-required` | `1` | No target adapter passed and no `[target]` table found in `emery.toml`. | Pass `<adapter>` or configure `[target]` in `emery.toml`. |
| `unsupported-version` | `1` | The target adapter exports another `emery:adapter` contract version than this binary binds, or requires a newer `emery` binary. | For an adapter built for an older contract, name a release built for this binary's contract or rebuild it; otherwise upgrade `emery`. |
| `proposal-stale` | `1` | The change no longer resolves to the approved proposal, because it was edited or what is current moved since the review, or the result branch moved before publication. Or the change was delivered as another proposal, which the message names. | Review the change again with `emery show change <number>`, then build the proposal ID that review prints. For a delivered change, build the proposal ID the message names. |
| `change-closed` | `1` | The change is abandoned, or completed by a commit the result branch does not hold, that carries no receipt of that delivery, or that does not recompute to its proposal. | Open a new change with `emery change`. |
| `bad_request` | `1` | The change store refuses to open for a build: the shipped runtime does not write to the `github` store yet, a completion included, so it refuses before any adapter loads. | Keep changes you build in the `local` store. |
| `destination-unconfirmed` | `1` | The change is kept in the `github` store, whose repository this run has not confirmed, or one renamed, replaced or made visible to others since. Refused when the store opens, nothing is built. Refused at the completion's re-read, the message opens by naming the published commit, which stands, and the change was not completed. | Check who can see the repository the message names, then re-run the same build with the `--confirm` value it gives; a published change is only completed. |
| `not_found` | `2` | The change store holds no change of that number. | List the open changes with `emery change --list`. |
| `spec-not-generated` | `2` | The target's repository has no commit. | Open the target's first change with `emery change`. |
| `revision-not-found` | `2` | The change was authored at a commit what is current does not descend from, or the `[target] repository` names no repository. | Abandon the change and author it again; or verify the URL. |
| `target-unmanaged` | `1` | The target's commit holds code and no `spec/`. | Name a new `[target]`. |
| `checkout-ahead` / `checkout-diverged` | `1` | The repository's head holds commits the result branch lacks. | Verify the commit, then run the conditional `git update-ref` the hint names. |
| `bad_request` | `1` | The change is another target's; or a commit on the result branch carries the change's receipt but does not recompute to the proposal it names, as after a rebase, so the delivery cannot be established; or, in the repository Emery keeps, the result branch stands at its first commit, holding the empty specification: Git named the repository's initial branch `emery/<target>` (`init.defaultBranch`), so the first commit made the result branch. | For the first commit, rename the branch with the `git -C <repository> branch -m emery/<target> main` the message names, then run again. For a receipt, inspect the commit the message names; if the change's edits are already current, abandon it with `emery change <number> --abandon`. |
| `checkout-uncommitted` | `1` | Under `repository = "."`, the project working tree has uncommitted changes outside `.emery/`, or it has no commit. | Commit or stash pending changes (and add `.emery/` to `.gitignore`), or, with no commit, omit `repository` from `[target]`, then re-run. |
| `repository-required` | `1` | Under `repository = "."`, the project directory is not a Git repository. | Initialize Git (`git init`) and commit, or remove `repository = "."`. |
| `spec-incomplete` / `spec-malformed` / `spec-ambiguous` | `1` | `spec/` is incomplete, malformed, or ambiguous. | Fix what the message names on a branch you own, then select that commit. |
| `spec-rewritten` | `1` | What the build wrote touches root-level `spec/`. | Correct the target adapter or its prompt and re-run `emery build`. |
| `secret-detected` | `1` | What the build wrote carries a credential file or token, or a document of the proposal does (`as proposed carries a credential`, refused before any adapter loads). Nothing is committed. | For the build's files, inspect the named path in the tree the message names under `.emery/vcs/worktrees/`, keep the credential out, and re-run. For the proposal, remove the credential from the sources, refine the change with `emery change <number> <source>`, and review it again: building the same proposal refuses the same documents. |
| `verify-failed` | `1` | The candidate copy lacks the exact proposed documents, the verification changed a tracked file, or the repair's verdict, like the first, has failed, skipped, unsupported or missing checks. | Inspect the named candidate and copy. Check the ignore and checkout rules before re-running `emery build`. |
| `bad_gateway` | `4` | The model backend failed twice on one turn, or the remote Git repository failed. | Re-run the same build, which builds the change from its base again. |
| `change-uncertain` | `3` | The result branch moved, but the `github` store cannot show whether the completion landed. The message names the published commit and says whether the change was completed is unknown. | Read the change with `emery change <number>`, then run the same build again, which completes the change only if it is still open. |
| `change-overwritten` | `5` | The result branch moved, and the store found a write saved over another hand's edit, close or abandonment of an issue, which the message names. The message says whether the change was completed: by this completion; not, when the write was an earlier one the store settled first; or unknown, when the change could not be read back. | Compare the two versions in the issue's edit history. If the change was completed, open a new change for anything the replaced version held. If it was not, run the same build again. If it is unknown, read it with `emery change <number>` first: the same build completes it only if it is still open, and reports `already-published` if it was completed. |
| `change-moved` | `5` | Another run edited or abandoned the change while it was built, so the verified candidate was not published. Rarely, the edit lands just after publication: the result branch moved, and the change was not completed. A retry refuses the same way when the change was edited after the version the result branch delivers, naming that commit. | Read the change with `emery change <number>`, then decide. |

---

## See also

- [Building and verifying a proposal](../../explanation/builds.md) — the assignment, the read-only verification, and the verdict.
- [Security, sandboxing, and gates](../../explanation/security-and-sandbox.md) — worker grants, kernel sandboxing, `spec-rewritten`, and `secret-detected`.
- [Configuration (`emery.toml`)](../config.md#the-target-table) — `[target]` configuration reference.
- [`emery change`](change.md) — open and refine the change a build names.
- [`emery show`](show.md) — review a change and approve its proposal.
