# Revision lifecycle

This page explains how Emery stages, seals, and resolves specification revisions across local storage and your target Git repository. It is for developers and operators who want to understand where specification state lives, what decides which revision is current, and what a target must hold before `emery specify` will draft into it.

## Contents

- [Overview: two-tier state](#overview-two-tier-state)
- [The staging area (`.emery/storage`)](#the-staging-area-emerystorage)
  - [Candidates vs. amendments](#candidates-vs-amendments)
  - [Preventing accidental overwrites](#preventing-accidental-overwrites)
  - [Each staged item is bound to its target](#each-staged-item-is-bound-to-its-target)
- [Target repository modes](#target-repository-modes)
- [The result branch](#the-result-branch)
  - [Where the checkout stands](#where-the-checkout-stands)
  - [Selecting your own commit](#selecting-your-own-commit)
- [What a target holds](#what-a-target-holds)
- [How `emery apply` seals a revision](#how-emery-apply-seals-a-revision)
  - [Commit structure and trailers](#commit-structure-and-trailers)
- [See also](#see-also)

---

## Overview: two-tier state

Emery separates unreviewed specification drafts from committed specifications across two distinct locations:

1. **Local staging area (`.emery/storage/`):** Holds at most one unsealed draft (either a candidate revision or an incremental amendment) for local review.
2. **Target Git repository (`spec/` on the result branch `emery/<target>`):** Holds the sealed, authoritative revision as JSON documents under `spec/`.

Commands that author specifications ([`emery specify`](../reference/cli/specify.md) and [`emery amend`](../reference/cli/amend.md)) write to the staging area first. Commands that consume sealed specifications ([`emery build`](../reference/cli/build.md) and bare [`emery show`](../reference/cli/show.md)) read exclusively from the target Git repository. Nothing in `.emery/storage/` ever decides which revision is current, so deleting it loses at most the staged draft.

---

## The staging area (`.emery/storage`)

When you run `emery specify` or `emery amend` without `--apply`, Emery writes the generated documents into `.emery/storage/` inside your project directory.

### Candidates vs. amendments

The staging area holds one item at a time under the `staged` key:

| Staged kind | Produced by | Stored documents | How to review |
| --- | --- | --- | --- |
| **Candidate** (`revision`) | [`emery specify`](../reference/cli/specify.md) | `spec.json`, `design.json`, `plan.json` | `emery show <spec\|design\|plan> --staged` |
| **Amendment** (`amendment`) | [`emery amend`](../reference/cli/amend.md) | `amendment.json` (containing the change diff plus the updated `spec`, `design`, and `plan`) | `emery show amendment` |

Each staged item is identified by a content-addressed SHA-256 hex digest (`<id>`). Re-running `emery specify` replaces a previously staged candidate and prunes the old candidate's blobs. Similarly, re-running `emery amend` replaces a previously staged amendment.

### Preventing accidental overwrites

A candidate and an amendment cannot silently overwrite each other:

- Running `emery specify` while an amendment is currently staged fails with `amendment-pending`.
- Running `emery amend` while a candidate is currently staged also fails with `amendment-pending`.

To proceed, seal the staged item with [`emery apply`](../reference/cli/apply.md) (which clears the staging area), or re-run the matching command (`amend` or `specify`) that owns the staged item.

### Each staged item is bound to its target

A staged item records the target it was drafted for as Emery read it then: the target's name, the commit it read, and where the result branch stood (or that it did not exist yet). `emery apply` seals the item only while all three still hold. If another seal landed, the branch moved, or the item was drafted for another target, `apply` refuses with `proposal-stale` and leaves the item staged.

When `specify` names no target, `apply` first validates an empty managed destination and records that binding before writing to Git. A retry can finish the interrupted seal there. Re-drafting identical documents without a target does not recreate that binding.

---

## Target repository modes

A sealed revision always lives inside the target Git repository configured by the `[target]` table in `emery.toml` (or overridden via `--repository` on `apply` and `build`). Emery supports three target repository modes:

| `[target] repository` | Where revisions and builds live | Base commit rules |
| --- | --- | --- |
| `"."` | Directly inside your current project's Git repository. | The directory must be a Git repository (`repository-required`). During `emery build`, the working tree outside `.emery/` must also have no uncommitted changes. A project of code is no new target (`target-unmanaged`), and a project with no commit cannot be sealed over (`base-not-sealed`). |
| `"<url>"` | In a Git clone managed by Emery at `.emery/vcs/repos/<name>`. | Cloned on first use and fetched on subsequent runs. The head is the remote's default branch (`origin/HEAD`). |
| Omitted | In a local Git repository created and managed by Emery at `.emery/vcs/repos/<name>`. | Initialized automatically during the first `emery apply`. The first sealed `Revision <id>` commit becomes the repository's root commit. |

Here `<name>` is `[target] name` in `emery.toml`, or the target adapter's package name if `name` is omitted. Each `.emery/vcs/repos/<name>` directory belongs permanently to the URL or managed repository that first created it, and deleting `.emery/vcs/repos/` deletes the result branch it holds.

---

## The result branch

Every target has exactly one **result branch**, `emery/<target>`: a local branch in the target's repository, named for the target rather than for any revision. `emery apply` moves it onto each seal, and `emery build` moves it onto each verified wave, each only from where that run read it: a branch another run moved in between is left where it stands (`proposal-stale`). Emery never pushes it.

What is **current** for a target is decided by that branch alone:

- **The branch exists:** its tip is current, even if your checkout is on an orphan branch with no commit yet.
- **The branch does not exist yet (first use):** the commit the repository stands at is current: `HEAD` for the project or a created repository, `origin/HEAD` for a clone.
- **Neither ref names a commit:** only an Emery-managed target can receive its first seal. An unborn project checkout is not a bootstrap destination, and a remote must have a default branch with a commit.

Earlier seals, `Revision:` and slice trailers, the content of `.emery/storage/`, and branches the remote holds under the same name are never read to decide it.

### Where the checkout stands

The repository's head is compared with the branch's tip:

| The head | Outcome |
| --- | --- |
| At the tip, or an ancestor of it (behind) | Normal: the tip is current. |
| A descendant of the tip (it holds commits the tip lacks) | `checkout-ahead` |
| Neither (each holds commits the other lacks) | `checkout-diverged` |

`emery show` always reads the tip. `specify`, `amend`, `apply`, and `build` refuse an ahead or diverged checkout before anything loads, and nothing is changed. The refusal names both refs and both commits.

### Selecting your own commit

Emery never adopts a commit it did not write. When your checkout is ahead because you committed on it, you select that commit yourself, after you have checked it:

1. Work in the repository named in the refusal (for a URL target, `.emery/vcs/repos/<name>`). Review `git diff <result> <commit> -- spec/` using the reported hashes. For a clone, `<commit>` is the fetched `origin/HEAD`, not necessarily its checked-out `HEAD`.
2. Verify `<commit>` read-only, in a clean copy.
3. Move the branch, only if it still stands where the refusal said: `git update-ref refs/heads/emery/<target> <commit> <result>`.
4. Re-run the verb.

For diverged lines, integrate both on a branch you own first, then select the merge commit the same way.

In a teammate's fresh clone, a published result may exist only as `origin/emery/<target>`. After verifying that commit, create the missing local branch with `git branch emery/<target> origin/emery/<target>`. No checkout or force update is required.

---

## What a target holds

Emery reads the `spec/` directory of the commit that is current, and nothing else, and sorts it into one of these:

| `spec/` at that commit | What it is | What `emery specify` does |
| --- | --- | --- |
| No commit in an engine-managed repository | A new target | Drafts and stages a candidate, which `apply` seals as the root commit. |
| No commit in the project checkout (`repository = "."`) | No base Emery can seal over | `base-not-sealed` before drafting; omit `repository` to let Emery create the target repository. |
| No `spec/` entry | Code Emery does not manage | Refuses `target-unmanaged`. |
| `spec.json` and `design.json` stamped grammar 10, with `plan.json` | A grammar 10 revision | Refuses `spec-legacy`. `amend`, `apply`, and `build` still read it. |
| `spec.json` and `design.json` stamped grammar 11, nothing else | A grammar 11 pair | Passes the gate, then refuses before any adapter loads, since drafting over a pair lands later. `show spec` and `show design` render it. |
| One pair document alone | Incomplete | Refuses `spec-incomplete`. |
| A pair document that does not read, or breaks the pair's record or link rules | Malformed | Refuses `spec-malformed`. |
| A grammar this binary does not read, or two grammars | Unsupported | Refuses `spec-unsupported`. |
| A pair beside any other entry, files with no pair, or `spec` or a document that is not a regular file | Ambiguous | Refuses `spec-ambiguous`, naming what stands there. |
| Grammar 10 documents that read as no one revision | Edited or merged by hand | Refuses `spec-mismatch`. |

A grammar 10 revision is never adopted as a pair, however Emery sealed it, built it, or verified it. Use `emery amend` to change that revision. Converting its documents to grammar 11 is not a recovery for `spec-legacy`: this release can display a pair but cannot amend or build it.

---

## How `emery apply` seals a revision

Running [`emery apply`](../reference/cli/apply.md) (or passing `--apply` to `specify` or `amend`) promotes the currently staged candidate or amendment into the target repository:

1. **Resolves the target and checks the binding:** Emery reads what is current as above, at the seal itself (under `--apply`, after drafting), refuses an ahead or diverged checkout, and refuses `proposal-stale` unless the target stands as it did when the item was staged.
2. **Selects the base commit:**
   - A **candidate** bootstraps a new target, with no base: the engine creates the repository and seals the root commit, only while the repository still has none.
   - An **amendment** starts from the commit its base revision was read at, which must still be current.
3. **Writes `spec/`:** in a temporary worktree at `.emery/vcs/revision` over the base, or in the checkout of a repository created now.
4. **Runs the secret gate:** Emery scans the three JSON documents for accidentally embedded credentials ([Security and sandboxing](security-and-sandbox.md#the-secret-gate-secret-detected)) before creating a commit.
5. **Commits and moves the branch:** Emery creates a single commit, moves `emery/<target>` to it, removes the temporary worktree, and clears the staging area.

Sealing never modifies your project's checked-out working tree or moves your active Git branch.

### Commit structure and trailers

Every sealed revision commit uses a structured commit message:

```text
Revision <id>

Revision: <id>
Parent: <parent-revision-id>
Base: <base-commit-sha>
```

When sealing an amendment, the commit message also records summary trailers after `Base:`:

- `Added: <count>`
- `Changed: <count>`
- `Retired: <count>`
- `Parts: PART-002 orders changed, PART-004 export removed` (omitted when part definitions did not change)

These trailers are history for people and for `emery build`'s resume. They never decide what is current.

---

## See also

- [Glossary](../glossary.md) — definitions of revisions, candidates, amendments, and the result branch.
- [Synthesis, authority, and the technology boundary](synthesis-and-authority.md) — how `emery specify` and `emery amend` turn source claims into a revision.
- [Wave-based builds and verification](wave-builds.md) — how `emery build` turns a sealed revision on `emery/<target>` into verified commits.
- [`emery apply` CLI reference](../reference/cli/apply.md) — flags, JSON output, and error codes for sealing.
