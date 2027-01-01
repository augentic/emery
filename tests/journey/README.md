# Reading an order-export journey run

Use the [command and prerequisites in the fixture](../../design/order-export/README.md#run-the-acceptance-journeys). The checked-in data here drives test doubles; it is not a second implementation of `change` or `build`. `order_export` is described first, then [`stored_change_journey`](#the-stored-change-journey) and [`milestone_journey`](#the-milestone-journey).

| Phase | What must be observable |
| --- | --- |
| Baseline | The seed's own tests pass. Over HTTP, the same owner can export CSV and JSON, JSON has no count, and denied requests disclose nothing and never read orders. |
| A1–A2: open and review | `change --config .scratch/changes/first.toml` opens change 1 and sends the intent text and design-note path to their configured adapters. The target is inherited from the project. The default summary names the seed and reads `6 changes: retire REQ-001, change REQ-002, change ADR-001, add CON-NEW-1, add CON-NEW-2, add CON-NEW-3`, the three additions the design note's recorded examples. `show change 1` lists exactly those operations against the seed and prints the proposal ID the builds name: the old CSV requirement and its successful download, the JSON behaviour before and after (counts of two and zero), `ADR-001` before and after (integer `orderCount`), and the three examples byte for byte, with `REQ-002` and `REQ-003` affected. The permission requirement appears in no operation and stands verbatim in the complete proposed specification, equal to `proposed/`. No ref moves. |
| A3: build and inspect | A new result ref points at a child of the seed. The diff changes exactly the handler, its tests and the three documents the change touches, `spec.json`, `design.json` and `contracts.json`. Compare them to the oracle by stable ID. Run the committed tests **and** probe the committed handler: CSV is gone, JSON counts visible orders (including zero), and denial still holds. |
| C1: amend again | With the operator still at the seed, `change -d intent="…"` opens change 2 from the project's configured intent source and renames `orderCount` to `exportedCount` under the same `ADR-001` and revises the two count examples to match, starting from the first result. `show change 2` lists `change ADR-001`, `change CON-001` and `change CON-002`, leaves the refusal example standing, and prints its proposal ID. |
| C2: fail verification | Every build and verification of change 2, repairs included, keeps `REQ-002` and `REQ-003`, which no operation names. The controlled builder updates the tests for the rename but leaves the old field in the handler. The model's scripted reading fails `ADR-001`, and both revised examples' replays observe the old field where the renamed one is recorded; the unchanged denial example's replay observes as recorded. The build fails. The repair dispatch the adapter logged was handed exactly those three checks, the ones the refusal's last verdict reports failed. The result ref and its reflog are unchanged, and `show design` still shows the first decision. |
| C2b: denial left open | On the same approval, the controlled builder writes [the renamed count](build/exports-denial-open.mjs) but answers a caller with no permission. Every ordinary reading passes and both count replays observe as recorded. The replay of the denial example, `CON-003` on the kept `REQ-003`, observes 200 where 403 is recorded, and is the sole reason for refusal; it is marked `code`. The repair is handed it, and no ref moves. The HTTP probe of the named candidate shows the counts right and the denied caller answered 200, their orders looked up. |
| C3: retry | The same `build --change 2 --proposal <id>`, with no fresh review, writes the corrected handler, whose replays observe the renamed field as recorded. The same ref advances exactly once to a child of the first result. `spec.json` is byte-identical; only the wire name changes, in the ADR and the two count examples. Repeat the Git, test and HTTP checks against the new commit. |
| C6: completed rerun | A final build of the completed change 2 at its proposal reports `already published` with the C3 commit, which Git proves: it neither dispatches work nor updates any ref. Every command leaves the local checkout and scratch origin unchanged. |

Every `order_export` build is verified by the SDK-backed test target (`crates/test-programs/programs/adapter/sdk_target.rs`) under the shipped toolchain host (`emery_toolchain_host::WasiToolchain`). For each recorded example the approved assignment requires replayed, it runs [`replay.mjs`](replay.mjs) with Node in the copy the verification is lent, inside the kernel sandbox: each build of either change replays all three examples, since its assignment keeps every requirement the change leaves untouched, and an unchanged example is replayed through its kept requirement. The harness travels in the command's arguments (`node --input-type=module --eval <embedded replay.mjs> <stimulus>`, as each replay's check names it), never written into the candidate, and is passed the example's state and request alone, never what must follow. The harness serves the candidate's handler on loopback and prints the response; the SDK compares it with the example and marks the replay `code`. The ordinary checks go to the SDK's model turn. Its answers are scripted, and the verdict marks them `model`. Refused builds run with `--format json`. The refusal's `detail` carries the last verdict's checks, with each one's provenance, and its failed indices; it does not carry the repair's handoff. That handoff is read back from the adapter's dispatch log, the failures the repair dispatch was handed, and compared with the checks the refusal reports failed: the repair writes the same files, so both verdicts fail alike.

