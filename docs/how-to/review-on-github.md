# Review a proposal's work on GitHub

This guide shows how to publish the work a staged proposal implies as GitHub issues on a Projects v2 board with `emery roadmap`, guide or refine that breakdown with feedback, and recover a run that stopped. It is for operators who review work on a GitHub board.

> [!WARNING]
> **One writer per target.** Never run `emery roadmap` and `emery specify` for the same target at the same time, from this workspace, another process, or another workspace. Emery rechecks the staged proposal before each issue and stops on a change it sees, but concurrent use is not safe.

> [!WARNING]
> **Issues in a public repository are public**, even when the board is private. Use a private repository unless the work may be seen by anyone.

## Contents

- [Before you start](#before-you-start)
- [1. Name the destination and publish](#1-name-the-destination-and-publish)
- [2. Refine the breakdown](#2-refine-the-breakdown)
- [3. Resume a run that stopped](#3-resume-a-run-that-stopped)
- [4. After a new proposal](#4-after-a-new-proposal)
- [Settle what Emery will not do for you](#settle-what-emery-will-not-do-for-you)
- [Prove the review on a disposable board](#prove-the-review-on-a-disposable-board)
- [See also](#see-also)

---

## Before you start

- A proposal is staged for the target: run [`emery specify`](../reference/cli/specify.md) and review it with `emery show amendment`.
- An issue repository and a Projects v2 board exist in one organization, the repository's owner.
- A GitHub token that can write the repository's issues and add items to the board is exported as `GITHUB_TOKEN`. Keep it out of `emery.toml` and the project directory.

---

## 1. Name the destination and publish

Add a `[roadmap]` table beside the project's `[target]` in `emery.toml`:

```toml
[target]
name = "orders-service"
adapter = "emery:omnia@0.39.0"
repository = "."

[roadmap]
repository = "acme/orders-roadmap"  # the issue repository
project = 7                         # the board's number, from https://github.com/orgs/acme/projects/7
```

Both keys are required. The board belongs to the repository's owner, so `acme` is named once. Emery never infers either key from a remote or a target's name. See [the `[roadmap]` table](../reference/config.md#the-roadmap-table).

Each target has one roadmap. Once it publishes, it keeps that repository and board: a `[roadmap]` pointing elsewhere is refused with `conflict` until you restore it.

Then publish:

```bash
emery roadmap
```

The first call publishes: Emery asks for no confirmation of the destination, so check the `[roadmap]` table before you run it. Emery drafts a breakdown, creates one issue per work item, puts each on the board, and prints the board, each issue's link, and any change of the proposal no item covers. There is no preview to approve first: the issues are the review surface. When the repository is public, the output says so after the repository: `the issues are public: anyone can read them`.

If you already know how the work should be grouped, say so on that first call, and only the guided breakdown is published:

```bash
emery roadmap --feedback "Group the export changes in one issue."
```

---

## 2. Refine the breakdown

Look at the issues on the board, then say what to change:

```bash
emery roadmap --feedback "Combine the export issues; keep the permission rule a condition of the combined item."
```

Emery revises the breakdown and updates the issues of the items that survive in place, at the same URLs. An item that no longer stands alone is flagged and its issue left as it is, listed under `affected issues:` for you to reconcile.

On the first call or any later one, feedback Emery cannot apply saves and publishes nothing, and the output says why and what to do next:

- `the feedback is unclear`: run the command again with feedback that stands on its own, naming the issues or changes to regroup. Emery does not remember the feedback it could not apply.
- `the feedback would change a requirement or decision`: feedback never changes an obligation. Make that change with `emery specify`, then run `emery roadmap` on the proposal it stages.

Stop refining when the board looks right. There is no review-complete step, and publishing never starts a build.

---

## 3. Resume a run that stopped

A call that stops partway, for example on a GitHub outage, fails with an envelope naming how far each item got:

```text
error[bad_gateway]: … Publishing stopped at item `ITEM-001`: `ITEM-001` pending-membership (https://github.com/acme/orders-roadmap/issues/21); `ITEM-002` unattempted
```

Run the command again with no flags. It publishes the saved breakdown with no model turn, settles each pending write, and never creates an issue twice. A clean repeat writes nothing.

---

## 4. After a new proposal

Once `emery specify` stages a new proposal, run the same command:

```bash
emery roadmap
```

The saved breakdown was drafted for the earlier proposal, so Emery reconciles it with the new one in one model turn (`reconciled`). Each item whose work continues keeps its issue, updated in place only where its title or body changes. Add `--feedback` if you want the reconciliation grouped a particular way; you never need it. A repeat for the same proposal takes no model turn.

Sometimes the new proposal gives an added record's ID different content before that record was ever built. Emery then leaves the issue published for the old content as it is, publishes the new work as a new issue, and prints both links:

```text
  REQ-004 names other work now: item `ITEM-003` (https://github.com/acme/orders-roadmap/issues/23) left as it is; new work in item `ITEM-004` (https://github.com/acme/orders-roadmap/issues/24)
```

Close the original yourself if it no longer describes any work.

---

## Settle what Emery will not do for you

- Emery never closes, archives, deletes, or reopens an issue. Close or archive a flagged item's issue yourself.
- Emery never overwrites an edit made on GitHub. If you changed a managed title or body, or removed a card, the next update to that issue stops with `issue-conflict` before any write: restore it as Emery last applied it, or refine so the item is flagged.
- Publish from one workspace. Emery's publishing state lives in that workspace's `.emery/storage`; elsewhere a first publication finds the issues' markers and stops with `projection-missing`. Never delete that state to retry.
- Status, comments, and other board fields are yours. Emery reads them only to detect conflicts.

---

## Prove the review on a disposable board

To check `emery roadmap` against GitHub itself, run the live order-export journey from an Emery checkout. It drives the same review as the steps above on a board made for the purpose. `make test` never runs it, because it writes to GitHub.

You need:

- The Rust toolchain with the `wasm32-wasip3` target, and Git on `PATH`.
- A private issue repository and a Projects v2 board in one organization, made for this check. The journey reads the repository's visibility before its first write and refuses a public one, and never writes to the `augentic` organization's projects 2 and 3 or its `emery` and `omnia` repositories.
- A token that can write the repository's issues and the board's items, such as a classic token with the `repo` and `project` scopes. Put it in a file outside the Emery checkout.

Set every variable, then run the journey:

| Variable | Value |
| --- | --- |
| `ROADMAP_JOURNEY_ORG` | The organization that owns the repository and the board. |
| `ROADMAP_JOURNEY_REPO` | The repository's name, without the organization. |
| `ROADMAP_JOURNEY_PROJECT` | The board's number, from its URL. |
| `ROADMAP_JOURNEY_TOKEN_FILE` | The path of the token file. |
| `ROADMAP_JOURNEY_WRITE` | `<org>/<repo>#<project>`, naming the same destination, to allow the writes. |

```bash
cargo test --locked --test roadmap_journey -- --ignored --nocapture
```

The journey stages the order-export proposal, checks the repository is private, then publishes two issues, combines them, archives the CSV issue's card, refines again, repeats with no writes, and retitles the surviving issue to see Emery stop with `issue-conflict`. It then stages a proposal adding a requirement and reconciles with no feedback, which publishes one new issue, then stages one giving that requirement other content: Emery leaves the new issue as it is, publishes the work as another issue, pairs both links, and writes nothing on a repeat. It prints each step's issue links and the GitHub writes Emery sent, and fails at the first unmet expectation. The model's answers are scripted, so the run needs no model credentials.

Each run stages the proposal for a new target named `journey-<milliseconds>`, so you can run it again on the same destination: a run publishes and updates only its own issues, and issues an earlier run left, open or closed, never affect the next.

Cleanup is yours. Each run leaves four open issues, one with an archived card. Close or delete them and remove their cards when you are done.

---

## See also

- [`emery roadmap`](../reference/cli/roadmap.md) — options, output, and every refusal.
- [Configuration](../reference/config.md#the-roadmap-table) — the `[roadmap]` table.
- [Security, sandboxing, and gates](../explanation/security-and-sandbox.md) — where credentials live.
