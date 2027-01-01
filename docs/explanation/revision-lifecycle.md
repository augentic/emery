# Specification lifecycle

This page explains where a target's specification lives, what decides which documents are current, and how numbered changes become the next ones. It is for developers and operators who want to understand where specification state lives and what a target must hold before `emery change` will author a change for it.

## Contents

- [Overview: changes and what is current](#overview-changes-and-what-is-current)
- [Changes (the change store)](#changes-the-change-store)
  - [Each change stands alone](#each-change-stands-alone)
  - [Review is the approval](#review-is-the-approval)
  - [A build completes its change](#a-build-completes-its-change)
- [Target repository modes](#target-repository-modes)
- [The result branch](#the-result-branch)
  - [Where the checkout stands](#where-the-checkout-stands)
  - [Selecting your own commit](#selecting-your-own-commit)
- [What a target holds](#what-a-target-holds)
- [Record identity](#record-identity)
- [Resolving a change request](#resolving-a-change-request)
- [See also](#see-also)

---

## Overview: changes and what is current

Emery keeps proposed changes apart from current documents:

1. **Changes (the change store):** numbered [change requests](../glossary.md#change-request) [`emery change`](../reference/cli/change.md) saved for a target, each holding only the records it edits.
2. **What is current (`spec/` on the result branch `emery/<target>`):** The target's [system specification](../glossary.md#system-specification), as three JSON documents under `spec/` in its repository.

`emery change` reads what is current and saves a change. [`emery show change`](../reference/cli/show.md) resolves an open change against what is current into one complete proposal, and [`emery build`](../reference/cli/build.md) builds exactly the proposal that review approved, in a working copy of its own. Bare `emery show spec` and `emery show design` read what is current alone. Deleting [local storage](../reference/deployment-profiles.md#the-storage-boundary) loses every saved local change, but does not change what is current in Git.

---

## Changes (the change store)

A change holds each record it edits as it stood at the commit it was authored at, beside its replacement, with work items that group them and the source claims behind each one. It is saved in the change store `[change] store` names, `local` by default, outside the target's repository. Nothing is committed when a change is saved.

### Each change stands alone

Every change has its own number, which stays the same through every edit, and an opaque version that every write checks and advances:

- Opening a change never reads, edits, or invalidates another. Two runs that overlap each open their own, and a run that fails or is interrupted saves nothing.
- Refining a change authors over it with its earlier edits applied, and saves over the version the run read. A write that finds the change moved since then saves nothing (`change-moved`).
- Abandoning a change is a conditional write too, and changes nothing in Git.
- A completed or abandoned change stays readable, with its state, but never changes again (`change-closed`).

### Review is the approval

A change is no proposal on its own: it names only the records it edits. [Resolving](#resolving-a-change-request) it against what is current yields one complete proposal, whose ID is a SHA-256 over the target, the commit it was resolved against, and the three documents. `emery show change <number>` shows that proposal and ends with the one command that builds it, `emery build --change <number> --proposal <id>`.

A build resolves the change again by the same rule and builds only when it yields the same ID, before any adapter loads. An edit to the change after its review, or a move of what is current, yields another ID, so the build is refused (`proposal-stale`) until the change is reviewed again. Regrouping the change's work items alone keeps the ID.

A change too large to build at once is still reviewed whole. Where the project's [`[plan]` table](../reference/config.md#the-plan-table) divides it, the review also lists its [milestones](../glossary.md#milestone): the ordered steps it would be delivered in, each a complete specification with its size, worked out by code from the saved change. The plan changes neither the proposal nor its ID, and nothing is saved. `emery change <number> --milestone` then opens the first milestone as a change of its own: a new numbered change for the same target, authored at the current commit, holding exactly that milestone's records under the placeholders the larger change gave them, and linked in the store to the change it was opened from. It is reviewed, approved by its own proposal ID and built like any change, while the larger change stays as it was. A run that finds a milestone of the change open opens no other, though two runs at once can each open one; the next run names both, and the operator abandons one.

Once the result branch proves a milestone delivered, the next `--milestone` run carries the larger change forward before it opens another. Each record the milestone delivered leaves the larger change, matched by its placeholder and subject, title or name, or by its original; each remaining reference names the permanent ID the record took; a definition contract delivered for only some of its requirements stays as a change to the record Git holds that widens it. The larger change moves to the current commit and is saved over the version read. Nothing else records a plan's progress: the store's links, each milestone's delivery and Git decide it. Until the larger change is carried forward, its review is refused, naming the command that carries it. Once what is left is no longer divided, the run opens nothing: the larger change is its own last milestone, reviewed and built under its own number.

### A build completes its change

A build reads the change again just before it publishes, so a change edited or abandoned while it was built is never published (`change-moved`). Once a build publishes the verified commit to the result branch, it completes the change at the version it read, recording the proposal and the commit. A change another run edited or abandoned meanwhile is never overwritten: the run says the branch moved and the change was not completed (`change-moved`). A completed change is never built again.

If a build stops after publishing but before completing the change, run the same build command again. Emery finds the published commit by the receipt its message carries and proves it from Git, then completes the change without building, even after later deliveries have moved the result branch. Building a completed change again reports that delivery in the same way. See [Retrying after publication](builds.md#retrying-after-publication).

---

## Target repository modes

A target's specification lives inside the Git repository the `[target]` table in `emery.toml` names. Emery supports three target repository modes:

| `[target] repository` | Where the specification lives | Base commit rules |
| --- | --- | --- |
| `"."` | Directly inside your current project's Git repository. | The directory must be a Git repository (`repository-required`). During `emery build`, the working tree outside `.emery/` must also have no uncommitted changes. A project of code is no new target (`target-unmanaged`), and a project with no commit is refused (`checkout-uncommitted`). |
| `"<url>"` | In a Git clone managed by Emery at `.emery/vcs/repos/<name>`. | Cloned on first use and fetched on subsequent runs. The head is the remote's default branch (`origin/HEAD`). |
| Omitted | In a local Git repository Emery keeps at `.emery/vcs/repos/<name>`. | `emery change` creates it, with a first commit holding an empty specification, when it is absent or has no commit. While it has no result branch over that empty specification, the target is new. |

Here `<name>` is `[target] name` in `emery.toml`, or the target adapter's package name if `name` is omitted. Each `.emery/vcs/repos/<name>` directory belongs permanently to the URL or managed repository that first created it, and deleting `.emery/vcs/repos/` deletes the result branch it holds.

---

## The result branch

Every target has exactly one **result branch**, `emery/<target>`: a local branch in the target's repository, named for the target rather than for any change. A passing `emery build` points it at the verified commit only if it still stands where the change was resolved. A competing move is `proposal-stale`. Emery never pushes it.

What is **current** for a target is decided by that branch alone:

- **The branch exists:** its tip is current, even if your checkout is on an orphan branch with no commit yet.
- **The branch does not exist yet (first use):** the commit the repository stands at is current: `HEAD` for the project or a created repository, `origin/HEAD` for a clone.
- **Neither ref names a commit:** only an Emery-managed repository is started, by `emery change`, with a first commit holding an empty specification. An unborn project checkout is not, and a remote must have a default branch with a commit.

Commit trailers, the change store, and branches the remote holds under the same name are never read to decide it.

### Where the checkout stands

The repository's head is compared with the branch's tip:

| The head | Outcome |
| --- | --- |
| At the tip, or an ancestor of it (behind) | Normal: the tip is current. |
| A descendant of the tip (it holds commits the tip lacks) | `checkout-ahead` |
| Neither (each holds commits the other lacks) | `checkout-diverged` |

When the result branch exists, every view reads its tip. `change` and `build` refuse an ahead or diverged checkout before anything loads, and nothing is changed. The refusal names both refs and both commits.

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

| `spec/` at that commit | What it is | What `emery change` does |
| --- | --- | --- |
| No commit in an engine-managed repository | Not yet started | Creates the repository and its first commit, holding an empty specification, then authors over it. |
| The empty specification of an engine-managed repository with no result branch | A new target | Authors additions alone, and refuses sources that state no requirement. |
| No commit in the project checkout (`repository = "."`) | No base | Refuses `checkout-uncommitted`; omit `repository` to make the target new. |
| No `spec/` entry | Code Emery does not manage | Refuses `target-unmanaged`. |
| `spec.json`, `design.json` and `contracts.json`, nothing else | A [system specification](../glossary.md#system-specification) | Authors changes to it. |
| One of the three documents missing | Incomplete | Refuses `spec-incomplete`. |
| A document that does not read, holds a field the format lacks (such as a version), breaks a record or link rule, or is laid out otherwise than Emery writes it | Malformed | Refuses `spec-malformed`. |
| Unexpected entries, a non-directory at `spec`, or a document that is not a regular file | Ambiguous | Refuses `spec-ambiguous`, naming what stands there. |

Every refusal comes before any source is extracted. Emery converts no document from another format: one that does not read as this format is malformed.

---

## Record identity

Requirements (`REQ-NNN`), their scenarios (`SCN-NNN`), decisions (`ADR-NNN`) and contracts (`CON-NNN`) are records with stable IDs. A change:

- leaves every record no claim touches out of the change, so it stands byte for byte;
- keeps a matched record's ID, whatever else changes about it, and a replaced scenario's ID; a new scenario takes the next ID above the highest its requirement holds;
- names each new record by a placeholder (`REQ-NEW-1`). Resolution allocates its permanent ID per kind above the highest that kind held in `spec/` anywhere in the history reachable from the current commit, through every parent, so an ID a retired record held is never given to another. A new target's history is its first commit, which holds no ID.

To find those IDs, Emery reads the three specification paths directly from Git at each ancestor. Even a commit that changed no document is visited, but none needs a checkout. A scenario ID stays reserved within its requirement, even if only a merged branch held it.

Unlike the current specification, a historical document need not be complete. An absent file contributes no IDs. Emery warns and skips a document it cannot parse as JSON. It reads a symbolic link's target text, never the file it points to. If Git cannot read a path or it holds another kind of entry, the run stops rather than risk reusing an ID.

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
- An `authored-at` commit the repository no longer holds, or one the current commit does not descend from, fails with `revision-not-found`. Even reconciliation requires that history. Abandon the request and author it again over the current specification.

Resolution writes nothing. Ordinary refinement also keeps `authored-at` and refuses a changed original before reading sources. Explicit [reconciliation](../how-to/resolve-conflicts.md#resolve-a-saved-change-that-no-longer-applies) sets those edits aside and matches new claims to the conflicting records alone. Git's current version becomes the original for each restated edit. Silence drops the conflicting edit, not the current record. Unaffected edits stay out of model turns. Only saving the new version advances `authored-at`, so reconciliation requires a store that can prevent overwriting another version.

The proposal ID covers the target, the current commit and the three documents. A new base or changed contract content therefore needs a new approval, even when the edits are identical. Regrouping the request's work items alone does not.

Records Git added since `authored-at` are listed beside the request's additions for review, never matched to them automatically. Reconciliation reports those additions when it saves because a conflict may have prevented review. [`emery show change <number>`](../reference/cli/show.md#reviewing-a-saved-change-emery-show-change) then compares only additions since the new `authored-at`.

---

## See also

- [Glossary](../glossary.md) — definitions of the system specification, change requests, proposals, and the result branch.
- [Synthesis, authority, and the technology boundary](synthesis-and-authority.md) — how `emery change` turns source claims into a change.
- [Building and verifying a proposal](builds.md) — how `emery build` builds and verifies the proposal a review approved.
