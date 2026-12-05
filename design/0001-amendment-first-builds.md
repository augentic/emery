# RFC 0001: Change the code and its specification together

**Status: proposal, not the released CLI.** At any target commit, two companion documents describe the code beside them: **`spec/spec.json` for behaviour** and **`spec/design.json` for technical commitments and their architecture decision records (ADRs)**. To amend the target, `specify` proposes the next version of both documents; it does not replace either current file. A successful `build` makes the new code, tests and both documents current together.

## The operator's two commands

From a configured project, a one-sentence change needs no change file:

```sh
emery specify --intent "Retire CSV order export. Keep JSON export and its authorization."
emery build
```

Discover the **target** from the project even when the operator supplies inline intent. Take **sources** from this invocation: `--intent` supplies one intent source; `--config change.toml` can select several sources and inherits the project target if it omits one. Do not silently replay the project's bootstrap sources. To use those sources again, select their configuration explicitly. Inline intent goes through the same pinned source-adapter and authority rules as a file, not a privileged path around synthesis.

`specify` prints the target, base commit and short diff by default; it says whether anything is ready to build. `show amendment` expands that same diff, not an approval gate. For a richer example, the [order-export fixture](order-export/README.md) adds a count to JSON as well as retiring CSV. A design note names the integer field `orderCount`. The summary is **retire `REQ-001`, change `REQ-002`, revise `ADR-001`**; permission (`REQ-003`) stands. No target files have changed yet.

Each configured target has **one stable local result ref** (for example `emery/orders`), not a ref per proposal. `specify`, `show spec`, `show design` and `build` resolve it the same way. Once established, its tip is current. A checkout at that tip or behind it needs no action. If the checkout has commits the result lacks, name both refs and commits and refuse a modifying run. Neither command switches the checkout, merges into the operator's branch or pushes.

**Adopting work committed outside Emery.** If the checkout is ahead, the operator can select its tip for adoption. If the histories have diverged, the operator first integrates them on their own branch and selects the resulting commit. In either case, review any changes to the document pair against the last result, then verify the code against the accepted obligations in a clean copy of that exact commit, without repairing it. Ancestry alone is not evidence. Only after verification passes may the operator fast-forward the local result ref to that commit, conditional on the ref still naming the inspected result. If verification fails or the ref has moved, do not adopt. After adoption, run `specify` again; a proposal pinned to the old base is stale.

```mermaid
flowchart TD
    Inputs["New source inputs"] --> Specify["specify"]
    Base["Target commit: code, spec.json and design.json"] --> Specify
    Specify --> Proposal["Staged: proposed spec.json and design.json"]
    Proposal --> Diff["Compare both pairs by stable ID"]
    Base --> Diff
    Diff --> Review["Optional: show amendment"]
    Diff --> Build["build: implement the same changes"]
    Build --> Candidate["Private candidate commit: code, tests and proposed pair"]
    Candidate --> Verify["Verify this exact commit without editing it"]
    Verify -->|Pass| Result["Advance the local result ref to the verified commit"]
    Verify -->|Fail| Stop["Keep the baseline unchanged"]
```

## What has a home

| Information | Its one home |
| --- | --- |
| Behaviour a caller can rely on | `spec/spec.json`: stable requirement ID and subject, statement, observable scenarios, and a trigger when known. “Two visible orders produce a count of two” belongs here. |
| A design choice the implementation must respect | `spec/design.json`: keep decisions together in `decisions`, each with a stable ADR ID, title, context, decision and applicable requirement IDs (possibly none for a cross-cutting decision). “Return an integer `orderCount` alongside `orders`” belongs here, not in the behavioural scenario. The example proposes grammar 11 for both documents. |
| What changed and why | Staging holds the proposed document pair and binds it to a target and exact base commit. Derive the change by comparing the pairs; retain source references needed to explain it. After success Git has the change to both documents and the code. **Baseline** means the current pair at the proposal's base commit, not another archive or manifest. |
| How the system happens to work | The code and tests. A surveyed type, UI control or call site may help locate work. It is not a decision merely because an adapter observed it. Do not persist a second description of the code as desired architecture. |

