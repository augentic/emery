# RFC 0005: Change-driven delivery

**An idea on the whiteboard, not a delivery plan.** The commands below describe the proposed interface, not the released CLI.

**The system specification lives with the system. The change specification lives where the work is managed.**

An engineer wants to retire CSV export. A client wants to keep JSON export and see how many orders it returned. They need a place to refine that change together, not a copy of every requirement in the system. Once the change ships, someone checking out the code years later should not need access to the client's issue tracker to understand it.

**Rename `emery specify` to `emery change`, and `/specify` to `/change`.** This is a breaking rename, not an alias. The operator initiates or refines a change; analysis is one way to inform it. `emery build` remains the step that implements it.

**Retire `emery roadmap` when single-proposal staging goes away.** It publishes tasks *from* a staged proposal. Work items now belong to the request *before* Emery resolves a proposal. Remove the publisher without an alias or a publication mode on `emery change`. Leave existing issues and boards untouched. Never use `[roadmap]` to select a change store.

1. **Author.** Reconcile the request with the behaviour the system already promises. Save the affected records before and after the change.
2. **Resolve.** Apply those records to the current system specification in Git. Review the complete proposal.
3. **Deliver.** Build and verify the approved proposal. Publish the verified commit, then complete the change.

## What lives where

| What | Where | What it answers |
| --- | --- | --- |
| **System specification** | The [requirements, design decisions and contracts](0006-system-specification.md) in `spec/`, in the same Git commit as the code and tests | What has been delivered? |
| **Change specification** | A named, editable change in the team's change store, local by default | What should be different, and how will we know? |
| **Work item** | A part of the change that groups related records by ID | Which part of the work are we discussing? |
| **Proposal** | The complete next system specification resolved from one change and an exact base commit | What, precisely, am I approving for this build? |

Today [`emery specify`](../docs/reference/cli/specify.md) stages a whole proposal in one slot per target. Claiming that slot displaces the previous proposal. Instead, let several changes remain open against the same target. A change number stays the same as the request evolves. A proposal ID names the exact specification Emery resolved against a particular base.

## The life of a change

A change starts **open**. Refinement, review and a failed build leave it open. Approval belongs to one proposal, not to a tracker status. There are two ways to finish:

- **Complete** after verified publication. Record which proposal and commit delivered the change.
- **Abandon** when the author withdraws the request. `emery change 142 --abandon` checks the version the author saw. It neither builds nor changes Git. Abandoning a request is not retiring a requirement or reverting a commit.

List open changes by default. Keep both terminal states readable, but never edit, build or silently reopen them. Check the change is still open before publication. Git and the store cannot change atomically: if withdrawal races publication, report the published commit and the conflicting state. Never overwrite the withdrawal or claim Git rolled back.

## Author a change from plain text

Start with the [order-export system](order-export/current/spec/spec.json) and a request that names no records:

> Retire CSV exports as they are no longer needed. Add an order count when exporting JSON orders. And finally, schedule recurring exports every day.

![Emery compares three claims with existing behaviour. CSV is withdrawn, the count adds an outcome to REQ-002, and daily scheduling is new. The engine keeps existing IDs and gives new requirements placeholders. Ambiguity goes back to the author.](0005-change-authoring.svg)

