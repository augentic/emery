# Specification lifecycle

This page explains where a target's specification lives, what decides which documents are current, and how `emery specify` proposes the next ones. It is for developers and operators who want to understand where specification state lives and what a target must hold before `emery specify` will propose for it.

## Contents

- [Overview: proposals and what is current](#overview-proposals-and-what-is-current)
- [Proposals (`.emery/storage`)](#proposals-emerystorage)
  - [One slot per target](#one-slot-per-target)
  - [Each proposal is bound to its base](#each-proposal-is-bound-to-its-base)
- [Target repository modes](#target-repository-modes)
- [The result branch](#the-result-branch)
  - [Where the checkout stands](#where-the-checkout-stands)
  - [Selecting your own commit](#selecting-your-own-commit)
- [What a target holds](#what-a-target-holds)
- [Record identity](#record-identity)
- [Resolving a change request](#resolving-a-change-request)
- [See also](#see-also)

---

## Overview: proposals and what is current

Emery keeps proposed specifications apart from current ones:

1. **Proposals (`.emery/storage/`):** At most one per target: the system specification [`emery specify`](../reference/cli/specify.md) last proposed for it, awaiting review.
2. **What is current (`spec/` on the result branch `emery/<target>`):** The target's [system specification](../glossary.md#system-specification), as three JSON documents under `spec/` in its repository.

`emery specify` reads what is current and stages a proposal. [`emery build`](../reference/cli/build.md) builds that proposal over what is current, in a working copy of its own. Bare [`emery show`](../reference/cli/show.md) reads what is current alone.

The engine can also save independent, numbered requests to edit the specification. These are inputs to a future proposal, not staged proposals. Claiming a staging slot does not replace a request. Deleting [local storage](../reference/deployment-profiles.md#the-storage-boundary) loses both the staged proposals and any saved local requests, but does not change what is current in Git.

---

## Proposals (`.emery/storage`)

A proposal holds the three documents of the next specification, whole, with the source claims behind each record it adds, changes, or retires stored alongside them. Review the staged proposal with `emery show amendment`.

### One slot per target

Each target has one slot, keyed by the target's name, and a run counter beside it. Once a run's arguments are checked and its target resolves, and before any source is extracted, the run takes the target's next run number and **claims** the slot: it records that this run is drafting, which makes any earlier proposal ineligible. Another target's slot is untouched. A slot that cannot be read stops the run before anything is drafted.

A run finishes only by a conditional write over its own claim, recording either the proposal it staged or that its sources change nothing. A run that fails or is interrupted leaves its claim standing, so nothing is ready; `show amendment` and `build` name the unfinished run.

Runs for one target may overlap, and the latest to claim the target wins:

- A run that finds a later run's claim already in the slot stops before it drafts anything.
- A run whose claim a later run replaced while it drafted cannot finish. It fails with `proposal-superseded`, stages nothing, and leaves the later run's claim and documents as they stand.

Each run writes its documents under its own run number, after which its record names them. A reader never finds a record naming documents that are not there, and two runs that propose the same specification never write over each other's documents. A build reads its proposal whole before any adapter loads, so a later claim never changes what a running build was given.

### Each proposal is bound to its base

A proposal records the target it was drafted for as Emery read it: the target's name, the commit it read (for a new target, the first commit `emery specify` gave its repository), and where the result branch stood (or that it did not exist yet). Its ID is a SHA-256 over the target, that commit, and the three documents, so two proposals of the same documents over different bases are different proposals.

---

## Target repository modes

A target's specification lives inside the Git repository the `[target]` table in `emery.toml` names. Emery supports three target repository modes:

| `[target] repository` | Where the specification lives | Base commit rules |
| --- | --- | --- |
| `"."` | Directly inside your current project's Git repository. | The directory must be a Git repository (`repository-required`). During `emery build`, the working tree outside `.emery/` must also have no uncommitted changes. A project of code is no new target (`target-unmanaged`), and a project with no commit is refused (`base-not-sealed`). |
| `"<url>"` | In a Git clone managed by Emery at `.emery/vcs/repos/<name>`. | Cloned on first use and fetched on subsequent runs. The head is the remote's default branch (`origin/HEAD`). |
| Omitted | In a local Git repository Emery keeps at `.emery/vcs/repos/<name>`. | `emery specify` creates it, with a first commit holding an empty specification, when it is absent or has no commit. While it has no result branch over that empty specification, the target is new. |

Here `<name>` is `[target] name` in `emery.toml`, or the target adapter's package name if `name` is omitted. Each `.emery/vcs/repos/<name>` directory belongs permanently to the URL or managed repository that first created it, and deleting `.emery/vcs/repos/` deletes the result branch it holds.

---

## The result branch

Every target has exactly one **result branch**, `emery/<target>`: a local branch in the target's repository, named for the target rather than for any proposal. A passing `emery build` points it at the verified commit only if it still stands as it did when the proposal was drafted. A competing move is `proposal-stale`; building an already-published proposal reports its result without another move. Emery never pushes it.

What is **current** for a target is decided by that branch alone:

- **The branch exists:** its tip is current, even if your checkout is on an orphan branch with no commit yet.
- **The branch does not exist yet (first use):** the commit the repository stands at is current: `HEAD` for the project or a created repository, `origin/HEAD` for a clone.
- **Neither ref names a commit:** only an Emery-managed repository is started, by `emery specify`, with a first commit holding an empty specification. An unborn project checkout is not, and a remote must have a default branch with a commit.

Commit trailers, the content of `.emery/storage/`, and branches the remote holds under the same name are never read to decide it.

### Where the checkout stands

The repository's head is compared with the branch's tip:

| The head | Outcome |
| --- | --- |
| At the tip, or an ancestor of it (behind) | Normal: the tip is current. |
| A descendant of the tip (it holds commits the tip lacks) | `checkout-ahead` |
| Neither (each holds commits the other lacks) | `checkout-diverged` |

When the result branch exists, the current-document views read its tip; `show amendment` reads the target's staged proposal instead. `specify` and `build` refuse an ahead or diverged checkout before anything loads, and nothing is changed. The refusal names both refs and both commits.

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
| No commit in an engine-managed repository | Not yet started | Creates the repository and its first commit, holding an empty specification, then proposes over it. |
| The empty specification of an engine-managed repository with no result branch | A new target | Proposes additions alone, and refuses sources that state no requirement. |
| No commit in the project checkout (`repository = "."`) | No base | Refuses `base-not-sealed`; omit `repository` to make the target new. |
| No `spec/` entry | Code Emery does not manage | Refuses `target-unmanaged`. |
| `spec.json`, `design.json` and `contracts.json`, nothing else | A [system specification](../glossary.md#system-specification) | Proposes changes to it. |
| One of the three documents missing | Incomplete | Refuses `spec-incomplete`. |
| A document that does not read, holds a field the format lacks (such as a version), breaks a record or link rule, or is laid out otherwise than Emery writes it | Malformed | Refuses `spec-malformed`. |
| Unexpected entries, a non-directory at `spec`, or a document that is not a regular file | Ambiguous | Refuses `spec-ambiguous`, naming what stands there. |

Every refusal comes before any source is extracted. Emery converts no document from another format: one that does not read as this format is malformed.

---

## Record identity

Requirements (`REQ-NNN`), their scenarios (`SCN-NNN`), decisions (`ADR-NNN`) and contracts (`CON-NNN`) are records with stable IDs. A proposal:

- carries every record no claim touches through byte for byte;
- keeps a matched record's ID, whatever else changes about it, and a replaced scenario's ID; a new scenario takes the next ID above the highest its requirement holds;
- allocates new IDs per kind above the highest that kind held in `spec/` anywhere in the history reachable from the base commit, through every parent, so an ID a retired record held is never given to another. A new target's history is its first commit, which holds no ID.

---

## Resolving a change request

A change request ([`emery:change`](https://github.com/augentic/emery/blob/main/wit/README.md#change-requests-emerychange)) holds only the records it edits, each as it stood at the commit it was authored at (`authored-at`), beside its replacement. The target may have moved since. Resolving the request applies it to what is current and yields a complete proposal deterministically. No source is read again and no model is asked.

Each original the request holds is compared byte for byte with the record of the same ID that is current:

- **Equal to the original:** the replacement stands, or the record retires.
- **Equal to the replacement already, or already retired:** the edit is no change.
- **Anything else:** a conflict. Two edits to different scenarios of one requirement conflict too, since the whole record is compared. Nothing is merged.

Every record the request does not hold stands as it is current. Additions take IDs in the order the request holds them, per kind, above the highest ID of that kind in the history reachable from the current commit, as [Record identity](#record-identity) describes. An added requirement's scenarios are numbered from `SCN-001`, and a contract naming an addition names its new ID. The whole result is then held to every rule a specification keeps, so a retirement that leaves an untouched contract naming a missing requirement is a conflict too.

Resolution refuses rather than guess:

- Conflicts and broken links fail with `proposal-unresolved`, naming each one. The author reconciles the request.
- An `authored-at` commit the repository no longer holds, or one the current commit does not descend from, fails with `revision-not-found`. Refining keeps `authored-at`, so the request is abandoned and authored again over the current specification.

Resolution writes nothing and never moves `authored-at`, and neither does refining the request. The proposal ID covers the target, the current commit and the three documents. A new base or changed contract content therefore needs a new approval, even when the edits are identical. Regrouping the request's work items alone does not. Records Git added since `authored-at` are listed beside the request's additions for review, never matched to them automatically. [`emery show change <number>`](../reference/cli/show.md#reviewing-a-saved-change-emery-show-change) shows a saved request resolved this way.

---

## See also

- [Glossary](../glossary.md) — definitions of the system specification, proposals, and the result branch.
- [Synthesis, authority, and the technology boundary](synthesis-and-authority.md) — how `emery specify` turns source claims into a proposal.
- [Building and verifying a proposal](builds.md) — how `emery build` builds and verifies the proposal staged for a target.