**Binding source facts.** If changing a source fact would change whether the result meets an accepted requirement or decision, put the fact in that record, directly or by an immutable reference. For example, if delivery zones must match a published postcode table, name the exact table (such as a repository commit and path); the old service's storage layout is not binding. The reviewer, builder and verifier must be able to inspect the same data. A citation kept in staging can explain a choice but cannot impose an obligation absent from the pair. If required data is unavailable under existing grants, report the gap rather than guessing or widening access.

An ADR needs an actual choice supported by a source. Don't invent alternatives or rationale to fill a template. With no decisions, the companion `design.json` has an empty `decisions` array. Amend an existing decision under its ID; retire one that no longer applies. Its history remains in Git. Validate IDs and links in the resulting pair; retiring a requirement must not leave an ADR silently pointing at a missing ID. If a decision still governs other behaviour, preserve it rather than deleting it with the requirement.

## One proposal, two readers

1. **Resolve the target first.** Read the code and `spec/` at the same commit. On first use, pin the selected starting commit and the expectation that the result ref is absent. Use a verified existing pair there or bootstrap with additions for a confirmed new target. A missing target, unreadable or partial pair, unknown grammar or unmanaged code is **not** permission to initialize over it. An existing pair becomes the result only once the complete pair passes verification at that exact commit: on first use that is the first build's verification, and for an ahead checkout the operator's before the conditional fast-forward.
2. **Edit records, not whole documents.** Reconcile new claims against that base using existing source authority and stable IDs. Apply only grounded edits in memory; carry untouched requirements and decisions through verbatim. Ordinary source omission is not withdrawal. Accept explicit retirement or the existing omission rule for a behaviour source explicitly declaring whole scope, limited to the subject areas it covers. Report unmatched withdrawals, conflicts and unknowns rather than guessing. Never stage a conflicting operation.
3. **Stage complete snapshots, not the edits.** Validate the resulting pair and stage it outside the target, bound to the target, base and proposal identity. Either file may be identical to its baseline companion. There is no copied baseline, stored edit log, `amendment.json` or build plan. Once a new `specify` starts for an identified target, its older pending proposal is no longer eligible for a bare `build`. Failure, interruption or a no-op leaves nothing newly buildable; say so. Serialize replacement per target or use a conditional slot update so an older invocation cannot overwrite a newer one. Do not disturb other targets or silently change work already pinned by a running build.
4. **Derive one diff for review and build.** Compare requirements and decisions by stable ID: only in the proposal → add; changed content → change; only in the baseline → retire. The reviewer and builder get the same operations, with old and new values where applicable. The **diff is the assignment**; the **complete proposed pair is available read-only as reference**. A builder can consult an unchanged permission rule without an engine-maintained dependency graph or an instruction to rebuild it. Do not send a second rendered copy.

For order export, both readers can see the old CSV route from `REQ-001`; neither has to infer its retirement from absence. The new `REQ-002` specifies the count; `ADR-001` fixes its representation. `REQ-003` is the existing permission rule to protect. An old `OrderExport` declaration without `orderCount` is code to change, **not** a competing design contract to forward unchanged.

## Build and failure semantics

**Planning belongs to `build`.** `specify` produces the proposed `spec.json` and `design.json`: they say what must change. After checking the base, `build` can use the diff and the existing code to decide how to implement and verify it. V1 requires no `plan.json`; a small change can go straight to the target adapter. If a later builder needs to save a plan for coordination or retry, it belongs in temporary build state tied to the exact proposal and base commit. It is not part of either document pair, committed beside the code, or separately approved.