**Authoring decides which behaviour the request concerns. Resolution never has to guess.** Reuse the [claim grouping and reconciliation](../docs/explanation/synthesis-and-authority.md#how-a-change-matches-existing-records) behind `emery specify`:

1. **Extract claims.** The source adapter separates the withdrawal, the new outcome and the scheduling request. When refining a change, consider its proposed behaviour as well as the current system in Git. A follow-up about the count does not undo the CSV retirement.
2. **Match behaviour.** Each existing requirement contributes its ID, subject and statement. Code groups exact claim identifiers. Where wording differs, a model can judge whether claims describe the same behaviour. Source authority settles competing claims, not identity. Never pick the first record sharing a subject.
3. **Assemble the change.** The engine keeps the matched ID, copies the original from Git into `base` and puts the revised record in `proposed`. A withdrawal leaves only the original. A distinct new behaviour goes only in `proposed`, under a change-local placeholder. The model neither assigns IDs nor writes the documents.

If a claim could revise two records, a withdrawal has no match or the evidence conflicts at the highest rank, `emery change` reports the unresolved claim and any candidate IDs. It neither saves a partial change nor overwrites an existing one. `/change` can ask the author for clarification and submit the answer through the same CLI.

### Why the count belongs to `REQ-002`

The operator still downloads the same JSON export. What changes is **what they observe when it arrives**. `REQ-002` describes that download. `REQ-001` describes CSV and `REQ-003` decides who may export. Neither says what a successful JSON download contains.

A requirement has no title. Compare the [original](order-export/current/spec/spec.json) and [revised](order-export/proposed/spec.json) `REQ-002`. Both keep the subject `orders.export-json` and the original download scenario. The revised statement adds “and see how many were included”. Two more scenarios make that promise testable:

| Given | When | Then |
| --- | --- | --- |
| An operator has export permission and two orders are visible to them | The operator downloads the JSON export | It contains those two orders and reports a count of 2. |
| An operator has export permission and no orders are visible to them | The operator downloads the JSON export | It contains no orders and reports a count of 0. |

A new acceptance criterion can change **only the scenarios** if the statement already covers it. Either way, review shows the changed detail under the same ID. The count is observable behaviour. The field name and type belong to an interface contract only if the client prescribes them. Otherwise the target adapter chooses the representation.

### Why scheduling is new

Running an export every day is a separate behaviour, not another outcome of downloading one. No current requirement covers it. If included in this change, it would get a placeholder such as `REQ-NEW-1`. A feature can add one requirement and revise several others.

“Every day” gives a frequency, but does the system run an export for every operator or only for those who opt in? Ask rather than invent a scenario. For this example the client chooses to deliver scheduling separately. That is a scope decision, not an automatic consequence of adding a requirement.

## Change 142: retire CSV and count exported orders

The [order-export fixtures](order-export/README.md) use grammar 11 and put the [response shape in `ADR-001`](order-export/current/spec/design.json). For this grammar 12 example, assume the client has confirmed that shape as an inline contract, `CON-003`, applying to `REQ-002`. No architecture decision changes. The team can open and refine the change with two configured sources, `intent` and `design-note`:

```sh
emery change -d intent="Retire CSV export. Keep JSON export and its permission check."
# Emery opens change 142.

emery change 142 -d intent="Show how many orders the JSON export returned, including zero." \
  -d design-note="CON-003: Return a JSON object with an orders array and an integer orderCount equal to the length of that array."
emery show change 142
```

Change 142 affects three records. The team can discuss them as two work items:

| Work item | Record | Change |
| --- | --- | --- |
| Retire CSV export | `REQ-001` | Retire CSV export. |
| Count exported orders | `REQ-002` | Extend the statement and add the two count scenarios. |
| Count exported orders | `CON-003` | Require an integer `orderCount` alongside `orders` in the response. |

`REQ-003`, the permission check, is **absent from the change but present in the proposal**. Emery carries it forward byte for byte. A new system follows the same rule: its base is the empty specification and its first change contains only additions.

## One change, one or more work items

**The change is the unit of intent, review and delivery.** Work items divide the work, not the approval. If the team wants to ship the count independently of retiring CSV, those are two changes instead.

On GitHub a small change fits in one issue. For a larger change, the parent describes the goal and its sub-issues hold the work items. The team can use its `Goal` issue type without Emery requiring one. In the example, `/change` can refine the count in its own sub-issue, but `emery show change 142` still shows both items together. There is no separate proposal or publication for a child.

**The change owns the records. Work items refer to them by ID.** Keeping an independent copy of the affected records and citations in each work item would make sub-issues self-contained and smaller than one large parent. But then each record would need a single owner or a rule for merging competing edits. With shared records, several work items can discuss `REQ-002` without proposing different versions of it. The store must assemble the same typed change from one local document or a family of issues.

## What a change holds

**Store the facts. Derive the operations.** A change holds a base specification and a proposed specification. Each has the three lists from [RFC 0006](0006-system-specification.md#shared-wit-grammar): requirements, decisions and contracts.

- `base` holds the affected records as they stood when the change was drafted.
- `proposed` holds those that should stand afterwards, including any additions.

**Only affected records travel with the change, but each travels in full**, scenarios included. Neither side needs to describe the whole system. In particular, `base` is not a Git commit and `proposed` is not the proposal the reviewer approves. Intent, notes and citations explain the records without binding the result.

![Change store entry 142 shows the base and proposed specifications side by side. REQ-001 appears only in the base. REQ-002 and CON-003 change to report the count. Two work items reference these records by ID. REQ-003 is absent from both sides and stays unchanged.](0005-stored-change.svg)

### Deriving the difference

Emery matches records by ID within each kind, not by position. This is the comparison [the engine already makes between complete pairs](../crates/engine/src/pair/change.rs#L271-L296). Moving it to the two sets removes the need to store an operation per record or to pair up optional fields.

| `base` | `proposed` | Meaning |
| --- | --- | --- |
| Absent | Present | Add a record under a placeholder. |
| Present | Present, different | Change the record, keeping its ID. |
| Present | Absent | Retire the record. |
| Present | Present, identical | No change. Omit it from both sets. |
| Absent | Absent | Outside the change. Leave the current record untouched. |

**An incomplete read is not a retirement.** Absence has meaning only once the store has established that both sets belong to the same version and are complete. If it cannot do so, it must refuse the read before Emery compares any records. Review shows each derived retirement explicitly.

New records and all references to them use change-local placeholders. At resolution, assign `REQ-NNN`, `ADR-NNN` and `CON-NNN` separately, in the order additions appear in each `proposed` list, above the highest ID of that kind in the current commit's history. Resolve [scenario IDs](0006-system-specification.md#scenario-identity) within their requirement. No counter lives outside Git. A retired ID is never reused and a new number is not final until publication.

### Change 151: revise a tariff

In the [delivery example](0006-system-specification.md#change-a-contract-without-rewriting-its-consumers), a carrier raises one rate from £5.00 to £5.25. The work item names `CON-001`. Both `base.contracts` and `proposed.contracts` contain that whole record. The path stays the same, the digest changes and the four requirement and decision lists are empty. Review shows the actual file difference:

```diff
 zone,max_kg,charge_minor,currency
-A,2,500,GBP
+A,2,525,GBP
```

**A pin identifies bytes. It cannot supply them.** Store the proposed file bytes alongside the typed change, keyed by contract ID or placeholder. Require exactly one attachment for each file-backed contract in `proposed`, none for inline content or retirements. Check length and digest before accepting a write and on read. A backend may store immutable blobs separately, but must return one complete version or fail. Do not rely on a local source path, a mutable link or the model to reproduce a file.

At resolution, check the originals against Git, combine unchanged files from Git with the reviewed attachments and remove files no longer in the catalogue. The engine makes the proposed files available to the build and commits them with the documents. The adapter cannot edit them. Verify the clean candidate against the same pins. **Edited:** one contract. **Also verify:** quotes, charges and refunds that depend on it, even though their requirements were not edited.

## One review, one delivery

![Emery resolves the affected records in change 142 against the full system specification in Git. The team approves one complete proposal by ID. Only a verified commit becomes current. Emery closes the change only if its digest still matches.](0005-change-driven-delivery.svg)

`emery show change 142` takes the place of `emery show amendment`. It shows the difference against the base, including scenario changes by ID, contract content changes, affected consumers and the proposal ID. After review, the operator or skill passes that ID back:

```sh
emery build --change 142 --proposal "$reviewed_id"
```

1. **Resolve for review.** Read the whole change from the store and the current system specification from Git. Check each `base` record against its counterpart in Git byte for byte. Apply the difference, resolving placeholders and references. Validate the complete result, including links outside the change. No model turn or fresh reading of the original sources is needed.
2. **Check the pin.** Before loading a target adapter, resolve the whole change again. The proposal ID covers the target, base commit and all three canonical documents, including the verified file pins. A different result or base stops the build for fresh review. Regrouping work items alone needs no new approval.
3. **Deliver.** The [target adapter](0006-system-specification.md#what-the-target-adapter-decides) implements the approved behaviour within the operator's architectural and contractual constraints. It decides the remaining details, deterministically where possible. Commit the pinned specification with the code and tests and verify a clean copy. Only a pass can advance the [local result branch](../docs/glossary.md#result-branch), and only if it still stands where expected. A failed build leaves the change open.
4. **Complete.** Emery keeps a digest of the typed change it built, including work item membership and contents. After publication it links the verified commit and closes the change only if the digest still matches. A newer request stays open. If the tracker is unavailable or only some children close, report that Git advanced and retry the outstanding updates without rebuilding.

Ship named changes and mandatory approval together. There is no interim optional pin for staged builds. If the proposal ID differs, show both IDs and direct the operator to `emery show change <id>` for fresh review, not to recreate the request. Git publication and issue closure are separate operations. Closing an issue never makes a specification current.

### If publication is interrupted

Before moving the branch, durably save a pending delivery receipt outside the working copy and tracker. Bind the store destination and change ID, built digest, approved proposal, target, expected branch tip and verified candidate commit. A pending receipt is **not** proof of publication.

On retry, consult the receipt before attempting another build. Confirm the candidate was published on the target's result branch, even if later deliveries have advanced it. If confirmed, retry only completion, checking the digest and state again. If publication definitely did not occur, the normal approval and branch checks still apply. If the outcome cannot be established, stop and report it. Never infer delivery from similar document contents or close a newer request.

## When another change lands first

Suppose change 143 rewords `REQ-002` while 142 is open, and 142 is delivered first.

- **An untouched record reapplies as it is.** A changed or retired record whose recorded original still matches the new base byte for byte needs no rework.
- **A touched record is a conflict.** 143 was drafted against `REQ-002` without the count, so its new wording no longer applies. It goes back through `emery change` with its author's intent. Emery never merges the two.
- **Additions can overlap.** Two authors may independently propose “scheduled exports” and “recurring exports”. Allocating different IDs does not settle whether these are the same behaviour. Show additions in Git since the change was authored alongside pending additions. If they overlap, return to authoring rather than merge by subject or ask a model during resolution.
- **Validate the whole specification again.** That catches a contract naming a requirement the other change retired. Recompute the affected behaviours from the old and new contract scopes.
- **A new base means a new review.** The proposal ID changes even when every operation reapplied. `emery show change` says when the change list itself is unchanged, which keeps that review short.

Keep the authoring commit for this comparison. Advance it only after reconciling the change against the new system. If that history is unavailable, require fresh reconciliation. Review and verification still matter: two changes can contradict each other without sharing an ID ([#526](https://github.com/augentic/emery/issues/526)).

## The change store is a host capability

**Emery owns `emery:change/store`. Omnia supplies the WIT → host → backend model.** Storage is neither a third WebAssembly adapter axis nor a choice between providers inside the engine guest.

![The engine guest imports emery:change/store. The native Omnia host WasiChange routes requests through ChangeClient to the selected local or GitHub backend. Linear is deferred.](0005-change-store.svg)

| Boundary | Responsibility |
| --- | --- |
| Engine guest | Author and validate changes, resolve them against Git, check approval and publish verified results. A guest-side `change::Store` wraps the generated WIT bindings. |
| Emery WIT | Define the **complete change grammar** in `emery:change/types` and the operations in `emery:change/store`. Generate both sides from the same package. No opaque specification payload. |
| Native Omnia host | `WasiChange` opens a permitted destination and delegates through the Rust `ChangeClient` contract. Only the engine guest gets this capability. |
| Native backend | Preserve the typed change, map it to the provider's records, check versions and recover interrupted writes. Provider IDs stay out of the system specification. Credentials stay native. |

### Selecting a backend

The runtime decides which backends are available. The project selects one and names its destination in `emery.toml`. The CLI reads the configuration once and opens a store by name. The host enforces access. Project configuration cannot install a backend, grant access or supply credentials.

```toml
[change]
store = "github"
repository = "augentic/orders"
```

Omit `[change]` or set `store = "local"` for local storage. If the selected backend is unavailable, fail explicitly. Never fall back to a different store. Before writing remotely, ask the operator to confirm the resolved repository and its visibility. Confirm again if either changes. Confirming where to write does not approve what to build.

### How the backends keep a change

- **Local (`emery-change-local`).** Compose native Omnia blobstore and keyvalue clients. Write an immutable document, then move that change's pointer only if its previous version still matches. No tracker or network is required.
- **GitHub (`emery-change-github`).** Use a native GitHub client, not calls back through `emery:github`. Keep one issue or a Goal and sub-issues readable and recoverable from typed data without parsing rendered prose. A comment is discussion, not an amendment. No Projects board is required.
- **Linear (`emery-change-linear`).** Defer until the same change can make the round trip locally and through GitHub. Adding a compatible backend changes the runtime, not the guest.

For change 142, the GitHub parent can hold both record sets and a manifest covering their digests, any file attachments, the expected children and each child's digest. Each child holds one work item with its record references. Journal writes, update children first and write the manifest last. Check the manifest against the assembled change. Refuse missing or unexpected children, mismatched digests or a change in membership or contents during the read. Check for competing edits before writing and verify the result afterwards. These checks do not make GitHub writes atomic.

Keep the useful checks from the work breakdown: group related records, validate references and show which operations no item covers. If a create reply is lost, establish whether the issue exists before retrying. If the outcome is uncertain, stop rather than risk a duplicate.

## WIT data model for review

The package name and fully typed grammar are agreed. **The following draft is for discussion**, not a shipped interface. It shows what would live in `wit/change/change.wit`.

**One grammar, two scopes.** Both the target adapter and the change store use [`emery:spec/types`](0006-system-specification.md#shared-wit-grammar). A change contains only the affected records; a proposal contains them all. The store imports no adapter operations. Contract references replace the bound-data blocks of grammar 11.

`types` adds `citation`, `work-item` and `change`. `store` carries the file bytes the contracts identify and handles persistence, state transitions, pagination and destination confirmation. A backend must not silently truncate a listing or write to an unconfirmed remote destination.

```wit
package emery:change@0.1.0;

/// The change grammar: the affected records before and after the change.
interface types {
  use emery:spec/types@0.1.0.{specification};

  /// A requirement, decision or contract ID, or a change-local placeholder.
  type record-id = string;
  type work-item-id = string;

  /// A claim behind one record of the change. It explains; it binds nothing.
  record citation {
    record-id: record-id,
    source: string,
    claim: string,
    path: option<string>,
  }

  record work-item {
    id: work-item-id,
    title: string,
    description: string,
    records: list<record-id>,
    depends-on: list<work-item-id>,
  }

  record change {
    emery: u32,
    target: string,
    /// Git commit used for reconciliation, not a pin on the next build.
    authored-at: string,
    title: string,
    intent: string,
    notes: list<string>,
    base: specification,
    proposed: specification,
    work-items: list<work-item>,
    citations: list<citation>,
  }
}

/// Where changes are kept. Nothing here is part of the change grammar.
interface store {
  use types.{change};

  type id = string;
  type version = string;

  record delivery {
    id: id,
    digest: string,
    proposal: string,
    commit: string,
  }

  variant state { open, completed(delivery), abandoned }

  /// Exact proposed bytes, keyed by the contract ID on the proposed side.
  record attachment { contract: string, data: list<u8> }

  record entry {
    id: id,
    version: version,
    state: state,
    change: change,
    files: list<attachment>,
  }

  record summary { id: id, version: version, title: string }
  record page { changes: list<summary>, next: option<string> }

  record destination { name: string, visibility: string, confirmation: string }
  variant failure {
    unconfirmed(destination),
    denied,
    unavailable,
    not-found,
    invalid,
    conflict,
    incomplete,
  }

  resource store {
    create: async func(change: change, files: list<attachment>) -> result<entry, failure>;
    read: async func(id: id) -> result<entry, failure>;
    /// Open changes for the target.
    %list: async func(target: string, cursor: option<string>) -> result<page, failure>;
    update: async func(id: id, expected: version, change: change, files: list<attachment>)
      -> result<entry, failure>;
    abandon: async func(id: id, expected: version) -> result<_, failure>;
    complete: async func(built: delivery, expected: version) -> result<_, failure>;
  }

  open: async func(name: string, destination: option<string>, confirmation: option<string>)
    -> result<store, failure>;
}

world imports {
  import types;
  import store;
}
```

### Reading the draft

For 142, the IDs below stand for whole records. The contract is inline, so `entry.files` is empty. Both change-side `decisions` lists are empty; any current ADRs carry forward unchanged.

| Where | Requirements | Contracts |
| --- | --- | --- |
| Current system in Git | `REQ-001`, `REQ-002`, `REQ-003` | `CON-003` |
| `change.base` | `REQ-001`, `REQ-002` | `CON-003` |
| `change.proposed` | `REQ-002` with count scenarios | `CON-003` with `orderCount` |
| Resolved proposal | Updated `REQ-002`, unchanged `REQ-003` | Updated `CON-003` |

`REQ-001` is retired because it appears only in `change.base`. The count work item names `REQ-002` and `CON-003`. Had the team included daily scheduling, only `change.proposed` would contain `REQ-NEW-1`. The work item, citations and any contract applying to that new requirement would use the same placeholder.

The engine checks what WIT cannot express:

- The grammar stamp matches the current system's. Each record ID occurs at most once per side.
- `base` uses permanent IDs only. A permanent ID in `proposed` must also appear in `base`. Only additions have placeholder IDs.
- The change has at least one work item. Work items and citations refer to known records. Every placeholder names an addition of the right kind in this change.
- Every requirement named by a contract exists in the complete result, even when the contract is untouched. The proposed file bytes match their pins.

Backends must preserve the order of each list, because the order of additions determines ID allocation.

| Value | What it identifies |
| --- | --- |
| `store.id` | The request in the opened store, stable across amendments and after closure. |
| `version` | The backend's opaque token for the state read. An update must check it. |
| `delivery.digest` | The exact `types.change` value the engine built, including work items and the pins that bind the attachments. Exclude store metadata. |
| `delivery.proposal` | The proposal ID: the target, base commit and complete specification the reviewer approved. |

Regrouping work items can change the version and digest without invalidating approval. To retry `complete`, read the change again, compare its digest with the saved delivery and pass the freshly observed version. A different digest leaves the newer request open. Repeating the same delivery must finish outstanding updates without closing anything twice or rebuilding.

## Where to start

Start with [grammar 12 and the adapter boundary](0006-system-specification.md#moving-from-grammar-11). Then exercise authoring, review, delivery and recovery end to end with the local store before adding GitHub. Use both examples: 142 exercises a withdrawal, revised scenarios and an inline response contract; 151 changes only a file-backed contract and still requires behavioural verification.

## Open questions

- **What does a placeholder look like?** An added record's `id` holds one, so the field carries two kinds of value. The engine must tell a placeholder from a permanent ID, and a reader of an issue must not mistake one for the other. `REQ-NEW-1` above is only an example.
- **Digest and recovery.** How is a typed change encoded deterministically across backends? Where can a retry find the receipt if it runs on another machine?
- **Store failures.** What detail must `incomplete` carry to distinguish an inconsistent read from a resumable write? How should a backend report a change too large for its native records?
- **Should a work item become a build assignment?** Start with one assignment for the whole change. Smaller model turns may help, but shared records, dependencies and retries need a rule first. Any intermediate work stays private until the complete change passes verification.
- **Can GitHub refuse a write over a competing edit?** Emery's issue update carries no precondition today, and whether GitHub's API offers one is `[unknown]`. Without one, an edit made between Emery's check and its write can be lost, so decide how a lost edit is found afterwards.

## Issues to review

When a rule or example changes, check the corresponding work under [local changes](https://github.com/augentic/emery/issues/562), [build and verification](https://github.com/augentic/emery/issues/563) and [GitHub Issues](https://github.com/augentic/emery/issues/564).

| Design change | Issues to check |
| --- | --- |
| Change grammar, attachments and work items | [Typed change](https://github.com/augentic/emery/issues/574), [shared records](https://github.com/augentic/emery/issues/567), [issue families](https://github.com/augentic/emery/issues/590) |
| Store selection and the life of a change | [Local store](https://github.com/augentic/emery/issues/575), [commands and skills](https://github.com/augentic/emery/issues/580), [GitHub store](https://github.com/augentic/emery/issues/589) |
| Retiring staging and roadmap publication | [CLI removal](https://github.com/augentic/emery/issues/580), [review](https://github.com/augentic/emery/issues/579), [mandatory approval](https://github.com/augentic/emery/issues/581), [retry after publication](https://github.com/augentic/emery/issues/585), [store equivalence](https://github.com/augentic/emery/issues/592) |
| Authoring and refinement | [Behaviour and work items](https://github.com/augentic/emery/issues/576), [decisions and contracts](https://github.com/augentic/emery/issues/577) |
| Resolving against Git and reviewing intervening changes | [Resolution](https://github.com/augentic/emery/issues/578), [review](https://github.com/augentic/emery/issues/579), [approval](https://github.com/augentic/emery/issues/581) |
| Building and verifying | [Reviewed files](https://github.com/augentic/emery/issues/582), [conformance](https://github.com/augentic/emery/issues/583), [conversion](https://github.com/augentic/emery/issues/586) |
| Publication and recovery | [Receipt](https://github.com/augentic/emery/issues/584), [retry](https://github.com/augentic/emery/issues/585), [GitHub completion](https://github.com/augentic/emery/issues/591) |
| Competing edits, provider limits and interrupted writes | [GitHub guarantees](https://github.com/augentic/emery/issues/588), [single issue](https://github.com/augentic/emery/issues/589), [parent and children](https://github.com/augentic/emery/issues/590) |
| Order exports and tariff examples | [Local journeys](https://github.com/augentic/emery/issues/587), [equivalence across stores](https://github.com/augentic/emery/issues/592) |

For changes to the records themselves, see [the system specification issues](0006-system-specification.md#issues-to-review).
