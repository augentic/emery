# RFC 0001: Change the code and its specification together

**Status: implemented on `main`, not yet released.** [Where it stands](#where-it-stands) records what has been shown and what remains. At any target commit, two companion documents describe the code beside them: **`spec/spec.json` for behaviour** and **`spec/design.json` for technical commitments and their architecture decision records (ADRs)**. To amend the target, `specify` proposes the next version of both documents; it does not replace either current file. A successful `build` makes the new code, tests and both documents current together.

## The operator's two commands

From a configured project, a one-sentence change needs no change file:

```sh
emery specify -d intent="Retire CSV order export. Keep JSON export and its authorization."
emery build
```

Discover the **target** from the project even when the operator supplies inline intent. Take **sources** from this invocation: `-d intent="…"` gives this run's text to the project's configured `intent` source, by name, and runs no other; `--config change.toml` can select several sources and inherits the project target if it omits one. Do not silently replay the project's bootstrap sources. To use those sources again, select their configuration explicitly. Inline intent goes through the same pinned source-adapter and authority rules as a file, not a privileged path around synthesis.

`specify` prints the target, base commit and short diff by default; it says whether anything is ready to build. `show amendment` expands that same diff, not an approval gate. For a richer example, the [order-export fixture](order-export/README.md) adds a count to JSON as well as retiring CSV. A design note names the integer field `orderCount`. The summary is **retire `REQ-001`, change `REQ-002`, revise `ADR-001`**; permission (`REQ-003`) stands. No target files have changed yet.

Each configured target has **one stable local result ref** (for example `emery/orders`), not a ref per proposal. `specify`, `show spec`, `show design` and `build` resolve it the same way. Once established, its tip is current. A checkout at that tip or behind it needs no action. If the checkout has commits the result lacks, name both refs and commits and refuse a modifying run. Neither command switches the checkout, merges into the operator's branch or pushes.

**Adopting work committed outside Emery.** If the checkout is ahead, the operator can select its tip for adoption. If the histories have diverged, the operator first integrates them on their own branch and selects the resulting commit. In either case, review any changes to the document pair against the last result, then verify the code against the accepted obligations in a clean copy of that exact commit, without repairing it. Ancestry alone is not evidence. Only after verification passes may the operator fast-forward the local result ref to that commit, conditional on the ref still naming the inspected result. If verification fails or the ref has moved, do not adopt. After adoption, run `specify` again; a proposal pinned to the old base is stale.

Emery runs none of the adoption itself. It refuses a checkout that is ahead (`checkout-ahead`) or has diverged (`checkout-diverged`), names both commits, and hints the review, the verification and the conditional `git update-ref`. It has no run that only verifies a commit, so the operator verifies by hand. A command that runs this verification, `emery adopt <commit>`, is decided and not built.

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

1. **Resolve the target first.** Read the code and `spec/` at the same commit. On first use, pin the selected base and the expectation that the result ref is absent. Propose against a valid existing pair, or bootstrap with additions for a confirmed new target. An unreadable or partial pair, unknown grammar or unmanaged code is **not** permission to initialize over it. First-use adoption requires the first build to verify the complete proposed pair against its candidate; adopting an ahead checkout requires the same evidence at the selected commit before the conditional fast-forward.
2. **Edit records, not whole documents.** Rank this run's sources and reconcile their claims against stable IDs in the base. Apply only grounded edits in memory; carry untouched requirements and decisions through verbatim. Ordinary omission is not withdrawal. A behaviour source configured with whole scope is exhaustive only under the subject stems its requirement claims mention. Unmatched withdrawals, unresolved conflicts and missing required information refuse the whole proposal. Report the competing statements, sources and ranks or the missing evidence; do not stage a partial pair or put `status` in an obligation.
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

**One breaking cutover.** Emery has no installed users to migrate. Replace the commands, staged format and target adapter contract as each part lands; the issues are units of work, not intermediate releases. Keep no dual reader, legacy staging slot, temporary review format or compatibility flags. Refuse a grammar-10 or ambiguous target without modifying it. The [resolver (#419)](https://github.com/augentic/emery/issues/419) distinguishes a new target from an existing grammar-11 pair. On first use, only verification of the **complete** pair against the exact candidate counts as evidence for adoption, not a previous seal, coverage report or green compile.

### First experiment: does the reviewed amendment determine the verified code?

Use the [order-export journey](order-export/README.md) on a disposable Git repository with one writer. The fixture's proposed pair is an oracle, never builder input.

1. [Stage the pair (#420)](https://github.com/augentic/emery/issues/420) and [derive the change list (#421)](https://github.com/augentic/emery/issues/421). Review retires CSV, changes JSON and its ADR, and leaves the permission requirement verbatim. Test sequential supersession now: after target resolution, a failed, interrupted or no-op Tuesday run leaves no Monday proposal eligible.
2. [Dispatch that same change list (#422)](https://github.com/augentic/emery/issues/422) and [verify the exact private commit (#423)](https://github.com/augentic/emery/issues/423). On a clean copy, probe the old CSV route, JSON counts (including zero) and denial without disclosure. Deliberately leave CSV live in a candidate: verification must reject it even if the rest passes. Record the commit and observed outcomes for both that candidate and the correct one.
3. Repeat the experiment with [a first-party adapter (adapters #225)](https://github.com/augentic/emery-adapters/issues/225), real Git and HTTP. Scripted turns establish contract agreement; they do not establish that a real adapter can implement and check the amendment.

This milestone ends at verification. The result ref and checkout have not moved. Inspect the private commit in the test or evaluation; do not add a CLI mode, return it as a published result, or make the full journey pass by moving a ref by hand.

### Second experiment: can all three readers use the same source data?

Use [the postcode-to-zone table (#455)](https://github.com/augentic/emery/issues/455) to check that review, build and verify inspect identical data even after the source branch moves. Settle the reference spelling and inline-size limit against that fixture, not as prerequisites for order export. From the first experiment onward, required data that cannot be supplied exactly under existing grants is a gap: refuse the proposal, never paraphrase the data or widen access.

The [postcode experiment](../tests/runtime/zones/README.md) demonstrates two routes under existing grants: inline text, and a whole repository file already present at the same path in the target base. For the latter, all three readers use the reviewed digest rather than trusting the candidate's own table. The 16 KiB inline cap is a policy choice exercised at its boundary, not a measured model limit. One gap remains: the version-control capability reads a commit only through a checkout, so Emery refuses repository files whose attributes convert them, and cannot see conversions in the host's own Git configuration.

### Publication and concurrent use

The single-writer experiment makes no claim about two CLI processes. Keep these guarantees as separate work before shipping a publishing build:

- [Staging races (#454)](https://github.com/augentic/emery/issues/454): with [the filesystem fix](https://github.com/augentic/omnia-backends/issues/266), two processes cannot revive a superseded proposal, retarget a pinned build or clear a newer proposal.
- [Publication (#424)](https://github.com/augentic/emery/issues/424): use the conditional bookmark move in [Omnia](https://github.com/augentic/omnia/issues/621) and its [Git backend](https://github.com/augentic/omnia-backends/issues/267). If it is unsupported or the expected ref changed, do not publish. Even with one writer there is no unconditional fallback.
- [Full journey and release gate (#425)](https://github.com/augentic/emery/issues/425): publish the verified first amendment, propose the inline rename from that result, fail verification once, then retry. Prove the second result descends from the first, without duplicate publication or checkout moves. This is the end-to-end gate, not a prerequisite for learning from a private candidate.

## Where it stands

Checked at `main` `12eac987`. The implementation and publication path are built in the unreleased 0.39.0; adapter isolation still falls short of what this RFC asks for. The latest release, 0.37.0, predates it. The [order-export journey](../tests/journey/README.md) runs in the required `ci / Test` check.

### What has been shown

| Claim | Evidence | Limit |
| --- | --- | --- |
| The reviewed amendment determines the verified code. | The journey: both amendments, a candidate with CSV left live refused for that reason alone, a failed verification that leaves the result branch unchanged, a retry that publishes once, and a completed rerun that dispatches nothing. | Scripted adapters and model answers. |
| A real target adapter builds and verifies the first amendment. | [One live round](https://github.com/augentic/emery-adapters/blob/main/evals/cards/order-export.md) through `node`, with real Git and HTTP. The correct build was published. Four wrong builds were refused: CSV left live, both routes off, a wrong count, and a permission regression. | One run of each, under one model. |
| Review, build and verify read the same source data. | The [postcode experiment](../tests/runtime/zones/README.md). | The committed-bytes gap named under the second experiment. |
| A superseded `specify` cannot stage, and only the verified commit is published. | The conditional slot write (`proposal-superseded`) and the conditional branch move, each tested against a writer that got there first. | Staging and publication only. Other overlap is not safe, as below. |

### What has not been shown

- **First-party source adapters do not yet produce the fixture's amendment.** The live round staged four changes, not three. "Keep JSON export and its authorization" reworded `REQ-002` and `REQ-003`, so the permission rule did not stand verbatim. The design note became a new requirement, so `ADR-001` and `design.json` stood unchanged. The scripted journey meets neither fault: its evidence holds no keep claim, and scripts the note as a decision.
- **`specify` was refused under another model.** Two runs with `CURSOR_MODEL=auto` ended `proposal-unresolved`: the draft held scenarios that neither source evidences. The live round pins `composer-2.5`.
- **The second amendment, the failed verification and the retry have never run through a real adapter.**
- **Overlapping runs in one project are not safe.** Reads of what is current, of a target's history, and of each repository source check out at paths every run shares, so one run can remove another's checkout. Run one Emery command per project at a time.
- **Inline text can fail where a file succeeds.** With the example source adapter under Cursor, an inline description failed and the same sentence in a file staged. The cause is not known.
- **Adapter isolation is narrower than [step 1 of a build](#build-and-failure-semantics) asks.** Under Omnia 0.39 every adapter holds the writable project mount, `.emery/storage` and `.git` included. An adapter is trusted as the package and digest the project names.

### Next actions

- Make `specify` over the first-party source adapters stage the fixture's three changes. A passage that only says a behaviour stays leaves its record byte for byte, and a note fixing a wire format changes `ADR-001`.
- Run both amendments through a first-party target adapter with real Git and HTTP: publication, a failed verification, a retry, and a completed rerun. Run each build more than once, so the result does not rest on one model run.
- Make overlapping runs in one project safe, and find why inline text fails.
- Add `emery adopt <commit>`. Emery verifies a commit made outside it, read-only in a clean copy, and moves the result branch only on a pass. This is decided.
- Add one repair attempt inside a build. After a failed verification, a second build starts from the failed candidate's files in a fresh tree at the base, given the failed checks. This is decided, and lands before 0.39.0 because it changes the target adapter contract.
- Release 0.39.0 with first-party adapters built against its contract, then drop "not yet released" from the status line.
