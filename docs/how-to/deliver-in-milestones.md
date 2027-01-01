# Deliver a large change in milestones

This guide walks one change too large to build at once through its [milestones](../glossary.md#milestone): each opened as a change of its own, reviewed and built by its own proposal ID, until the larger change itself is the last. No source adapter runs and no model is asked to open or carry a milestone.

## Contents

- [Before you start](#before-you-start)
- [1. Set the plan](#1-set-the-plan)
- [2. Review the larger change](#2-review-the-larger-change)
- [3. Open the first milestone](#3-open-the-first-milestone)
- [4. Review and build it](#4-review-and-build-it)
- [5. Carry the larger change forward](#5-carry-the-larger-change-forward)
- [6. Build the last milestone](#6-build-the-last-milestone)
- [When a run stops](#when-a-run-stops)
- [See also](#see-also)

---

## Before you start

You need an open change for the target, saved in the `local` change store. This guide uses change 3, which adds nine requirements under three [stems](../glossary.md#stem). The `github` store opens no milestone yet.

## 1. Set the plan

Add a [`[plan]` table](../reference/config.md#the-plan-table) to `emery.toml`, with the most requirements one milestone adds, changes or retires:

```toml
[plan]
budget = 4
```

`order` can list the stems to deliver first.

## 2. Review the larger change

```bash
emery show change 3
```

The review lists the milestones under `## Milestones`, each with the records it holds and what it adds. The proposal it shows is still the whole change. The review ends with the command that opens the next milestone, in place of a build command.

## 3. Open the first milestone

```bash
emery change 3 --milestone
```

```text
opened change 4 for target shop
  a milestone of change 3
  authored at 9f8e7d6c
  4 changes: add REQ-NEW-1, add REQ-NEW-2, add REQ-NEW-3, add CON-NEW-1
  review it with `emery show change 4`
```

Change 4 holds exactly the first milestone's records, under the placeholders change 3 gives them. Change 3 stays as it was. While change 4 is open, the same command opens nothing and names it.

## 4. Review and build it

Review change 4, then build the proposal ID its review prints, as for any change:

```bash
emery show change 4
emery build --change 4 --proposal <the ID the review printed>
```

A milestone may be refined before it is built, with sources or `--example`. It is carried forward as it is delivered: an edit the larger change holds for a record the milestone also edits is dropped once the milestone is delivered, whatever the larger change's edit says, so make such an edit in the milestone rather than the larger change.

## 5. Carry the larger change forward

Once the build publishes, run the same command again:

```bash
emery change 3 --milestone
```

```text
opened change 5 for target shop
  a milestone of change 3
  change 3 carried forward past milestone 4
  authored at 1a2b3c4d
  3 changes: add REQ-NEW-4, add REQ-NEW-5, change CON-007
  review it with `emery show change 5`
```

The run first proves from Git that the result branch holds change 4's delivery. It then saves change 3 without what change 4 delivered: each delivered record leaves it, and each remaining reference names the permanent ID the record took. A definition contract change 4 delivered for some of its requirements stays in change 3 as a change that widens the record Git holds, here `CON-007`. Change 3 is now authored at the current commit, and the run opens the next milestone from what is left. If another change added records to Git since change 3 was last authored, the run lists them under `compare additions before approval`, beside change 3's own additions, since its review stops showing them: compare them before you approve the next milestone.

Until change 3 is carried forward, its review is refused, naming this command. Review, approve and build change 5 as in step 4.

## 6. Build the last milestone

When what is left fits the budget, the run opens nothing:

```text
nothing opened for target shop: the `[plan]` table does not divide change 3, so it is its own last milestone
  change 3 carried forward past milestone 5
  review it with `emery show change 3`
```

Change 3 is its own last milestone. Its review ends with its build command, and building it completes change 3. The result branch then holds every record the undivided change proposed.

## When a run stops

- **A run was interrupted.** Run the same command again. Each run carries forward only what the larger change still holds, then opens one milestone.
- **The delivery cannot be confirmed.** The run names the milestone and its commit, and saves nothing. Restore the result branch to a commit that reaches the delivery the change store records, then run again.
- **Another run wrote the larger change (`change-moved`).** Read it with `emery change 3`, then run the command again.
- **Every record was delivered.** The milestones delivered the whole change, for instance after a milestone was refined to hold more. Abandon the larger change with the `emery change 3 --abandon` command the message names.

## See also

- [`emery change`](../reference/cli/change.md#numbered-changes) — the `--milestone` option.
- [Milestones](../reference/cli/show.md#milestones) — how the `[plan]` table divides a change.
- [Later milestones](../explanation/builds.md#later-milestones) — what a later milestone's verification judges.