1. **Select once.** Pin the proposal by content and base commit. Refuse a stale or wrong-target proposal before writes. Check adapter compatibility and supported limits before dispatch; never truncate or fall back to a full build. Work in isolation at the base. Only the engine writes `spec/`; keep adapter isolation and the secret gate.
2. **Assemble the candidate before verification.** V1 has one implementation task. Update code and tests, including assertions superseded by the proposal. The engine writes the exact proposed documents beside that code, checks reserved paths and secrets, and makes a *private candidate commit* recording the proposal ID. This does not move the result ref.
3. **Verify that exact commit without repairing it.** The verifier gets the same obligations and a clean copy of the candidate. It may run tests and create disposable build output, but cannot edit the candidate, its tests or the documents being judged. A needed repair is implementation work: create a new candidate and verify again. Never publish a different tree on the strength of an earlier verdict. For a strictly editorial correction, prove the code and tests are unchanged; if impact is unclear, run behavioural checks.
4. **Advance once, conditionally.** On success point the result ref at the **already verified commit** using an atomic expected-old-ref check (matching base, or expected absence on first use). No second commit and no check-then-unconditional-write fallback. Failure or a competing publication leaves the current result untouched by this build. If interrupted after publication but before staging cleanup, recognize the proposal ID in the result instead of publishing again.
5. **Hand the result back.** Print the target repository, result ref, base and result commits, verification outcomes and a runnable inspection command using the actual location and commits (e.g. `git -C <repo> diff <base> <result>`). Say the checkout did not move. The next amendment starts at that result without a manual checkout or label move. After failure name the unchanged result and whether retry or refresh is required. Retry the same eligible proposal from a clean base; never switch to or clear a newer proposal during retry or cleanup. Completed or absent proposals dispatch no implementation task.

**What counts as verification?** For the exact candidate commit, the verifier names the checks required by the obligations, which checks actually ran, and their observed outcomes. Derive the verdict from those outcomes: a failed, skipped or missing required check precludes a pass. A model may explain a result; its claim that a check passed is not evidence that it ran. A check can identify a scenario within its requirement in this proposal; no permanent scenario ID is needed.

Run the fixture's baseline checks before the change: CSV must work and JSON must have no count. Replace those assertions and probe the candidate: the same authorized caller must get JSON with the correct count (including zero) but no CSV from the old route; a denied caller must get no orders. A green compile, a “covered” report, or denying *both* exports is not a pass. A check that fails on the base and passes on the candidate is useful evidence of changed behaviour, not a universal rule: the permission check should pass on both. Removing the last requirement and changing only a wire-format ADR are still verifiable work.

## What we cut

| Cut from the new path | What replaces it |
| --- | --- |
| General design survey, one file per ADR, `plan.json` in the specification, part ownership and dependencies | Keep **`design.json` itself** as the spec's companion. Put behavioural obligations in the spec, binding design choices in the design, implementation observations in neither. `specify` generates no plan for either bootstrap or amendment. |
| Baseline/applied directory copies, source-claim dumps, CLI receipts as project files | Read the base from Git. Extract evidence during synthesis. CLI output remains output, not a build input. |
| A separately stored review diff, implementation diff and Markdown copy in each slice | One proposed pair; derive operations from the same comparison for both consumers. No per-slice artifact or exported schedule. |
| `emery amend`, `emery apply`, `--apply`, and `--fresh` as a way to replace an existing target | `specify` proposes; `build` implements. No aliases, independent approval state, or destructive fallback. Start a new lineage with a new target. |
| Plan/schedule views and knobs on the new path | No `show plan`, `show schedule`, slice budget or parallelism controls for this workflow. Keep current-spec/decision inspection and optional amendment review. If large changes later justify batching, measure that need; it must not change the baseline format. |

This trades resumable partial waves and support for arbitrarily large single builds for a smaller contract. It does **not** trade away explicit withdrawals, verification or recovery. Keeping today's scheduler behind a simpler CLI would still require Emery to invent ownership and a plan for every small change. Handing the adapter raw intent instead would be smaller still, but could lose the exact behaviour the operator reviewed.

## Rollout and evidence

