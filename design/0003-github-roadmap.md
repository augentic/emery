# RFC 0003: Review an Emery work breakdown on GitHub

**Status: implemented on `main` as `emery roadmap`, not yet released. The review has not been run end to end on a real board.** [Where it stands](#where-it-stands) records what remains. After `emery specify`, the operator asks Emery to break down the staged amendment and show it on a GitHub Project. Emery drafts and publishes the breakdown in one operation. The issues are the review surface: the operator looks at the board, asks for changes in conversation, and Emery updates the projection. GitHub is a destination, not a source of specification or breakdown changes.

## The operator's workflow

1. **Specify.** `emery specify` stages the proposed pair. It does not call GitHub.
2. **Show it on the board.** The operator asks Emery to project the amendment to the configured board. Emery publishes ordinary GitHub issues and returns the board and issue links, with any uncovered changes or uncertainty called out. There is no requirement to review a terminal preview first.
3. **Refine in conversation.** Looking at the issues, the operator might say “Combine the export changes; make permission a condition of the combined item.” Emery revises the breakdown and updates the same issues where the work item still stands. It reports what it changed and what it could not write. Development issues remain open to review and revision until the work is implemented. When the board looks right, stop refining; there is no separate review-complete transition, build trigger or specification approval.

Use the same target resolution as `specify`. The first milestone is single-writer per target across both `specify` and projection: they must not overlap, including from another process or workspace. Pin the proposal ID, base and result ref for each projection turn and recheck eligibility before writing and between items. If the check detects changed staging, stop and report what was written. These checks do not prevent a concurrent `specify` from superseding a proposal while a GitHub write is in flight. Before supporting concurrent use, coordinate both operations so supersession and projection writes cannot overlap, or explicitly define what may happen to an in-flight write. [RFC 0001's staging supersession work (#454)](https://github.com/augentic/emery/issues/454) alone does not supply that coordination. A failed, no-op or superseding `specify` leaves no older proposal eligible for a new projection. A replacement is a new input, not an automatic rollback of cards already visible. When nothing is staged, do not fall back to the current pair or a legacy plan.

The [Emery Roadmap](https://github.com/orgs/augentic/projects/3/views/4) and [Omnia Roadmap](https://github.com/orgs/augentic/projects/2/views/5) show the desired outcome-and-success-criteria shape, using issues of type **Goal** and a project **Horizon**. The projection uses repository issues with stable URLs and node IDs. It does not require the Goal type or a Horizon field.

## How Emery makes the breakdown

[RFC 0001](0001-amendment-first-builds.md) removed `plan.json` from the path that writes specifications. `specify` stages the grammar 11 pair; `build` can decide how to implement the diff. This feature starts from the same typed amendment but makes a **review breakdown**, not a build assignment. No operator-maintained plan file, legacy plan reader or build change is needed.

- **Code supplies the facts.** Read the pinned pair and its base, derive additions, changes and retirements, and match previous work items to their linked records. Include the last breakdown when refining so a turn can revise individual items rather than regenerate the board.
- **An agent turn proposes the changes to the breakdown.** It groups related obligations into outcomes, proposes titles and conditions for calling them done, and names the records each item addresses or must preserve. It can suggest a split, merge or withdrawal, but does not call GitHub. Ask the operator if an instruction cannot be grounded in the pair. If feedback changes an obligation rather than how work is grouped or described, go through `specify`, then project against the new proposal.
- **Code validates and projects.** Assign IDs to new items, require valid references and explicitly name unallocated amendment changes. References may cover changed records, unchanged constraints or retirements from the base. Reject unknown references and silent omission of a published item: account for it as retained, revised or flagged for operator review. Save the validated revision before writes so retries do not take another agent turn. Only a new refinement changes that revision.

For the [order-export amendment](order-export/README.md), the first projection might show **Remove CSV export** (`REQ-001` retirement) and **Report the visible-order count in JSON** (`REQ-002`, `ADR-001`). `REQ-003` remains a permission constraint on the JSON item, not a third issue. If the operator wants one item, the next turn can update the JSON issue to cover both changes and flag the separate CSV issue as potentially redundant. Emery returns the CSV issue's link and leaves it unchanged for the operator to reconcile.

## What has a home

| Information | Its one home |
| --- | --- |
| Binding behaviour and design choices | The staged pair, then the current pair when it becomes current. The board is not evidence that a proposal has been implemented or verified. |
| Outcome, success criteria and record membership | A typed work item in Emery's stored breakdown revision. Its ID survives wording, ordering and membership changes. Never reuse an ID for a different outcome. |
| Destination and projection namespace | Explicit project configuration: organization, Projects v2 number, issue repository and a stable lineage ID for the Emery target. Do not infer them from `origin`, a checkout path or the target display name. |
| Breakdown and binding to GitHub | Separate Emery projection state, not proposal staging or `spec/`: pinned proposal, breakdown revision, project and repository node IDs, lineage and item ID, issue node ID and URL, project item ID, last applied managed content and record fingerprints, and pending write phase. |
| Board triage | GitHub owns status, Horizon, comments and other fields not declared managed below. |

The durable key is **project node ID + lineage ID + work item ID**. The issue repository is pinned in the binding; changing it is not an implicit migration. Do not key on a title, position, proposal ID or a bare `REQ-NNN`. Derive the index from record IDs to items from the new breakdown and the last applied bindings, scoped to the target lineage. Consult both so a changed or removed link reports the old issue as well as any new one. A rename or edit updates the same issue. A split or merge names any surviving and new items and flags potentially redundant issues; no fuzzy matching or adoption by title.

**Staged IDs are provisional.** Two proposals over the same base can allocate the same new record ID to different content. Record the exact proposal per successful item write. If an already projected reference was an addition and the same ID now names different content without evidence that the earlier record became current, flag it as a replacement candidate, not proof of continuity. Ask in conversation before carrying the existing binding across that ambiguity. Routine refinements against the same proposal need no such confirmation.

## What Emery writes

| Surface | First projection | Later projections |
| --- | --- | --- |
| Issue | Create a real issue with the configured type, if any. Write the title, outcome, **Done when** and **Emery references**. Show which records are changed, withdrawn or preserved. Do not copy the whole pair or source citations. | Update title and body in place. The generated body is managed; operator discussion stays in conversation, and issue comments are untouched. |
| Trace | Write a versioned hidden identity marker at creation. Record fingerprints of the full referenced records so a scenario-only change is detectable. | Compare with the last applied projection, not just the staged diff against Git. Report changed IDs even if the outcome wording is unchanged. |
| Board membership | Add the review issue to the configured project. | Leave triage fields alone. A missing or archived card is a conflict if Emery intends to update the issue, not permission to re-add it. A report-only binding does not block other updates. |

The projection request must identify or inherit a destination the operator has chosen. Before the first write, show the resolved issue repository and project with their respective visibility and obtain explicit operator authorization for that destination. Require authorization again before writing if either destination or its visibility changes. Explicitly identify a public issue repository: a private board does not hide its issues. This is a destination check, not a content preview or an approval step for each refinement. Use the existing secret gate on outgoing text. Refuse writes to an unverified or unauthorized destination; do not publish credentials, local paths or source artifacts as provenance.

## How writes recover

1. **Resolve and compare before writing.** Validate the breakdown and proposal, resolve the destination, and read existing bindings. For issues Emery intends to update, compare observed managed content with the last applied and desired content. An unexpected title, body or membership change in that write set is a conflict; make no writes if found during preflight. Exclude report-only issues from mutation preflight but keep their bindings for traceability. Changes to unowned fields are not imported or reset.
2. **Record intent before a remote write.** Start with one publishing workspace per destination and lineage. Serialize publishing in that workspace and journal the intended and prior states before each write. Refuse a refinement drafted over an older breakdown revision. On first publication, check the issue repository for existing lineage markers, including closed issues or issues not yet on the board. If found without local projection state, stop and require restoration of the saved state before writing. A marker can identify an issue, but not reconstruct the last applied content and references.
3. **Create the issue, persist its identity, then ensure membership.** Record each step's observed outcome. If a create result is lost, look in the issue repository, not just the board, for the exact identity marker. Recover only from an unambiguous match. A timeout, failed read or zero search results does not prove create did not happen. Never blindly retry create.
4. **Stop on a conflict or ambiguous failure.** Check affected remote state again before each mutation. If resuming a pending write, observed desired state completes that step; confirmed old state can be retried for idempotent updates. There is no multi-issue transaction or assumed GitHub compare-and-swap. Report successful, pending and unattempted issues by ID and URL where known. Resuming the same saved revision takes no new agent turn; a clean repeat makes no writes.

## Reconciliation is manual

A new `specify` run can change the obligations; operator scrutiny can lead to a regrouping without changing the obligations. When the operator asks to project either refinement, Emery highlights affected issues in the result with their links, the changed record IDs where applicable, and why each needs attention. A withdrawn requirement does not imply the whole issue is obsolete: other records may still justify it.

If an issue may no longer belong in the breakdown, Emery reports it and keeps its binding. It does not mark, close, archive, delete or reopen the issue. The operator decides what to do in GitHub. Emery reads remote state to detect conflicts and recover writes, not to import operator edits into the breakdown or specification. There is no force mode or adoption by title.

## How it fits

- **Engine:** load the pinned proposal, ask a typed model question for a first breakdown or refinement, validate the result, derive issue changes and trace, and manage storage and recovery. Consume typed records, not `show` output. No changes to the pair grammar, adapter contracts or build path.
- **Conversational entry point:** invoke the same projection operation for the initial request and subsequent refinements. It names the amendment, prior breakdown revision where applicable, and feedback for this turn. Return the board and issue links and use the existing error envelope for failures. The first client is the CLI, as [`emery roadmap`](#operator-entry-point-474). A later client calls the same engine operation and needs no copy of projection logic.
- **GitHub boundary:** propose a narrow host interface for issue and Projects v2 operations, available to the engine, not to adapters or the model. The native host owns authentication and requests to GitHub.com; no generic shell or network grant and no credential in the guest or `emery.toml`. Start by proving the runtime can link the interface and that the chosen host credential can read and write the configured issue repository and project with the required permissions. Read-only inspection of the two reference boards confirmed the model and fields, not write permissions or mutation behaviour.

## Rollout and evidence

1. **Prove the projection on a disposable board.** Check issue creation and project membership. Prove the runtime boundary and distinguish project permissions from repository permissions. Do not trial writes on the Emery or Omnia boards. Done: see the [native GitHub probe](#native-github-probe-466).
2. **Drive the public operation over strict scripted model, host and storage doubles.** Verify that no issue or project writes happen without destination authorization, including when a private project uses a public issue repository or either destination or its visibility changes. Cover first publication without a content preview, refinement without renewed authorization for an unchanged destination, record validation, stale and superseded proposals, changed and preserved references, and conflicts. Check that withdrawing a referenced record highlights every affected issue and never closes one, even when the item has no remaining references. Interrupt after issue creation and after adding to the project. Check that retry does not re-run synthesis or duplicate an issue, and that no Git refs, pair documents or build state changed. Done in `tests/roadmap.rs`.
3. **Run the order-export review end to end on the disposable board with one writer.** Publish the two initial issues, inspect them on the board, and ask in conversation to combine them. Confirm the surviving issue keeps its URL, the CSV retirement remains covered, the permission constraint survives, and the separate CSV issue is highlighted but untouched. Archive the flagged CSV card in GitHub, then refine the JSON issue; the archived card neither blocks that update nor gets re-added. A repeated delivery creates nothing. Change the JSON issue's managed title directly in GitHub, then request another update to it; Emery reports the conflict without importing or overwriting the edit. Not yet run.

### Native GitHub probe (#466)

The opt-in test guest uses the shipped runtime's host registration and interface grants. The native host resolves the issue repository and organization project, creates a fixed test issue, and adds it to the project. Only the native transport gets a credential. It sends requests to `https://api.github.com/graphql`, without following redirects or retrying a write. The model and adapters have no GitHub interface. Adapters still have the writable project mount (#483); this is not filesystem isolation.

Ordinary CI uses a scripted transport and no GitHub credential or connection. The probe is a test, not the operator's command. That is [`emery roadmap`](#operator-entry-point-474), which reads its credential from `GITHUB_TOKEN`. The probe does not authorize arbitrary destinations, reconcile existing issues or recover from an interrupted write.

For the live test, use an explicitly authorized, private test repository and private Projects v2 project in the same organization. Do not use the Emery or Omnia boards. Turn off any workflow that automatically adds issues to the test project. Use short-lived GitHub credentials, stored in owner-readable files outside the checkout. Pass only the file path to the test. Do not export a token, pass it on the command line or copy it into the workspace.

From the repository root, run the following once for each row below. Change `GITHUB_PROBE_EXPECT` and `GITHUB_PROBE_TOKEN_FILE` for each run.

```sh
GITHUB_PROBE_ORG=your-test-org \
GITHUB_PROBE_REPO=your-test-repo \
GITHUB_PROBE_PROJECT=123 \
GITHUB_PROBE_EXPECT=done \
GITHUB_PROBE_TOKEN_FILE=/absolute/path/to/token-file \
cargo test --locked --test github_runtime live_disposable_project -- --ignored --nocapture
```

| Expected phase | Repository access | Organization project access | Expected evidence |
| --- | --- | --- | --- |
| `create` | Issues read but not write | Projects read and write | Destination resolves, issue creation is refused, and no membership is attempted. |
| `membership` | Issues read and write | Projects read but not write | Issue creation returns a URL; the project refuses membership. The issue remains open and off the board. |
| `done` | Issues read and write | Projects read and write | The probe returns an issue URL and a project item ID. Check the board contains that issue. |

Grant access to the selected repository so resolution can succeed in all three cases. These are the permissions to test, not a claim about the minimum permissions for every credential type. Each run that reaches issue creation can leave a real issue behind. If the result is uncertain, check the repository and board before rerunning; this test has no write journal.

**Observed on GitHub.** All three live runs resolved the same private repository and project:

- The successful run used a GitHub CLI login with `repo` and `project` scopes. Emery created [test issue #1](https://github.com/augentic/emery-github-probe/issues/1) and returned project item `PVTI_lADODvbDIM4BvJDJzhPqaME`. A separate read of the [private test project](https://github.com/orgs/augentic/projects/4) confirmed the item contains that issue.
- With a fine-grained token that could read repository issues and write organization projects, GitHub refused issue creation. Emery reported `create: denied`. A separate repository read confirmed that issue #1 was still the only issue.
- With a fine-grained token that could write repository issues and read organization projects, GitHub created [test issue #2](https://github.com/augentic/emery-github-probe/issues/2) but refused to add it to the project. Emery reported `membership: denied` and the issue URL. A separate read confirmed issue #2 remained open and off the board.

These runs demonstrate the two permission checks independently. They do not establish the minimum permissions for every credential type.

### Proposal eligibility (#467)

The engine's `roadmap` module pins the proposal a review describes. Every [`emery roadmap`](#operator-entry-point-474) call starts there.

- **Pin.** `roadmap::pin` takes the target as `specify` and `show amendment` do, and applies the rule `build` applies before it acts on a proposal. The target must be one a proposal may stand over, and its proposal must be staged and drafted over the commit and result-branch standing that are current. Otherwise it refuses as `build` does: `nothing-staged`, `proposal-stale`, `checkout-ahead`, `checkout-diverged`, `target-unmanaged`, `spec-legacy`, `base-not-sealed` and the other `spec-*` codes. There is no fallback to the current pair or a legacy plan. The pin records the target, the proposal ID and the commit and result-branch standing it was drafted over. Beside it the engine returns the base pair, which is empty for a new target, the proposed pair and the change list.
- **Recheck.** `Pin::recheck` reruns that rule, then requires the staged proposal to carry the pinned ID and the same standing. The ID hashes the target, the base commit and both documents, not the result branch, so an ID match alone is not enough. A cleared slot is `nothing-staged`. A replacement, or the same proposal restaged over another result-branch standing, is `proposal-stale`, naming both proposals. A recheck never selects the replacement. Its operator hint ("run `emery specify` again") is wrong when a newer proposal is staged, and still stands. Later steps recheck after the model turn and before each write (#468, #471).
- **Writes.** Neither writes storage, a branch, a commit or `spec/`. Resolving a target given by URL fetches into Emery's own clone, as every verb does.

Eligibility follows from `specify` claiming the target's slot, which leaves no earlier proposal eligible, once its arguments, target and base are valid and before it reads history or sources. A run that then fails or changes nothing leaves no proposal to pin. One refused earlier leaves the old proposal pinnable. These checks rely on the one-writer rule and leave the in-flight race described under [the operator's workflow](#the-operators-workflow) open.

### Draft breakdown (#468)

`roadmap::draft` turns the pinned proposal into a saved work breakdown. `roadmap::load` reads a saved breakdown back. `emery roadmap` drafts when the lineage has no saved breakdown.

- **Scope.** A breakdown belongs to a target and a **lineage**: a kebab-case name the operator gives the roadmap and never changes. The issue repository and project are not part of it. Each comes with the destination (#470) and the GitHub binding (#471), and changing the repository is never an implicit migration.
- **What the model proposes.** One typed question (`breakdown-draft`) lists each record the proposal adds, changes or retires, as the base and the proposal state it, and each record it keeps unchanged. The answer gives items, each with a title, an outcome, its done-when conditions, and the IDs of the records it names. The model never gives an item ID, an issue number or a link.
- **What code owns.** The engine checks every named ID against the proposed pair and the records the base holds and the proposal retires. An unknown ID is a finding the model must repair, and so is an item that names no change. An unchanged record such as the order-export permission rule `REQ-003` is a constraint the item must preserve (`keep`), never work of its own. The engine numbers items `ITEM-NNN` above every item the lineage held before, so no ID names two outcomes. It records each reference's effect: `add`, `change`, `retire` or `keep`. Answers that never pass end the draft with nothing saved.
- **Uncovered work.** A change no item names is not a finding. It is reported in the saved breakdown's `uncovered` list, beside `covered`, so nothing is invented to fill the gap and nothing is silently dropped.
- **Why a revision is saved.** Publication (#471) and refinement (#469) work from a saved revision, not from a new model turn. A revision is immutable and content-addressed. It holds a version stamp, the pin, the lineage, the revision it replaced, the proposal's change list, and the items. `roadmap::load` reads it back without the model or the staged proposal, so it reads the same after a later `specify` clears the proposal.
- **Order of writes.** The draft reads the lineage's head, asks the model, then rechecks the pin. A proposal cleared or replaced meanwhile refuses as `Pin::recheck` does, and nothing is saved. Then the revision is written to the `roadmap` container, and the head (`roadmap.<target>.<lineage>`) is moved to it by a conditional write over the head as read: `Absent` for a first draft. If another draft moved the head first, the draft refuses with `conflict`, its head stands, and the new revision is removed again. The per-key guard of the storage backend covers only that head write; the revision, the head, the proposal slot and any GitHub write are not one transaction. A draft never writes the staged proposal, `spec/`, a branch or GitHub.

### Refine breakdown (#469)

`roadmap::refine` revises the lineage's saved breakdown from the operator's feedback. `emery roadmap --feedback` reaches it. A fresh `roadmap::draft` over a lineage that already has a breakdown still starts over with new IDs; `emery roadmap` never drafts over a saved breakdown.

- **What it takes.** The target, the lineage, the revision the operator saw, and their feedback as text. That revision must be the lineage's head: another revision refuses with `conflict`, a lineage with no head is not found, and blank feedback is refused, all before the model is asked. The head may have been drafted for an earlier proposal of the target; the refinement then carries its items to the proposal staged now (#472).
- **What the model proposes.** One typed question (`breakdown-refine`) carries the records a draft sees, each item of the revision as stored, and the feedback. The answer is either a revised breakdown or a question. A revised breakdown lists the `items` that stand as work, each keeping a prior ID or giving none for new work, and the `flagged` items that no longer stand alone, each with a reason. A merge keeps one ID on the combined work and flags the rest. A split keeps the ID on one part. A rename or reorder keeps every ID.
- **What code owns.** Every item of the revision is accounted for exactly once, kept or flagged. A prior ID given twice, an ID the revision does not hold, and a kept item that names none of the changes it named before are findings the model must repair, beside the draft's record checks. So an ID never moves to a different outcome, and nothing is matched by title. Precisely, a kept item must name at least one record its earlier version named as a change, whatever the proposal staged now does to that record: when the head was drafted for an earlier proposal, a change that has since landed is a `keep`, and still counts. Sharing only an unchanged constraint never keeps an ID. This rule also lets an item flagged under an earlier proposal, whose references keep that proposal's effects, stand again. New work is numbered above every ID the lineage held; flagged items stay in every later revision, so the parent's highest ID is the lineage's.
- **A flagged item.** It keeps its ID, title, outcome, conditions and record references for the operator to reconcile, and carries `flagged`: the reason it no longer stands alone. It covers no change, so a change only a flagged item names is reported as `uncovered`. A later refinement can keep it flagged or let it stand again. For the order-export merge, `ITEM-002` covers the CSV retirement and the JSON count under `REQ-003`, and `ITEM-001` (Remove CSV export) is flagged.
- **Regrouping, not obligations.** Refinement changes how work is grouped and described, never what a record obliges. Feedback that would change a requirement or decision comes back as a question with `ask: specify`, and feedback the records cannot ground comes back with `ask: clarify`. Either way nothing is saved and the head stands. The operator runs `specify` and drafts the new proposal.
- **Order of writes.** As for a draft: the pin is rechecked after the model answers, and the revision is saved naming the refined revision as `parent`, with the head moved by the same conditional write. The refined revision still loads. The stored shape gained `flagged`, so the breakdown version stamp is now 2.

### Destination authorization (#470)

`roadmap::destination` and `roadmap::authorize` hold a lineage to the GitHub destination its operator confirmed. `emery roadmap` reaches both, and the `[roadmap]` table of `emery.toml` carries the destination.

- **What the operator names.** Four explicit fields, and nothing inferred from `origin`, a checkout path or a target's name:

  | Field | Meaning |
  | --- | --- |
  | `organization` | The organization that owns the Projects v2 board. |
  | `project` | The board's number within that organization. |
  | `repository` | The issue repository, as `owner/name`. |
  | `lineage` | The roadmap lineage the destination serves, kebab-case. |

- **Two visibility checks.** Each use resolves the destination fresh through the native host and reads two visibilities separately: the issue repository's (`public`, `private` or `internal`) and the board's (`public` or `private`). A private board does not hide its issues, so a public repository is flagged as `public-issues` whatever the board's visibility.
- **The challenge.** `roadmap::destination` answers `authorized`, or `unconfirmed` with a challenge and a reason. The challenge holds the target, the request, the resolved node IDs, canonical names and both visibilities, `public-issues`, and `confirmation`: a SHA-256 digest of all of these. The reason is `absent`, or `changed` with each field that differs from what was confirmed. Nothing is written.
- **Confirmation.** `roadmap::authorize` resolves again and accepts only the `confirmation` of the destination as it stands now. A stale confirmation, or one no challenge gave, refuses with `destination-unconfirmed` and stores nothing. The confirmed challenge is stored under `roadmap-destination.<target>.<lineage>`, apart from the staged proposal and every breakdown.
- **Per destination, not per refinement.** A lineage stays authorized while a fresh challenge equals the stored one, so later writes to an unchanged destination need no renewed confirmation. Any difference asks again: another node ID, a renamed repository under the same ID, a changed visibility of either destination, or a changed request. Pointing a lineage at another repository yields a new challenge; refusing that once issues exist is the binding's (#471), since a changed repository is never an implicit migration.
- **The write gate.** Only an authorized destination writes, through its issue create and project membership calls. Before a create, the exact title and body are held to the content rule of the existing secret gate (`secret-detected`, naming the field and the kind of credential, never the value). Before either write, the destination is resolved again and held to the stored confirmation (`destination-unconfirmed`). A failed or unverifiable read refuses with the probe's failure class and no GitHub response text.
- **Not a security boundary.** Under Omnia 0.39 every trusted adapter can write the project's storage, so a persisted confirmation guards against operator mistakes, not against an untrusted adapter. Narrower adapter mounts are #483.

### Publish new issues (#471)

`roadmap::publish` publishes a saved breakdown revision to the lineage's authorized destination. Each item that stands as work becomes one new issue on the project. `emery roadmap` calls it only after destination authorization and a breakdown revision are ready; a refinement question returns before that call. Updating an issue that already exists is [Update surviving issues (#473)](#update-surviving-issues-473).

- **What it takes.** The target, the revision the operator saw and the destination. That revision must be the lineage's head, drafted for the proposal staged now (`proposal-stale` otherwise). The destination must stand authorized (`destination-unconfirmed`). Publishing takes no model turn.
- **What an issue says.** The title is the item's. The body holds the outcome, **Done when**, and **Emery references**, which list each record the item adds, changes, withdraws or preserves. It ends with a versioned hidden marker, `<!-- emery-roadmap v1 lineage <word> item <word> -->`. Each word is a digest over the project's node ID, the target and the lineage, and the item's word adds its ID. GitHub search finds an issue by those words. The engine accepts a match only when it is in the pinned repository and its body holds the exact marker. Flagged items are reported and never published. The issue type is not set.
- **Publishing state.** The lineage's state is stored under `roadmap-projection.<target>.<lineage>`, apart from the breakdowns and the staged proposal. It pins the project and repository node IDs, so another project or repository refuses with `conflict` and never migrates. For each item, the state holds a phase (`pending-create`, `pending-membership`, then `published`). It also keeps the proposal, the exact title and body, each referenced record's effect (`add`, `change`, `retire` or `keep`) and a fingerprint of the whole record (state version 3 since #473; no command shipped an earlier version, so there is no migration), the issue's node ID and URL, and the project item ID. Each phase is saved before the GitHub write it announces. Each save is conditional on the state as the run last saw it. That catches a second writer at its next save, but it is no lease across a GitHub call: publish each lineage from one workspace, one run at a time. Publishing a later revision updates the issues that survive (#473). The secret screen and the destination recheck run before an item's intent is saved, so a failed check leaves nothing pending. A create GitHub refuses (denied, invalid, a validation refusal, or not found) leaves no issue, so the item's state is removed again; a failure after the request was sent, such as an unavailable service or a lost answer, keeps it pending.
- **Initial publication.** A lineage with no state in this workspace is checked first. If any issue in the repository carries one of its markers, or the search matches more issues than one page reads, the run stops with `projection-missing` and writes nothing. Search covers closed issues and issues off the board. Emery then publishes each item in the breakdown's order. Before each item, it rechecks the pin and that the revision is still the head. Before a create, it screens the outgoing text and rechecks the destination, then saves the intent; before an add, it rechecks the destination. Each item gets one create, its identity saved, then one add, with the item ID saved.
- **Resuming.** Publishing the same revision again continues where a run stopped. A published item is left alone, so a clean repeat sends no write and reads only the destination. For a pending add, Emery reads the issue's cards first. A card on the project completes it, no card retries the add, and an archived card stops with `publish-uncertain`. For a pending create, Emery searches for the item's marker and takes the issue only from exactly one match among results it read in full. Zero matches, several, a failed search, or more results than one page stop with `publish-uncertain`. Emery never sends the create again.
- **What a stop reports.** The error keeps its class and code. Its message names each item's progress: `published`, `pending-create`, `pending-membership` or `unattempted`, with the issue URL where known. Nothing is rolled back.
- **After an uncertain create.** GitHub search can lag behind a create, so a fresh issue may not be found yet. Look in the repository, closed issues included, for an issue carrying the item's marker, and publish the same revision again later. Once search finds exactly one, Emery binds it and goes on. If several carry it, remove the marker from the duplicates' bodies in GitHub so one remains, then publish again; closing an issue does not hide it from the search. If you are sure no issue was created, the item stays pending: `emery roadmap` takes no confirmation that lets a create be sent again. Never delete Emery's state to make it create again: that is how duplicates arise.
- **Restoring state.** The publishing state lives in the workspace's Emery storage. A run in another workspace, or after that storage was lost, finds the lineage's markers and stops with `projection-missing`. Publish from the workspace that holds the state, or restore that workspace's storage from a backup. A marker identifies an issue but cannot rebuild the content and references last applied, so Emery does not adopt issues from their markers.
- **Not covered.** Neither the journal nor GitHub makes a multi-issue publication atomic, and search lag can hide a marker from the check before the first publication. Both rely on the one-writer rule.

### Trace affected issues (#472)

`roadmap::trace` reports which published issues a saved breakdown revision affects, and why. `roadmap::confirm` stores the operator's confirmation to carry an issue across a reused record ID. `emery roadmap` traces before it publishes, and its `--carry` reaches `roadmap::confirm`. Publishing acts on the trace's actions (#473).

- **What it compares.** The revision must be the lineage's head, drafted for the proposal staged now (`proposal-stale` otherwise). The trace reads the lineage's publishing state and compares each issue's last-applied references, by record ID, effect and full-record fingerprint, with the revision's items and the staged proposal's records. It builds the index from record IDs to items from both sides, scoped to the lineage, so a link that moves or disappears names the old issue and any new one. It does not compare issue text with the specification or the diff against Git. It makes no GitHub call, takes no model turn and writes nothing.
- **Affected.** An issue is affected when it has a finding, or the revision would do anything but leave it unchanged. The findings, each naming the record:

  | Finding | Meaning |
  | --- | --- |
  | `changed` | The record reads differently from what was published, a scenario-only edit included, even when the issue's wording would not change. |
  | `withdrawn` | The staged proposal retires the record. The issue is reported, not closed: other records may still justify it. |
  | `absent` | No item can name the record any more, such as a retirement that became current. |
  | `moved` | The item no longer names the record; it names the items that do now, with their issues where published. |
  | `unlinked` | The item no longer names the record, and no item does. |
  | `linked` | The item now names the record; it names the items whose issues named it when published. |
  | `replacement` | The record was published as an addition, and its ID now names different content that never became current as published. |
  | `flagged`, `dropped` | The item was flagged by a refinement, or is no longer in the revision. |

- **What it would do.** Each issue gets one action. `update`: the item stands and its managed title or body would change. `unchanged`: it stands and reads the same, though it may still have findings. `confirm`: it stands across an unconfirmed replacement. `report-only`: the item is flagged or gone, so the issue is **potentially redundant**. `pending`: the item's create may have landed and its issue is not yet found; publishing resumes it under whichever revision is the head, as [Publish new issues](#publish-new-issues-471) describes. None of `confirm`, `report-only` or `pending` gets a write plan, and every binding is kept, even for an item with no remaining reference. Standing items Emery never started to publish are listed under `create`.
- **Provisional IDs.** Two proposals over the same base can give the same new record ID to different content, so a staged addition is no identity. A `replacement` arises only for a reference published as an addition, from another proposal than the one staged now, whose fingerprint differs. It is continuity, reported as `changed`, only when the base the staged proposal was drafted over holds the record exactly as it was published. A staged pair or a private build candidate is no such evidence, and neither is a withdrawal of other content that became current under the ID. Refinements under the proposal the issue was published from need no confirmation. Nothing is matched by title.
- **Confirmation.** Where the item still names a replacement, the finding carries a `confirmation`: a SHA-256 digest over the target, lineage, item, issue, the binding's proposal, the staged proposal, the record ID and both fingerprints. `roadmap::confirm` reruns the trace and accepts only a confirmation it gives now; any other refuses as a bad request and stores nothing. Confirmations are stored under `roadmap-carry.<target>.<lineage>`, apart from the publishing state, each with the proposal it was given for; storing one drops those given for another proposal. A confirmation survives refinements of the same proposal and is stale once another proposal is staged.
- **Manual triage stays on GitHub.** The trace reports; it never marks, closes, archives, deletes or reopens an issue, and it imports nothing from GitHub. The operator decides what a potentially redundant issue becomes, in GitHub. Publishing acts on `update` and `confirm` as [Update surviving issues](#update-surviving-issues-473) describes.

### Update surviving issues (#473)

`roadmap::publish` also updates, in place, the issues of items that survive a refinement or a new proposal.

- **What it plans.** Publishing takes each issue's action from the trace of the same revision. `update` gets an in-place update. `unchanged` gets no read and no GitHub write; its binding records the revision's proposal and record fingerprints as applied, so a carry the operator confirmed is not asked for again under a later proposal. `report-only` issues (flagged or dropped items) are neither read nor written, so an archived card on one never blocks a run and is never added back. Standing items Emery never started to publish are created as before. `confirm` stops the whole run before any write with `issue-conflict`, naming each issue: confirm the carry from the trace, or refine the breakdown, then publish again.
- **Managed fields.** Emery manages an issue's title and body, and its card on the project. An update sends the title and body alone. It never adds a comment, sets a label, assignee, field or issue type, closes, reopens, archives, deletes or moves an issue, or touches a card. The open or closed state is not managed: it is neither compared nor changed.
- **The preflight.** Before any write, including the creates of a mixed revision, Emery reads every issue it would update, and every issue whose update a stopped run may have sent. Each must stand as Emery left it: in the pinned repository, with a card on the project, not archived, and with the title and body Emery last applied (or, for an update in flight, the update's). Bodies are compared without regard to line endings or trailing newlines, since GitHub's web editor saves `\r\n`. A card the operator added again in place of a removed one stands, and the binding takes its item ID at the next update. Any other state is a conflict. A changed title or body, a missing or archived card, an issue GitHub no longer finds, or an issue moved out of the repository refuses the run with `issue-conflict`, naming every conflicting issue and why, and nothing is written. Emery imports nothing from GitHub.
- **Each update.** Items go in the breakdown's order. Before each update Emery rechecks the pinned proposal and that the revision is the lineage's head, screens the outgoing text for credentials, and rechecks the destination. Then it reads the issue again: a change since the preflight stops the run with `issue-conflict` before that update, and the remaining items are not attempted. Emery then saves the update it is about to send beside what it last applied, sends it, and saves the result as applied. The state keeps the exact title and body last applied, with the proposal and each referenced record's effect and fingerprint.
- **Resuming an update.** A lost answer leaves the update pending (`pending-update`). The next run reads the issue. If it shows the update, the update is settled with no write. If it shows what Emery applied before, the update is sent again: setting the same title and body twice is harmless. Anything else is a conflict, and the update stays pending. A create or add left pending resumes under whichever revision is the head, even when that revision flags or drops its item. Its issue still reads as it was created, so that run reports it `unattempted`, and the next run updates it after a preflight.
- **What a run reports.** Each standing item's progress: `published` once its issue reads as the revision renders it, `pending-create`, `pending-membership`, `pending-update`, or `unattempted` when the create or update it needs was not sent. Each comes with the issue URL where known. Nothing is rolled back. A clean repeat, or a revision where every issue is unchanged, sends no GitHub write and reads only the destination.
- **The race that remains.** GitHub's issue operations used here have no compare-and-swap, so an edit landing between the last read and the update is overwritten, and a multi-issue publication is not atomic. Neither Omnia 0.39 nor the local journal closes that gap. Publish each lineage from one workspace, one run at a time, and keep edits to the managed title and body for after a run.
- **Reconciling by hand.** Emery never overwrites a conflicting edit and has no force mode. To settle an `issue-conflict`, do one of these in GitHub or in conversation, then publish again:
  - Restore the issue's title, body and card as Emery last applied them, if the edit was a mistake.
  - Refine the breakdown so the item is flagged. Its issue becomes report-only and stays as edited, and its binding is kept for the trace.
  - For an archived or removed card that should stay off the board, flag the item the same way. Emery does not restore a card.

  Comments, labels, fields and the open or closed state are the operator's, whatever happens.

### Operator entry point (#474)

`emery roadmap` is the operator's command, and `roadmap::review` the one engine operation behind it. The [command reference](../docs/reference/cli/roadmap.md) and the [how-to](../docs/how-to/review-on-github.md) describe its use.

- **Why the CLI.** Omnia 0.39 stays in command mode and does not deliver [RFC 0002](0002-acp-agent.md)'s editor transport. A later client calls the same operation.
- **Why `roadmap`.** `publish` already names what a build does to a result branch.
- **One call, in order.** Pin the staged proposal. Require the destination to stand confirmed, or confirm it with `--confirm-destination`. Draft when nothing is saved, refine with `--feedback`, or resume the saved breakdown with no model turn. Store each `--carry`. Trace, then publish.
- **Never a silent redraft.** A saved breakdown drafted for an earlier proposal is refused without feedback (`proposal-stale`).
- **A question publishes nothing.** A refinement that asks one prints it and exits `0`.
- **Destination.** The `[roadmap]` table of `emery.toml` names `organization`, `project`, `repository` and `lineage`. All four are required and none is inferred.
- **Credential.** The native host reads `GITHUB_TOKEN`. It is not an `EMERY_*` name, because the runtime passes those to the guest.

## Where it stands

Checked at `main` `12eac987`. The operation, the command and its documentation are built, as part of the unreleased 0.39.0.

### What has not been shown

- **The review has never run end to end on GitHub.** The only live evidence is the probe: one issue created and added to a board, and the two permission refusals. Publishing two issues, combining them, the surviving URL, the archived card and the title conflict are proved over scripted doubles alone.
- **Refinement is not yet a conversation.** Each refinement is a separate `emery roadmap --feedback` call. No agent skill wraps the command, and no client holds a thread.
- **One writer is still the operator's rule to keep.** Nothing coordinates `specify` with a GitHub write in flight.
- **A create known not to have landed cannot be retried.** The item stays pending.
- **A stale pin's hint is still wrong** when a newer proposal is staged.
- **Issues are in Emery's own format**, with no issue type set. [RFC 0004](0004-reviewed-omnia-changes.md) needs Omnia's.

### Next actions

- Run rollout step 3 on the disposable board, and record the issue and board links.
- State and test the bound on an overlapping `specify`. After a replacement, at most one work item's issue can still be written, and the next run refuses until it is re-run with feedback. This is decided: the overlap is bounded, not prevented.
- Add `--recreate <confirmation>`. The refusal prints a value for the pending item, and passing it back sends that item's create once more. This is decided.
- Add a roadmap skill to the agent plugin. This is decided: it does not wait for RFC 0002's thread.
- Correct the stale pin's hint to name the newer proposal.