Only the **current** handler, tests and specification seed the target. Change inputs go into its ignored `.scratch/changes/`; adapter dispatch logs live under `.emery/script/`. The throwaway Git repository, adapter store and remote are separate from the developer's. Results are read by commit, not by switching the checkout. The controlled builder can write code and tests, never `spec/`.

## The first amendment

Start with **no result ref**. The existing specification is a valid base for a change (#419); first-use verification must judge the entire proposed specification against the candidate, including the untouched permission requirement. Do not seed a branch to simulate adoption.

A1 and A2 assert #421's change list. Three builds run before A3's publication:

- **A3a: CSV left live.** The controlled builder writes `build/exports-csv-live.mjs`, which adds the count but keeps the CSV route. Its three replays observe as recorded, and the model's scripted reading fails CSV retirement (`REQ-001`) alone; the journey checks that this is the only reason for refusal. The HTTP probe of the named candidate shows CSV still answering while JSON counts and denial hold. No ref moves.
- **A3b: wrong count.** The controlled builder writes `build/exports-wrong-count.mjs`, which reports at most one order. Its committed tests, which see one order, pass. The replay of `CON-001` on `REQ-002` observes both orders under a count of 1 where the example records 2, and is the sole reason for refusal. The zero-count and denial replays observe as recorded. Every replay is marked `code` and names the embedded harness command; every ordinary check is the model's scripted reading, marked `model`, and passes. The logged repair dispatch was handed the failed replay, and the repair's verdict, which the refusal reports, fails it again. Separately, the HTTP probe of the named candidate shows the owner's two orders counted as one. No ref moves.
- **A3: the corrected candidate.** The positive control: the same verification, its three replays observed as recorded, passes nine checks. The receipt must name the published result. The journey checks its diff from the seed, the documents against the oracle, the committed tests, and the HTTP probe.

Each candidate and its outcomes are printed. C1 starts from A3's published result, which completed change 1; C6 must report the change C3 completed without another dispatch or branch move.

The journey runs in `make test` and the required `ci / Test` check. Repeating both amendments with the real first-party adapter is augentic/emery-adapters#253.

## The stored-change journey

`stored_change_journey` drives two targets, each in its own disposable repository with its own local change store. Changes are opened from inline sources (`-d intent=…`, `-d acme:design-note@0.1.0=…`) over the project's `emery.toml`. Every build is held to the dispatches it makes: a build and its verification per attempt, and none for a refusal or a recovery.

### Order export with a response contract (`S`)

The seed is `current/` with one inline contract, `CON-003`, defining the JSON response for `REQ-002`.

| Phase | What must be observable |
| --- | --- |
| S1–S3: two changes | Change 1 withdraws CSV and change 2 sorts the response by revising `CON-003`, both opened at the seed. Each review prints its proposal ID. |
| S4–S5: refine and review | Refining change 1 adds the JSON counts and the counted `CON-003`. Its review lists `retire REQ-001`, `change REQ-002` (adding `SCN-002` and `SCN-003`) and `change CON-003` with its content diff. `REQ-003` and `ADR-001` stand as the seed holds them. Change 2's proposal is unchanged. |
| S6: earlier approval | Building change 1 at the proposal approved before the refinement is `proposal-stale`, naming the new ID, with no dispatch and no ref moved. |
| S7: interrupted completion | The build at the fresh approval publishes, but its completion is interrupted (exit 3, naming the published commit). The commit holds the reviewed `spec.json` byte for byte, the seed's `design.json`, and the counted contract; its tests pass and the HTTP probe holds. Change 1 is still open. |
| S8: competing edit | Change 2's original `CON-003` no longer matches. Its old approval, review and ordinary refinement each fail with `proposal-unresolved`. The hint names `--reconcile`. |
| S9: reconcile | Change 2 restates the sort over the delivered contract with `--reconcile`. Its review diffs `CON-003` from the counted definition. The old approval is `proposal-stale` with no dispatch or ref move. A fresh approval builds and publishes a child of the first delivery. |
| S10–S11: recover | Change 1's original build command reports `already published` with the first commit, dispatches nothing and moves no ref. Change 1 is completed by that commit, change 2 stays completed, and no change is left open. |

Separately, `abandoned_after_delivery` delivers the refined change 1 without interruption. Reading and abandoning change 2 leaves the delivery, specification, refs and checkout untouched.

### A delivery tariff (`T`)

The seed is [`delivery/`](delivery/): quotation, charge and refund requirements, an integer-charges decision, and `CON-001`, a tariff charging 500 minor units for a 2 kg zone A parcel, applying to all three requirements.

| Phase | What must be observable |
| --- | --- |
| T1–T2: one row | Raising the zone A row to 525 is `change CON-001` alone. The review shows the one-row content diff and lists the three requirements as affected; `spec.json` and `design.json` are the seed's. |
| T3: missing evidence | The build writes [refunds that keep the old row](build/delivery-refund-stale.mjs) with tests that never check refunds. Its verdict and its repair's both leave out the refund scenario's check against `CON-001`. The run is `verify-failed`, naming only that scenario, the repair is handed that one missing check, and nothing publishes. The refused candidate's own tests pass, yet it refunds 500. |
| T4: every consumer checked | A [correct build](build/delivery.mjs), with a check of the tariff, of each consumer scenario against it and of the decision, publishes. Only the code, its tests and `contracts.json` change. The committed code [quotes, charges and refunds 525](tariff-probe.mjs), and the change is completed by that commit. |

## The milestone journey

`milestone_journey` seeds the order-export project from `current/`, with a project file under `.scratch/` whose `[plan]` table sets a budget of one requirement a milestone. A change too large to build at once is saved straight into the local store, as a mined change is: the JSON export's count (`count.export-json`), the latest order (`latest.export`) and the total (`total.export`), a count definition naming the first and the third, and a recorded example of the count. Every build is verified by the SDK-backed test target, which replays the count example over the candidate through the toolchain host and marks it `code`; a model's scripted reading answers the other checks. The handlers and tests each build writes are under [`milestones/`](milestones/).

| Phase | What must be observable |
| --- | --- |
| U: review | The larger change lists three milestones. Its proposed specification, without IDs, is the oracle for the last phase. |
| M1: the count | `--milestone` opens change 2, authored at the seed; run again, it opens nothing and names change 2. The build keeps the seed's requirements and decision, judges the count against the definition it adds, replays the example, and publishes. Its committed tests pass. |
| M2: carry and the latest order | A `--milestone` run whose save of change 1 is interrupted exits 3, leaves change 1 at its version and opens nothing. The same command then carries change 1 forward past change 2 and opens change 3, authored at the first result. Neither change names a placeholder change 2 delivered. Building change 3 at change 2's proposal is `proposal-stale`, with no dispatch. A candidate that drops the count fails the replay of the count example, kept, though its own tests pass; its repair fails the same way and no ref moves. The candidate that keeps the count publishes, its verdict judging every earlier requirement whole and replaying the example. |
| M3: the larger change | `--milestone` carries change 1 past change 3 and opens nothing (`milestone-last`). Change 1 holds the total and the count definition as Git holds it, widened to name the total. Its build judges every kept requirement scenario by scenario, the count against the definition, and the decision; it replays the example, publishes and completes change 1. The result branch holds the undivided change's specification, compared without IDs. |