Today's [revision reader](../crates/engine/src/revision.rs) expects spec/design/plan, and today's [target slice](../wit/emery.wit) contains surviving requirements rather than retirements. This RFC changes both contracts. Do not reinterpret a grammar-10 directory as grammar 11, discard old design constraints on import, or assume an earlier `apply` proves the matching code was built. For v1 refuse ambiguous legacy state, naming what must be verified; adopt only from a verified code/spec pair with a reviewed mapping of operative constraints to specs or ADRs. Decline conversion when that cannot be established. No automatic history reconstruction or second implementation-baseline pointer. The one evidence that a pair is adopted is the complete pair passing verification at that exact commit; earlier `apply`s, coverage trailers and green compiles never count.

Start with the operator's loop, not a schema in isolation. Seed a real disposable Git repo from the [before-build fixture](order-export/README.md); the proposed pair is an **oracle**, not input to `build`. Run the multi-source amendment, inspect the result, then use inline intent to rename the JSON count field under the same ADR. Force a failed verification on that second change, inspect the still-current first result, retry, and prove the second result descends from the first. No manual ref moves. Keep this journey executable as each part of the engine is replaced.

Implementation order under [Goal #417](https://github.com/augentic/emery/issues/417). The order is the recommended pickup sequence; GitHub blockers identify hard prerequisites.

| Order | Issue | Evidence to hand to the next implementer |
| --- | --- | --- |
| 1 | [#427 — executable two-amendment journey](https://github.com/augentic/emery/issues/427) | A reproducible baseline, real Git and HTTP assertions, and the first unmet expectation against today's CLI. Not a simulated green build. |
| 2 | [#426 — the two-document grammar](https://github.com/augentic/emery/issues/426) | Round-trip both example pairs and validate IDs and links, including an empty `decisions` array. No plan or separate ADR files. |
| 3 | [#418 — legacy adoption policy](https://github.com/augentic/emery/issues/418) | Fixtures distinguish trustworthy, new and unsafe targets; provide a non-destructive recovery path. |
| 4 | [#419 — resolve one current target](https://github.com/augentic/emery/issues/419) | All readers agree on one ref and commit without a cache. Distinguish an unchanged checkout from competing history. |
| 5 | [#420 — reconcile and stage the pair](https://github.com/augentic/emery/issues/420) | Untouched records are identical. Conflicts and gaps refuse the run; the validated pair is staged whole per target. |
| 6 | [#454 — supersede older proposals](https://github.com/augentic/emery/issues/454) | A failed or no-op replacement leaves no older change eligible for a bare build; an older run never overwrites a newer one, across processes. |
| 7 | [#455 — bind source facts](https://github.com/augentic/emery/issues/455) | A record that depends on source data states it or names it immutably; review, build and verify see the same data. |
| 8 | [#421 — derive the review and build assignment](https://github.com/augentic/emery/issues/421) | One stable-ID diff, including retire-only and ADR-only changes; the complete pair is reference, not duplicate assignments. |
| 9 | [#422 — engine, WIT and SDK contract](https://github.com/augentic/emery/issues/422) | Build and non-repairing verification accept the same obligations. Refuse incompatible or oversized tasks. |
| 10 | [Adapters #225 — implement the contract](https://github.com/augentic/emery-adapters/issues/225) | A first-party target removes the old registration without deleting shared code; broken candidates fail rather than being repaired by verify. |
| 11 | [#423 — assemble, verify and retry](https://github.com/augentic/emery/issues/423) | Verify code, tests and the proposed pair at the same candidate commit; any repair invalidates its verdict. |
| 12 | [#424 — publish and identify the result](https://github.com/augentic/emery/issues/424) | Conditionally advance to the verified commit once. Locate the result, survive interruption and never clobber a competing publication. |
| 13 | [#425 — cut over the CLI and gate the release](https://github.com/augentic/emery/issues/425) | The journey passes end to end, including bootstrap, with a first-party adapter eval. Help, docs and plugin teach the same two commands. |
