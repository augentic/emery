# `emery roadmap`

This page is the CLI reference for `emery roadmap`, which publishes the work breakdown of the proposal staged for a target as GitHub issues on a Projects v2 board, drafting, reconciling, refining, or resuming the breakdown on the way. It is for operators reviewing a proposal's work on GitHub and for scripts driving that review.

> [!WARNING]
> **Run one writer per target.** `emery roadmap` and `emery specify` for the same target must not overlap, from this workspace, another process, or another workspace. Emery rechecks the staged proposal before each item and stops on a change it sees, but it does not make concurrent use safe.

> [!WARNING]
> **Issues in a public repository are public**, whatever the board's visibility. Emery publishes to the repository `[roadmap]` names without asking, and its output says when the issues are public.

## Contents

- [Synopsis](#synopsis)
- [Description](#description)
  - [The destination](#the-destination)
  - [Drafting, refining, and resuming](#drafting-refining-and-resuming)
  - [What Emery writes on GitHub](#what-emery-writes-on-github)
  - [Reused record IDs](#reused-record-ids)
- [Options](#options)
- [Credential](#credential)
- [Text output](#text-output)
- [JSON output](#json-output)
- [Errors and recovery](#errors-and-recovery)
- [See also](#see-also)

---

## Synopsis

```bash
emery roadmap                                        # draft, reconcile with a new proposal, or publish the saved breakdown again
emery roadmap --feedback "Combine the export issues"  # guide the draft or reconciliation, or refine the saved breakdown
emery roadmap --config changes.toml                  # name the target and destination in another file
```

---

## Description

`emery roadmap` reads the target from the `[target]` table and the GitHub destination from the [`[roadmap]` table](../config.md#the-roadmap-table) of `--config [<path>]`, or the project-root `emery.toml`. A change file lacking either table inherits the project's. The target is selected as for [`emery show amendment`](show.md), and only the proposal [`emery specify`](specify.md) staged for it is eligible: with none, the command fails with `nothing-staged` before GitHub is asked anything.

Every call is the same one operation, in order:

1. Refuse blank `--feedback`, then pin the proposal staged for the target.
2. Resolve the destination, held to the one the target's roadmap published to.
3. Draft, reconcile, refine, or resume the breakdown, over the proposal pinned in step 1.
4. Trace the issues the breakdown affects, then publish it.

Nothing here builds, approves a specification, or moves a branch. GitHub is a destination for review, never a source of specification or breakdown changes.

### The destination

`[roadmap]` names the issue `repository` and the `project` number of a board in the organization that owns it, as the board's URL shows it. Every call resolves both from GitHub, with the visibility of each. The first call publishes: Emery asks for no confirmation of the destination. Before each write it resolves them again, and a repository or board that now resolves to another node stops the call with `conflict`, with nothing sent.

Each target has one roadmap, and once it has published it keeps its repository and board. Pointing `[roadmap]` at another one, or at one GitHub now resolves to another node, is refused with `conflict` before anything is drafted or written. Restore `repository` and `project` to the destination it published to.

### Drafting, refining, and resuming

| Saved breakdown for the target | `--feedback` | What the call does |
| --- | --- | --- |
| None | Absent | Asks the model to group the proposal's changes into work items, saves that breakdown, and publishes it. |
| None | Given | Asks the model to group the proposal's changes into work items as the feedback asks, saves that breakdown, and publishes it. No unguided draft is published first. |
| Saved for an earlier proposal | Absent or given | Reconciles: asks the model to carry the saved breakdown to the staged proposal, guided by any feedback, keeping the ID of every item whose work continues, and publishes it. |
| Saved for the staged proposal | Given | Asks the model to revise the saved breakdown from the feedback, keeping the ID of every item that survives, and publishes it. |
| Saved for the staged proposal | Absent | Publishes the saved breakdown again with no model turn. This resumes a stopped run; once every issue reads as the breakdown renders it, it writes nothing. |

Feedback groups and words work; it never changes an obligation, and no item drops one to satisfy it. Whether it guides a first draft or refines a saved breakdown, feedback Emery cannot apply ends the call with exit `0`, and nothing is saved, confirmed, or published:

- Feedback the records cannot ground is explained, with what to clarify. Run the command again with clearer, self-contained feedback.
- Feedback that would change a requirement or decision names that record. Make the change with `emery specify`; the next call reviews the proposal it stages.

Emery keeps no conversation between calls: each call reads only its own feedback. Blank `--feedback` is refused with `bad_request`, and `--feedback` carrying a credential with `secret-detected`, before anything is read: such feedback never reaches the model or a saved breakdown.

After a new `emery specify` run, the saved breakdown was drafted for an earlier proposal, and the next call reconciles it with the staged proposal: one model turn, with or without feedback. An item whose work continues keeps its ID and its issue, which is updated in place only where its title or body changes. Emery never drafts a new breakdown over issues it already published. A repeat for the same proposal takes no model turn.

### What Emery writes on GitHub

- Each item that stands as work gets one issue in the `[roadmap] repository`, put on the board. Its body holds the outcome, the conditions that show it done, the records it adds, changes, withdraws, or preserves, and a hidden marker.
- A surviving item's issue has its title and body updated in place. Comments, labels, fields, state, and cards are never touched.
- An issue whose title, body, or card was changed on GitHub since Emery last applied it stops the call before any write (`issue-conflict`). Emery never overwrites or imports the edit.
- A flagged or dropped item's issue is reported and left alone. Emery never closes, archives, deletes, or reopens an issue.
- Each write is journaled before it is sent, so a call that stops partway names how far each item got, and the next call resumes without creating an issue twice.

### Reused record IDs

Two proposals over the same base can give a new record ID different content. Until the result branch holds the record as it was published, nothing shows that the new content is the same work: neither a staged proposal nor a private build candidate counts.

So when a new proposal changes or withdraws a record an issue was published with as an addition, and the result branch does not hold that record as published, Emery separates the issue:

- The issue is left as it is. It is never updated, closed, or marked, even if it names other records too.
- The new work gets an item ID of its own, above every ID the roadmap used, and a new issue. This holds whether the model kept the item's ID, flagged it, or gave the work to new items.
- The output pairs the two links: the issue left as it is, and the items that deliver the reused record now.

A repeat, and a later refinement of the same proposal, keep the new work's issue and still leave the original alone. There is nothing to confirm.

---

## Options

| Flag | Default | Description |
| --- | --- | --- |
| `--feedback <TEXT>` | *(none)* | Guide the draft or the reconciliation with a new proposal, or refine the saved breakdown, with this feedback in plain words. Must not be blank. |
| `--config [<path>]`, `-c` | `emery.toml` | The file naming the `[target]` and `[roadmap]` tables. The omitted value selects `emery.toml`. |

---

## Credential

The runtime reads a GitHub token from the `GITHUB_TOKEN` environment variable. The native host holds it; no guest, adapter, or model sees it, and it never belongs in `emery.toml`. The token needs permission to read and write the repository's issues and to add items to the organization's project. Without one, the command fails with `bad_request` (`no GitHub credential is configured`) once it reaches GitHub. Other commands do not need it.

---

## Text output

```text
published breakdown 3f9a0c51e2d4 (refined)
  board https://github.com/orgs/acme/projects/7
  issues in acme/orders-roadmap
  the issues are public: anyone can read them
  `ITEM-002` published (https://github.com/acme/orders-roadmap/issues/22)
  flagged, left for you to reconcile: ITEM-001
  REQ-004 names other work now: item `ITEM-003` (https://github.com/acme/orders-roadmap/issues/23) left as it is; new work in item `ITEM-004` (https://github.com/acme/orders-roadmap/issues/24)
  affected issues:
    item `ITEM-001` (https://github.com/acme/orders-roadmap/issues/21) report-only: flagged (ITEM-002 now covers the CSV retirement)
    item `ITEM-002` (https://github.com/acme/orders-roadmap/issues/22) update: now names REQ-001, which item `ITEM-001` (https://github.com/acme/orders-roadmap/issues/21) named
```

The first line names the revision published and how it was reached: `drafted`, `reconciled`, `refined`, or `resumed`. `the issues are public` follows the repository only when it is public, whatever the board's visibility. A `names other work now:` line pairs each issue a [reused record ID](#reused-record-ids) separates with the items that deliver that record now. An `uncovered by any item:` line lists changes of the proposal no item names. `affected issues:` lists each published issue the revision affects, with its action and why, from the trace taken before publishing.

Feedback Emery cannot apply prints the obstacle, its explanation, and the next step. The first line names the breakdown that still stands, when one is saved:

```text
nothing saved or published: the feedback would change a requirement or decision; breakdown 3f9a0c51e2d4 stands
  Keeping the CSV export changes REQ-001, which the proposal retires.
  next: make that change with `emery specify`, then run `emery roadmap` on the proposal it stages
```

Unclear feedback prints `the feedback is unclear` and ``next: run `emery roadmap --feedback` again with clearer, self-contained feedback``.

---

## JSON output

See [CLI output shapes](../cli-output-shapes.md#emery-roadmap).

---

## Errors and recovery

| Error code | Exit | Cause | Recovery |
| --- | --- | --- | --- |
| `build-target-required` | `1` | No `[target]` table in `--config` or `emery.toml`. | Add `[target]`, or pass `--config <path>` naming one. |
| `bad_request` | `1` | No `[roadmap]` table; a malformed `[roadmap]` key; blank `--feedback`; no `GITHUB_TOKEN`; or GitHub refused the credential or a request. | Do what the message and hint name. |
| `nothing-staged` | `2` | No proposal is staged for the target. | Run `emery specify`. |
| `proposal-stale` | `1` | The staged proposal was drafted over another commit or result-branch standing than what is current, or is already built; or another proposal was staged in place of the one the call pinned while it ran. Nothing more is saved or written. | Run `emery specify` again, then this command. |
| `issue-conflict` | `5` | An issue to update was edited on GitHub. Nothing was written. | Restore the issue as Emery last applied it, or refine so the item is flagged. |
| `publish-uncertain` | `5` | A create may have landed and no single issue carries its marker, or its card is archived. | Look in the repository, closed issues included, then run the command again. Never delete Emery's state to retry. |
| `conflict` | `5` | The target's roadmap published to another repository or board than `[roadmap]` names; the repository or board resolved to another node during the call, with nothing sent; or another run changed the target's breakdown or publishing state meanwhile. | Restore `repository` and `project` in `[roadmap]`; otherwise run the command again once the other run finishes. |
| `projection-missing` | `5` | This workspace holds no publishing state for the target, yet issues carry its markers. | Publish from the workspace that holds the state, or restore it here. |
| `secret-detected` | `1` | `--feedback` carries a credential, refused before any model turn or write; or an issue's title or body carries one, and nothing is sent. | Remove the credential from `--feedback`; or remove it from the sources, re-run `emery specify`, then this command. |
| `bad_gateway` | `4` | GitHub or the model failed upstream. A stopped publication names how far each item got. | Run the command again; it resumes. |

---

## See also

- [Review a proposal's work on GitHub](../../how-to/review-on-github.md) — the operator walkthrough.
- [`emery specify`](specify.md) — stage the proposal this command reviews.
- [Configuration](../config.md#the-roadmap-table) — the `[roadmap]` table.
- [CLI output shapes](../cli-output-shapes.md#emery-roadmap) — the JSON envelope and recovery codes.
