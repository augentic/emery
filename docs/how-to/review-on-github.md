# Review a proposal's work on GitHub

This guide shows how to publish the work a staged proposal implies as GitHub issues on a Projects v2 board with `emery roadmap`, refine that breakdown from feedback, and recover a run that stopped. It is for operators who review work on a GitHub board.

> [!WARNING]
> **One writer per target.** Never run `emery roadmap` and `emery specify` for the same target at the same time, from this workspace, another process, or another workspace. Emery rechecks the staged proposal before each issue and stops on a change it sees, but concurrent use is not safe.

> [!WARNING]
> **Issues in a public repository are public**, even when the board is private. Use a private repository unless the work may be seen by anyone.

## Contents

- [Before you start](#before-you-start)
- [1. Name the destination](#1-name-the-destination)
- [2. Confirm the destination](#2-confirm-the-destination)
- [3. Refine the breakdown](#3-refine-the-breakdown)
- [4. Resume a run that stopped](#4-resume-a-run-that-stopped)
- [5. After a new proposal](#5-after-a-new-proposal)
- [Settle what Emery will not do for you](#settle-what-emery-will-not-do-for-you)
- [See also](#see-also)

---

## Before you start

- A proposal is staged for the target: run [`emery specify`](../reference/cli/specify.md) and review it with `emery show amendment`.
- An issue repository and a Projects v2 board exist in one organization.
- A GitHub token that can write the repository's issues and add items to the board is exported as `GITHUB_TOKEN`. Keep it out of `emery.toml` and the project directory.

---

## 1. Name the destination

Add a `[roadmap]` table beside the project's `[target]` in `emery.toml`:

```toml
[target]
name = "orders-service"
adapter = "emery:omnia@0.39.0"
repository = "."

[roadmap]
organization = "acme"            # owns the board
project = 7                      # the board's number, from its URL
repository = "acme/orders-roadmap"
lineage = "orders"               # names this breakdown; keep it stable
```

Every key is required. Emery never infers them from a remote or a target's name. See [the `[roadmap]` table](../reference/config.md#the-roadmap-table).

---

## 2. Confirm the destination

```bash
emery roadmap
```

The first call is refused with `destination-unconfirmed` and writes nothing. Its message names the repository and the board, the visibility of each, whether the issues are public, and a confirmation:

```text
error[destination-unconfirmed]: the GitHub destination of target `orders-service`, lineage `orders`, is not authorized: no confirmation is saved for it. Confirm repository `acme/orders-roadmap` (private) and project `acme` #7 (private) before Emery writes to them, with confirmation `5b0c…`
```

If that is where Emery may write, pass the confirmation:

```bash
emery roadmap --confirm-destination 5b0c…
```

Emery drafts a breakdown, creates one issue per work item, puts each on the board, and prints the board, each issue's link, and any change of the proposal no item covers. There is no preview to approve first: the issues are the review surface.

---

## 3. Refine the breakdown

Look at the issues on the board, then say what to change:

```bash
emery roadmap --feedback "Combine the export issues; keep the permission rule a condition of the combined item."
```

Emery revises the breakdown and updates the issues of the items that survive in place, at the same URLs. It does not ask to confirm the destination again. An item that no longer stands alone is flagged and its issue left as it is, listed under `affected issues:` for you to reconcile.

If the feedback would change what a requirement or decision obliges, Emery asks a question instead and publishes nothing. Take that change through `emery specify`, then refine again.

Stop refining when the board looks right. There is no review-complete step, and publishing never starts a build.

---

## 4. Resume a run that stopped

A call that stops partway, for example on a GitHub outage, fails with an envelope naming how far each item got:

```text
error[bad_gateway]: … Publishing stopped at item `ITEM-001`: `ITEM-001` pending-membership (https://github.com/acme/orders-roadmap/issues/21); `ITEM-002` unattempted
```

Run the command again with no flags. It publishes the saved breakdown with no model turn, settles each pending write, and never creates an issue twice. A clean repeat writes nothing.

---

## 5. After a new proposal

Once `emery specify` stages a new proposal, the saved breakdown was drafted for the earlier one, and a bare `emery roadmap` is refused with `proposal-stale`. Carry it over with feedback:

```bash
emery roadmap --feedback "Carry the breakdown over to the new proposal."
```

If an issue was published for a new record whose ID the new proposal gives different content, the call stops with `issue-conflict`, naming the record and a confirmation. If the issue still describes the work, confirm it:

```bash
emery roadmap --carry 9e41…
```

---

## Settle what Emery will not do for you

- Emery never closes, archives, deletes, or reopens an issue. Close or archive a flagged item's issue yourself.
- Emery never overwrites an edit made on GitHub. If you changed a managed title or body, or removed a card, the next update to that issue stops with `issue-conflict` before any write: restore it as Emery last applied it, or refine so the item is flagged.
- Publish from one workspace. Emery's publishing state lives in that workspace's `.emery/storage`; elsewhere a first publication finds the issues' markers and stops with `projection-missing`. Never delete that state to retry.
- Status, comments, and other board fields are yours. Emery reads them only to detect conflicts.

---

## See also

- [`emery roadmap`](../reference/cli/roadmap.md) — options, output, and every refusal.
- [Configuration](../reference/config.md#the-roadmap-table) — the `[roadmap]` table.
- [Security, sandboxing, and gates](../explanation/security-and-sandbox.md) — where credentials live.
