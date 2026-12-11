# `emery roadmap`

This page is the CLI reference for `emery roadmap`, which publishes the work breakdown of the proposal staged for a target as GitHub issues on a Projects v2 board, drafting or refining the breakdown on the way. It is for operators reviewing a proposal's work on GitHub and for scripts driving that review.

> [!WARNING]
> **Run one writer per target.** `emery roadmap` and `emery specify` for the same target must not overlap, from this workspace, another process, or another workspace. Emery rechecks the staged proposal before each item and stops on a change it sees, but it does not make concurrent use safe.

> [!WARNING]
> **Issues in a public repository are public**, whatever the board's visibility. The confirmation step says so before the first write.

## Contents

- [Synopsis](#synopsis)
- [Description](#description)
  - [Confirming the destination](#confirming-the-destination)
  - [Drafting, refining, and resuming](#drafting-refining-and-resuming)
  - [What Emery writes on GitHub](#what-emery-writes-on-github)
  - [Replacement candidates](#replacement-candidates)
- [Options](#options)
- [Credential](#credential)
- [Text output](#text-output)
- [JSON output](#json-output)
- [Errors and recovery](#errors-and-recovery)
- [See also](#see-also)

---

## Synopsis

```bash
emery roadmap                                        # draft the first breakdown, or publish the saved one again
emery roadmap --confirm-destination <confirmation>   # authorize the destination, then continue
emery roadmap --feedback "Combine the export issues"  # refine the saved breakdown and update its issues
emery roadmap --carry <confirmation>                 # confirm carrying an issue across a replacement candidate
emery roadmap --config changes.toml                  # name the target and destination in another file
```

---

## Description

`emery roadmap` reads the target from the `[target]` table and the GitHub destination from the [`[roadmap]` table](../config.md#the-roadmap-table) of `--config [<path>]`, or the project-root `emery.toml`. A change file lacking either table inherits the project's. The target is selected as for [`emery show amendment`](show.md), and only the proposal [`emery specify`](specify.md) staged for it is eligible: with none, the command fails with `nothing-staged` before GitHub is asked anything.

Every call is the same one operation, in order:

1. Pin the proposal staged for the target.
2. Require the destination to stand confirmed, or confirm it with `--confirm-destination`.
3. Draft, refine, or resume the breakdown.
4. Confirm each `--carry`.
5. Trace the issues the breakdown affects, then publish it.

Nothing here builds, approves a specification, or moves a branch. GitHub is a destination for review, never a source of specification or breakdown changes.

### Confirming the destination

Before any model turn, storage write, or GitHub write, the destination must stand confirmed. The first call for a lineage, and any call after the repository, the board, or either one's visibility changed, is refused with `destination-unconfirmed`. The message names the repository and the board, the visibility of each, whether the issues are public, and a 64-digit confirmation. Check them, then re-run with `--confirm-destination <confirmation>`.

The confirmation authorizes where Emery writes and who can see it. It is not approval of the breakdown's content, and later calls do not ask again while the destination stands as confirmed. A confirmation of the destination as it stood earlier is refused with the confirmation of the destination as it stands now.

A lineage that has published keeps its repository and board. Pointing `[roadmap]` at another one, or at one GitHub now resolves to another node, is refused with `conflict` before anything is confirmed, drafted, or written. Restore the table, or name a new `lineage` for the new destination.

### Drafting, refining, and resuming

| Saved breakdown for the lineage | `--feedback` | What the call does |
| --- | --- | --- |
| None | Absent | Asks the model to group the proposal's changes into work items, saves that breakdown, and publishes it. |
| None | Given | Refused (`bad_request`): there is nothing to refine yet. |
| Saved | Given | Asks the model to revise the saved breakdown from the feedback, keeping the ID of every item that survives, and publishes it. A question in place of a revision is printed (exit `0`) and nothing is saved or published. |
| Saved | Absent | Publishes the saved breakdown again with no model turn. This resumes a stopped run; once every issue reads as the breakdown renders it, it writes nothing. |

Feedback regroups and rewords work; it never changes an obligation. Feedback that would change a requirement or decision comes back as a question that points at `emery specify`.

After a new `emery specify` run, the saved breakdown was drafted for an earlier proposal. A call without feedback is then refused with `proposal-stale`. Pass `--feedback` to carry the breakdown's items to the new proposal; Emery never silently drafts a new breakdown over issues it already published.

### What Emery writes on GitHub

- Each item that stands as work gets one issue in the `[roadmap] repository`, put on the board. Its body holds the outcome, the conditions that show it done, the records it adds, changes, withdraws, or preserves, and a hidden marker.
- A surviving item's issue has its title and body updated in place. Comments, labels, fields, state, and cards are never touched.
- An issue whose title, body, or card was changed on GitHub since Emery last applied it stops the call before any write (`issue-conflict`). Emery never overwrites or imports the edit.
- A flagged or dropped item's issue is reported and left alone. Emery never closes, archives, deletes, or reopens an issue.
- Each write is journaled before it is sent, so a call that stops partway names how far each item got, and the next call resumes without creating an issue twice.

### Replacement candidates

Two proposals over the same base can give a new record ID different content. When a published issue is carried across such a record, the call stops before any write with `issue-conflict`, naming the item, its issue, the record, and a confirmation. If the record's history supports keeping that issue, re-run with `--carry <confirmation>` for each; otherwise refine with `--feedback` so the item is flagged. A confirmation stands for later refinements of the same proposal, and passing it again, as when resuming a stopped run, changes nothing.

---

## Options

| Flag | Default | Description |
| --- | --- | --- |
| `--feedback <TEXT>` | *(none)* | Refine the saved breakdown with this feedback, in plain words. |
| `--confirm-destination <CONFIRMATION>` | *(none)* | Authorize the destination with the confirmation a `destination-unconfirmed` refusal names. |
| `--carry <CONFIRMATION>` | *(none)* | Confirm carrying an issue across a replacement candidate, with the confirmation the `issue-conflict` refusal names. Repeatable. |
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
  `ITEM-002` published (https://github.com/acme/orders-roadmap/issues/22)
  flagged, left for you to reconcile: ITEM-001
  affected issues:
    item `ITEM-001` (https://github.com/acme/orders-roadmap/issues/21) report-only: flagged (ITEM-002 now covers the CSV retirement)
    item `ITEM-002` (https://github.com/acme/orders-roadmap/issues/22) update: now names REQ-001, which item `ITEM-001` (https://github.com/acme/orders-roadmap/issues/21) named
```

The first line names the revision published and how it was reached: `drafted`, `refined`, or `resumed`. An `uncovered by any item:` line lists changes of the proposal no item names. `affected issues:` lists each published issue the revision affects, with its action and why, from the trace taken before publishing.

A question in place of a refinement prints:

```text
nothing published: the refinement asks a question, and breakdown 3f9a0c51e2d4 stands
  this changes an obligation; take it through `emery specify`: Keeping the CSV export changes REQ-001, which the proposal retires.
```

---

## JSON output

See [CLI output shapes](../cli-output-shapes.md#emery-roadmap).

---

## Errors and recovery

| Error code | Exit | Cause | Recovery |
| --- | --- | --- | --- |
| `build-target-required` | `1` | No `[target]` table in `--config` or `emery.toml`. | Add `[target]`, or pass `--config <path>` naming one. |
| `bad_request` | `1` | No `[roadmap]` table; a malformed `[roadmap]` key; `--feedback` with no breakdown saved; no `GITHUB_TOKEN`; or GitHub refused the credential or a request. | Do what the message and hint name. |
| `nothing-staged` | `2` | No proposal is staged for the target. | Run `emery specify`. |
| `proposal-stale` | `1` | The saved breakdown was drafted for an earlier proposal, or the proposal changed while the call ran. | Re-run with `--feedback` to carry the breakdown over. |
| `destination-unconfirmed` | `1` | The destination is not confirmed, or changed since it was. | Check the message, then re-run with `--confirm-destination <confirmation>`. |
| `issue-conflict` | `5` | An issue to update was edited on GitHub, or an issue waits for a carry across a replacement candidate. Nothing was written. | Restore the issue as Emery last applied it, refine so the item is flagged, or pass `--carry <confirmation>`. |
| `publish-uncertain` | `5` | A create may have landed and no single issue carries its marker, or its card is archived. | Look in the repository, closed issues included, then run the command again. Never delete Emery's state to retry. |
| `conflict` | `5` | The lineage published to another repository or board than `[roadmap]` names; or another run changed the lineage's breakdown, publishing state, or confirmations meanwhile. | Restore `[roadmap]` or name a new `lineage`; otherwise run the command again once the other run finishes. |
| `projection-missing` | `5` | This workspace holds no publishing state for the lineage, yet issues carry its markers. | Publish from the workspace that holds the state, or restore it here. |
| `secret-detected` | `1` | An issue's title or body carries a credential. Nothing is sent. | Remove the credential from the sources, re-run `emery specify`, then this command. |
| `bad_gateway` | `4` | GitHub or the model failed upstream. A stopped publication names how far each item got. | Run the command again; it resumes. |

---

## See also

- [Review a proposal's work on GitHub](../../how-to/review-on-github.md) — the operator walkthrough.
- [`emery specify`](specify.md) — stage the proposal this command reviews.
- [Configuration](../config.md#the-roadmap-table) — the `[roadmap]` table.
- [CLI output shapes](../cli-output-shapes.md#emery-roadmap) — the JSON envelope and recovery codes.
