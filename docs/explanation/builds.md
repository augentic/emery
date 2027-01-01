# Building and verifying a proposal

This page explains how `emery build` turns the proposal a review of a numbered [change](../reference/cli/change.md) approved into code, and how that code is verified without the verifier changing what it judges. It is for developers and adapter authors who want to know what a target adapter is asked to do and why the engine, not the adapter, decides whether a build passed.

## Contents

- [From proposal to assignment](#from-proposal-to-assignment)
  - [Operations carry the old record](#operations-carry-the-old-record)
  - [Kept records](#kept-records)
  - [Contract edits reach their consumers](#contract-edits-reach-their-consumers)
  - [Later milestones](#later-milestones)
- [Build, commit, then verify the commit](#build-commit-then-verify-the-commit)
  - [Where the build runs](#where-the-build-runs)
  - [The candidate](#the-candidate)
  - [Why the verification cannot change the tree](#why-the-verification-cannot-change-the-tree)
  - [Repairing a failed verdict](#repairing-a-failed-verdict)
- [Who decides the verdict](#who-decides-the-verdict)
  - [Code first, then a model's reading](#code-first-then-a-models-reading)
  - [Evidence of conformance](#evidence-of-conformance)
  - [Recorded examples](#recorded-examples)
- [Publishing the verified commit](#publishing-the-verified-commit)
- [See also](#see-also)

---

## From proposal to assignment

A proposal is a whole [system specification](../glossary.md#system-specification): the change a build names, resolved against what is current. Its change list — each requirement, decision, and contract it adds, changes, or retires, by ID — is derived against the specification at that commit, and is the same list [`emery show change`](../reference/cli/show.md) reviews.

A build hands the target adapter that list as an **assignment**. The work is the operations. The proposed specification — requirements, decisions, and contracts — comes whole beside them, but only as reference: an adapter never has to infer what to do by comparing two specifications, and never parses Markdown to find a requirement's scenarios.

A build applies the change list only to the base it was derived from, and only for the proposal ID a reviewer approved. If the change or the target moved since that review, the change resolves to another ID and the build refuses it (`proposal-stale`) before any adapter loads.

### Operations carry the old record

An operation names a record by ID. A change or a retirement also carries the record as the base held it. The record as the proposal holds it is in the proposed specification, under the same ID, so every fact crosses the contract once.

The old record matters most for a retirement. A retired requirement is absent from the proposed specification. Its old statement and scenarios are the only place an adapter can learn what to remove — for example, the CSV download of an export the proposal withdraws. A verification judges a retirement by those same old scenarios.

### Kept records

A change can break a requirement it does not touch. So every build **keeps** each requirement the change list leaves alone: the build is told to keep it standing, and the verification judges it too, with a replay of each of its [recorded examples](#recorded-examples). Without a definition edit, a kept requirement is judged once as a whole, and checks of its scenarios answer that as well.

The first build of a target that already holds a specification has never been verified against it, so it also keeps every decision and contract the change list leaves alone. A later build keeps a decision only where a definition contract changes, as below, and keeps no contract: an example is replayed through the requirement it names.

### Contract edits reach their consumers

A contract names the requirements it applies to; they never name it. Raising a delivery tariff from 500 to 525 pence edits one contract and no requirement, yet quotation, charge and refund must all use the new price.

So on any build whose proposal adds, changes, or retires a definition contract, the verification judges more, though no operation names it:

- every kept requirement, scenario by scenario, by its `SCN-NNN`.
- every decision, kept and judged. A decision names no requirement, so Emery cannot tell which ones a contract touches, and judges them all.

A scenario of a requirement in the proposed scope of an added or changed contract is judged **against** that contract: its check must name the contract. A requirement that left the contract's scope, or one under a retired contract, is judged on its own scenarios, as the proposal now states them, never against the withdrawn definition.

These judgements apply to a first build too. Without a definition edit, a build judges each kept requirement once as a whole, and a first build judges its kept decisions not at all.

A [recorded example](#recorded-examples) is a contract too, but no definition. Adding, changing, or retiring one keeps no decision, judges no scenario against it, and does not change what its requirement's ordinary checks are: an untouched requirement is judged as every kept one is, and one the proposal adds or changes scenario by scenario.

### Later milestones

A [milestone](../glossary.md#milestone) is built like any change, so each later milestone keeps every requirement the earlier ones delivered, and replays each of their recorded examples. A candidate that breaks an earlier milestone's requirement is refused, though its own tests pass. A milestone that widens a definition contract an earlier one delivered changes that contract, even when the definition's content is the same, so its verification judges every kept requirement scenario by scenario, each consumer of the contract against it, and every decision.

---

## Build, commit, then verify the commit

A build puts two tasks to the adapter: `build`, then `verify(assignment)`. Between them Emery commits what the build left, with the proposed specification, as a private **candidate**, and the verification judges a clean copy of that exact commit.

### Where the build runs

Each run claims a tree of its own under `.emery/vcs/worktrees/`, named `<target>.<n>` for the lowest `n` nothing stands at. The claim is one directory creation, so two runs never share a tree, and a tree an earlier or a concurrent run holds is never removed to make room. A run removes only the tree it claimed.

The build runs in a working copy of the target's repository, cut there at the commit the proposal was drafted over. The operator's checkout is never touched.

A new target is built the same way. `emery change` started its repository with a first commit holding an empty specification, and the build's working copy is cut at that commit. Before the build, the adapter initialises the copy with its layout. That happens only for a new target: a repository Emery keeps, with no result branch, whose specification holds no record. A first build over a specification already committed there is not initialised. A build never creates a repository; a project checkout with no commit is refused (`checkout-uncommitted`), as `emery change` refuses it.

What the build changed is read as Git's pending changes against the commit the tree was cut at. So after every task the engine checks that the tree still stands on that commit. An adapter whose shell made or moved commits there is refused before its changes are read against another commit.

Before anything is committed, what the build changed is held to two gates: nothing under `spec/`, which only the engine writes (`spec-rewritten`), and no credential (`secret-detected`).

### The candidate

Once the build's changes pass the gates, Emery writes the proposed `spec/spec.json`, `spec/design.json` and `spec/contracts.json` beside them, byte for byte as proposed, and holds the three documents to the secret gate too, since source text reaches them. The proposed documents are already checked before any adapter loads, so a credential in the proposal is refused without spending a build; the check after writing them is a safety net. Building again refuses the same documents, so the fix is in the sources, a refined change, and a fresh review. It then commits everything pending as one commit, `Build proposal <id>`, whose parent is the proposal's base. That commit is the candidate:

- Committing the candidate does not move a branch. The operator's checkout is never touched.
- Its objects land in the target's repository (the operator's own for `repository = "."`), a new target's included. Until publication no result branch points to the candidate; if abandoned, Git can eventually prune it.
- A file Git ignores is no part of it. Build output the build left beside its code is not carried, so a check cannot pass on a file no commit would hold.

Each verification attempt gets a fresh working copy of the same commit. Before lending it, Emery compares the three documents in that copy with the proposed documents, byte for byte. If any is missing or differs, the adapter never runs, as when the repository's attributes convert a document at checkout. The three documents are tracked from a target's first commit, so an ignore rule cannot leave them out. This checks the files as checked out; the version-control capability does not expose raw Git blobs.

If verification times out or fails upstream, Emery removes the attempt's copy before trying once more. Ignored caches and untracked test output from the first attempt do not reach the second. Neither attempt rebuilds or commits anything.

A verdict that does not pass is repaired once in the same run, as [below](#repairing-a-failed-verdict). Every candidate is a child of the base, and a verdict applies only to the commit it judged.

### Why the verification cannot change the tree

A verifier that can repair what it judges can make any tree pass. So the verification turn carries no tool that writes the tree, and the engine checks the tree itself rather than trusting the turn or the commands the adapter's code ran:

- The verification starts from a clean copy of the candidate, with nothing pending.
- Afterwards, any change Git reports to a path the candidate tracks — its bytes, a file swapped for a link, its mode, its removal — refuses the verdict, whatever it said (`verify-failed`).
- A new file the checks wrote — build output, coverage reports — is their own output. It is never read, and is discarded with the tree.
- A file Git ignores is no part of what a commit would carry, so the verification's ignored files are not compared.

A needed repair is the build's to make. A verification that finds one reports the check as failed.

Two gaps remain, both needing the model backend or the version-control capability:

- A file edited and restored within the same verification turn is not detected. Closing it needs a read-only shell, recorded as hardening for publication.
- A file's mode is not read: the engine runs as a WebAssembly guest, whose filesystem shows no permission bits. A mode change during the verification is caught, since Git reports it against the candidate. The mode a build gives a file is committed as Git sees it, but a [repair](#repairing-a-failed-verdict) does not carry it: a file the failed build made executable is not executable in the repair's tree.

### Repairing a failed verdict

A verdict that does not pass sends the work back to the build, once. The verification cannot repair what it judges, so a repair is a new build and a new candidate:

1. Emery reads every path the first build changed from the failed candidate's verification copy, then removes the copy. Its build's tree went once the candidate was committed. The copy is a checkout of the candidate, so each file's bytes are as the candidate holds them, not as the build wrote them.
2. A fresh tree is claimed and cut at the base, as the first was. Emery writes those paths into it: each file's bytes, each link as a link, and each deletion as a deletion. Nothing under `spec/` is among them, nor any file Git ignores or the verification wrote. A new target is not initialised again; what its initialisation scaffolded is among those paths.
3. The adapter builds again (`build`), handed the verdict's failures: each check that failed or was skipped, and each record, or scenario of one, no check judged. The SDK lists them in the build's brief.
4. What the repair left passes the same gates, and is committed as a second candidate, again a child of the base. Its message carries `Emery-Attempt: 2`, so it is a distinct commit even when its files match the first.
5. A clean copy of the second candidate is verified as the first was. A pass publishes it. Another failed verdict is `verify-failed`: the message lists that verdict's failures, names the second candidate and the one it repaired, and leaves the second copy for inspection. Any other error in the repair names the candidate it repaired and lists why that candidate's verdict did not pass, since its copy is gone.

The failed candidate is never published and never built on, since publishing a commit over it would publish it too. Only a verdict that does not pass is repaired. A changed tree, a `spec/` write, a credential, or a copy missing the proposed documents ends the run as before. A build or verification that fails upstream is still retried once within its attempt; that retry is not a repair. Running `emery build` again after a second failure builds from the base.

---

## Who decides the verdict

A verdict is one result per check: the record it judges, the scenario's ID (`SCN-NNN`) for a requirement check, the contracts it shows that requirement honours, the command, how it ended (`passed`, `failed`, `skipped`, or `unsupported`), who decided it (`provenance`), and the tail of its output. It carries no pass or fail of its own.

The engine decides it. A verdict passes only when every check passed, and every record the assignment needs judged has a check:

- each scenario of a requirement the proposal adds or changes;
- each requirement it retires, as a whole;
- each decision and each definition contract it adds or changes;
- each kept requirement: scenario by scenario where the proposal edits a definition, else as a whole;
- each kept decision where the proposal edits a definition. Otherwise a kept decision is kept standing, but needs no check of its own;
- one replay of each recorded example of a requirement added, changed, or kept.

A scenario judged against a contract needs a check that names that contract. The one exception to "every check passed" is below.

A missing result is a failure, never a correction sent back to the model. Asking the model for a result it did not report would push it to invent one. The SDK sends a correction only for a malformed result, such as a check naming a record outside the assignment or a scenario the record does not hold.

### Code first, then a model's reading

The SDK builds the verdict in three steps, and marks who decided each check:

1. **The adapter's code decides what it can.** It runs its toolchain through the host, as a build can, in the clean copy the verification is lent, and records each result from the command's real exit status and output. A rule over the tree can decide a check too. These checks are marked `code`.
2. **Code replays each recorded example** the assignment needs: the adapter starts the candidate from the example's state and sends its request or message, and the SDK compares what followed with the example ([Recorded examples](#recorded-examples)). Replays are marked `code`.
3. **A model reads what is left.** Each record or scenario no code check judges goes to one verify turn, whose brief lists those alone. Its checks are marked `model`. A model never answers a replay, and never answers what code decided: a reading that judges a decided record, even through one of several contracts, is sent back. Nor does it answer anything else: a check that judges nothing the brief lists is sent back too, even of a record the assignment holds, such as a decision it retires. Where code decides everything, no turn runs.

A failed check code decided stands. The model is never asked for a second opinion, and the failure goes to the bounded [repair](#repairing-a-failed-verdict).

Provenance records who decided a check, not proof that a command ran. The host runs the adapter's commands inside the same sandbox a model's worker gets, and the adapter's code, not a model, records what they answered. The engine does not tie an exit status to a check itself.

### Evidence of conformance

A check that the tariff table is in the tree shows nothing about prices. Conformance is shown through behaviour: a check of each scenario a contract governs, naming the contract, whose expectation comes from the definition and the scenario. For the tariff, a quotation check expects 525 because the contract says so, not because the code answers it. The SDK's verification brief asks for exactly this. Emery enforces which checks exist and name which contracts; whether an expectation is independent of the code is the adapter's to keep.

So the verdict fails for each consumer scenario with no check, a check naming no contract, or a check that failed, was skipped, or is `unsupported`. A passing check of the contract alone is not enough. One check may name several contracts when it shows all of them hold.

An adapter may not be able to test a definition itself, such as the layout of a table. It then reports the contract's own check `unsupported`, naming in the output what it cannot check. That check passes only when its output names something, at least one scenario is judged against the contract, and each such scenario has a passing check naming it. Otherwise it fails like a skipped check, and the repair build is handed it.

Emery never rewrites a scenario to fit a contract. A scenario that still promises the old price of £5.00 contradicts the new tariff: its check fails, naming both, and the operator refines the change.

### Recorded examples

A build writes the tests that judge it, so a build that misreads a requirement can write a test that agrees with it. In order export, a test can agree with a wrong count. A recorded example fixes the expected outcome before any build: one request or delivered message, the state before it with any upstream replies the service receives, and the reply, stored records, and messages that must follow. A source states it, as a client agrees it or as the service being replaced answered it, or the operator adds it to an open change from a file of captured requests, with no model turn ([example files](../reference/adapters.md#example-files)).

An example is a [contract](../glossary.md#system-specification) whose content is exactly one fence with the info string `emery-example/1` holding the example as JSON ([format](../reference/adapters.md#recorded-examples)). It names exactly one requirement, and its `CON-NNN` is its name. It is authored, ranked, reviewed and retired as any contract is, and lives in `spec/contracts.json`, which a build cannot write (`spec-rewritten`). Content that starts a fence with `emery-example` but is not a valid example is refused, by `emery change` with `proposal-unresolved` and in a committed specification with `spec-malformed`. Examples are optional; a requirement may carry any number.

Each example of a requirement the assignment adds, changes, or keeps is replayed once. Its check names the requirement as `obligation` and the example as `example`, with no scenario and no contracts. The two kinds of check stay apart:

- A replay judges its example alone. It never stands for a scenario or whole-requirement check, so a kept requirement whose only check is its replay still has no check of its own.
- No other check stands for a replay. A check that cites an example among its `contracts`, names one as its `obligation`, or replays one with a scenario, contracts, or another requirement is a malformed result the SDK sends back.
- A replay that fails, is skipped, is `unsupported`, or is missing fails the verdict, naming it as `` `REQ-002` example `CON-001` ``.
- A replay marked `model` fails the verdict whatever its status: a replay counts only as the adapter's code observed it.

The SDK compares what a replay observed with its example in code (`Example::mismatches`): the status, each header the example names (names case-insensitively, values exactly), the JSON body where the example names one, an explicit `null` included, each record it names, and the exact ordered list of messages where it lists them. Each mismatch is named in the check's output, such as `response body: expected {"orderCount":2}, observed {"orderCount":1}`. A replay the adapter could not run is `skipped` with its reason, and one it did not observe at all is `skipped` too, never a guessed pass.

An untouched example is replayed on every build, through its requirement, which every build judges. A retired example is not replayed; a requirement the proposal retires is judged as a whole, as before.

So a verdict's checks rest on three kinds of evidence:

- A replay's expectation comes from a source and stands under `spec/`, where the build cannot change it.
- A scenario check rests on a command the adapter's code ran, such as the build's own tests, or on the verifying model's reading of the code.
- A decision's check is usually the verifying model's reading of the code.

Each check's `provenance` says which: `code` where the adapter's code decided it, `model` where a model read it.

Only the first kind is an expectation the builder did not write, so both reports name the requirements that lack it, as [unproven](../glossary.md#unproven):

- The review of a change (`emery show change`) lists each proposed requirement no recorded example names, read from the proposal before anything is built.
- A published build (`emery build`) lists each requirement it judged with no passing replay the adapter's code decided, read from the checks of the verdict that published it. Since a verdict passes only when each example of a judged requirement has such a replay, the two lists agree for one proposal.

A retired requirement is in neither list, and a scenario check naming a definition contract does not take a requirement off it: its expectation comes from the specification, but the build still wrote the test. The list refuses nothing. A service whose specification was read from its source code starts with no examples, so refusing would stop its first build.

---

## Publishing the verified commit

After a pass, Emery makes one conditional move of the local result branch from its verification copy. Git creates the branch only if it was expected to be absent, or advances it only from the expected tip. If another writer got there first, Emery reports where the branch stands and leaves its own candidate for inspection. Nothing is pushed, and the operator's checkout stays where it was.

Publication needs no second commit. Just before it, Emery reads the change again: if another run edited or abandoned it while it was built, nothing is published (`change-moved`). Emery then completes the change at the version the build read, recording the proposal and the commit; a change another run edited or abandoned meanwhile is never overwritten, and the run says so (`change-moved`). The `github` store cannot refuse a write that lands over another, so an edit in the instant after its last read is found in the issue's history and named instead (`change-overwritten`). The next `emery change` starts from the published result. A completed change is closed: it never changes again, and building it again only reports its delivery.

The branch move and the completion are separate writes, to Git and to the change store, so a run can stop between them. The candidate therefore carries its own receipt, committed before verification and so before the branch can move. Its trailers name the proposal (`Emery-Proposal`), the change store (`Emery-Store`), the change number (`Emery-Change`) and the digest of the change version built (`Emery-Request`). A failed candidate carries one too, but never reaches the result branch, so only a candidate on that branch is evidence of a delivery. The receipt travels with the repository: a machine that cannot see the branch cannot prove the delivery.

### Retrying after publication

Running the same build again after such a stop finishes the delivery instead of building twice. Resolving the change again cannot recognise it, since what is current now holds the delivery itself, and later builds may have moved the branch further. So the retry reads Git first. It walks the result branch's history, through every parent, for a commit whose receipt names the change. A receipt alone proves nothing: Emery recomputes the proposal ID from that commit's first parent and its `spec/`, and the commit counts only if that ID is the one its receipt names. A rebased copy of a candidate has another parent, so it never matches, and the run stops rather than guess.

Once the delivery is proven, the retry writes only to the change store. It completes the change if it is still the version the receipt names, judged by the request's digest, so regrouped work items count as an edit. It never closes a newer edit, an abandonment or another delivery, and it never loads an adapter. Only the proposal ID the delivery names can claim it. See [Retrying a published change](../reference/cli/build.md#retrying-a-published-change) for each outcome.

---

## See also

- [`emery build`](../reference/cli/build.md) — the command's options, output, and error codes.
- [Specification lifecycle](revision-lifecycle.md) — what is current for a target, and how changes are saved, reviewed, and approved.
- [Security, sandboxing, and gates](security-and-sandbox.md) — worker grants, the kernel sandbox, `spec-rewritten`, and `secret-detected`.
- [Author a custom adapter](../how-to/author-an-adapter.md) — writing the build and verify prompts.
