# RFC 0008: Directed delivery across small models and coding agents

**An idea on the whiteboard, not a released mode.** It supersedes RFC 0004 and RFC 0007, and builds on [RFC 0005: Change-driven delivery](archive/0005-change-driven-delivery.md) and [RFC 0006: The system specification](archive/0006-system-specification.md), which are built and archived.

**Keep code in charge of state, structure and receipts. Give each turn to the smallest model that can answer it. Stay on Omnia while it gives more than it costs.**

Emery mines sources into a [system specification](../docs/glossary.md#system-specification), organises it into steps that can be built, builds each approved [proposal](../docs/glossary.md#proposal) in a working copy of its own, and judges the exact candidate commit before [`emery/<target>`](../docs/glossary.md#result-branch) moves.

One engine should serve three settings without changing what counts as evidence or approval:

- **Standalone.** The `emery` binary puts each **judgment turn**, one bounded question, to a small local model. It puts each **build turn**, work in a lent tree, to a small model in steps or to a coding agent reached over the Agent Client Protocol (ACP).
- **Hosted.** Inside a coding agent such as Delta or Claude Code, the [agent plugin](../plugins/emery/README.md) runs the same binary and lends it the host's model access.
- **Served.** The same engine runs behind a web service. Omnia makes this experiment cheap, which is one reason to stay on it.

No setting makes a chat transcript part of the specification, and none lets a builder judge its own work.

## What a working delivery model looks like

We will know Emery's delivery model works when we can:

1. Extract behaviour and recorded traffic from an existing service into a specification that names no technology.
2. Partition a large specification into an ordered plan, or author one change to an existing system, and review the exact proposal it resolves to.
3. Deliver the change and show from a clean commit that the new behaviour holds and nothing else has broken.
4. Repeat the run, measure what a small model lands unaided and what goes to a coding agent, and trace each failure to extraction, reconciliation, planning, scaffolding, the build or verification.

## Why Emery exists: the ARTEX analog

A general-purpose coding agent can already read a legacy repository, draft requirements, write code and run tests. An agent with a shell can likewise run `nmap` and `curl` to scan for vulnerabilities.

[ARTEX](https://github.com/BaaRai/ARTEX) exists because an undirected agent scans poorly: it floods its context with raw output, samples unevenly, drifts across runs, and reports findings nothing backs. ARTEX puts a deterministic layer around the model and gets far better results from the same model, a self-hosted one included.

Emery applies that principle to analysis and builds. Test two hypotheses separately:

1. **Direction improves delivery.** With the same capable model, code before, around and after each turn delivers correct behaviour more completely and repeatably than an undirected agent.
2. **Direction lets a smaller model do the work.** Keep Emery, the tasks and the independent checks fixed. Give judgment turns and small build steps to a local model, and pass on only what fails. Measure how much lands unaided and at what cost.

| Harness layer | ARTEX (offensive security) | Emery analysis (`change`) | Emery builds (`build`) |
| --- | --- | --- | --- |
| **1. Enumeration before inference** | Parsers ingest raw scanner output into an asset graph, so noise never reaches the prompt. | The adapter's code reads the manifest, the bootstrap and every registration, and derives each surface's stem, trigger and reach. A recorded example is imported with no turn. | The engine derives the change list and the records to keep. The target adapter lays the skeleton before the turn. |
| **2. Bounded, directed turns** | Narrow worker intents run within a frozen scope, budgets and loop brakes. | One judgment turn per [seam](../docs/glossary.md#seam) and per [brief](../docs/glossary.md#turn-and-brief), with no shell and no write tool. | One build turn per marker for a small model, or one session in the lent tree for a coding agent. |
| **3. State outside the conversation** | Asset and exploration graphs survive sessions; scope freezes at approval. | The three documents under `spec/`, reconciled by record ID and authority rank; numbered [change requests](../docs/glossary.md#change-request); one approved proposal ID. | One candidate commit over the base, holding code, tests and the proposed specification, published only on a pass. |
| **4. A receipt the model did not write** | A server-side gate binds every finding to captured HTTP traffic. | Cited lines, stems and technology names are checked in code. A conflict at the top rank saves nothing. | Gates over what the build wrote, a verification of a clean copy, and replays compared in code. The engine decides the [verdict](../docs/glossary.md#verdict). |

### What the evidence says

The [order-export](https://github.com/augentic/emery-adapters/issues/262) and [express-orders](https://github.com/augentic/emery-adapters/issues/269) pilots and the earlier [evaluation cards](https://github.com/augentic/emery-adapters/tree/3162c0321a6813015adfa448d261196b68d05144/evals/cards) set four constraints this design keeps:

- **Moving work into the adapter moves the result.** A build of express-orders passed 102 of 102 of its own checks and 10 of 57 requests recorded from the service it replaced. Four rounds each moved one class of failure from the model into Rust. The best run reached 51 of 57 ([scenario oracle](https://github.com/augentic/emery-adapters/blob/3162c0321a6813015adfa448d261196b68d05144/evals/cards/scenarios.md)).
- **A build's own tests are not a receipt.** In the first live order-export round, three of four deliberately wrong builds had passing tests that asserted the wrong outcome ([order-export](https://github.com/augentic/emery-adapters/blob/3162c0321a6813015adfa448d261196b68d05144/evals/cards/order-export.md)). A [recorded example](../docs/explanation/builds.md#recorded-examples) fixes the expectation where the builder cannot change it.
- **A small model needs small steps and the compiler's answer.** An untrained small model built a five-scenario part twice and nothing larger. Feeding the toolchain's output back stopped every bad merge and repaired only the small part ([Round M](https://github.com/augentic/emery-adapters/blob/e8069e47047bddfcfa7bb2c8e4d1a975f5774fe3/evals/cards/omnia.md#round-m--the-gate-sees-the-compiler)). One commit per proposal must not mean one prompt per build.
- **Analysis is exact for surfaces and a band for requirements.** Surfaces, stems and triggers held exactly on every arm. Requirement recall on one component varied from 29 to 35 of 36 over six runs ([card protocol](https://github.com/augentic/emery-adapters/blob/3162c0321a6813015adfa448d261196b68d05144/evals/cards/README.md#protocol)).

## Stay on Omnia, and say when to leave

Emery's engine is a `wasm32-wasip3` guest that an Omnia runtime drives as a command. An earlier draft of this RFC moved the engine to a native binary. It gave three reasons, and two do not hold:

- **A process waiting on a turn.** A native engine awaiting a model holds a live process just as the guest does. What frees the process is a build that can stop and resume from disk, and a guest can do that too.
- **Sandboxes inside a host agent.** [#645](https://github.com/augentic/emery/issues/645) traces this to backends that each start a kernel sandbox at startup. A native engine would confine Git, model workers and the toolchain the same way.
- **Friction at the guest boundary.** This one is real, and is priced below.

### What Omnia gives

- **One engine, several shapes.** Every verb is registered on Omnia's transport-neutral handlers ([`router`](../crates/cli/src/lib.rs)), which serve a command line, HTTP and messaging alike. A [deployment profile](../docs/reference/deployment-profiles.md#host-capability-bindings) swaps storage, version control and model backends without changing an engine crate. The CLI and a web service are then two profiles of one component.
- **Typed adapter calls.** One binding generation gives the engine its typed call and the adapter its export ([`bindings.rs`](../crates/adapter/src/source/bindings.rs)). Omnia relays the call by adapter ID, holds the caller to its grants, lends the working copy for that one call, and runs it on a fresh instance. Its loader keeps the store, the registry route and the digest pin.
- **Invariants the runtime holds.** No guest holds a host path, a credential or a Git process. The engine writes only beneath the project mount, and every adapter reads it. A native engine would keep these by convention.
- **Backends, not branches.** A model, a version control system or a store is a host backend. The steps below add backends, and neither the engine nor an adapter branches on them.

### What it costs

| Cost today | Remedy that keeps Omnia |
| --- | --- |
| The engine is built a second time for `wasm32-wasip3` in `build.rs`, and precompiled for release. | None. Measure it. |
| Emery's own change store crosses a WIT interface, `emery:change`. | None. It is what lets a profile swap the store. |
| A guest's filesystem shows no file modes, so a [repair](../docs/explanation/builds.md#why-the-verification-cannot-change-the-tree) loses an executable bit. | Copy the repair's paths through the version-control capability. |
| Every backend connects at startup, so a refused sandbox stops even `--version` (#645). | Connect a backend at its first use, as #645 proposes. |
| A gap in a capability needs a change in two repositories. | None. |

### When to leave

Staying is a bet, not a rule. Record in an issue each case where the guest boundary blocks or bends a feature, with what it cost. Revisit the decision when any of these holds:

1. Emery needs a capability that Omnia could host only by learning about Emery.
2. The second build and the WIT layers cost more engineer time than a limit agreed before measuring.
3. The served experiment ends with no deployment anyone runs. Portability is then worth nothing here.
4. Fixes Emery needs keep waiting on Omnia releases.

If Emery leaves, it keeps its adapters and keeps Omnia as a library for the loader, grants, lends and backends. That move has known costs:

- Omnia has no way yet for a caller outside a guest to lend a directory to one call.
- The host needs its own bindings to call an adapter with types, kept in step with the adapter's.
- The root suites drive the engine guest through Omnia's test host, and need a new harness.

Calling adapters through bare Wasmtime would mean rewriting the loader, the grants and the toolchain host. It is not an option.

## Change one thing at a time

Each step below delivers one setting. The first three change no contract: the engine guest and every released adapter run as they are.

![The engine guest and its adapters run on Omnia and reach Git, storage and the toolchain through host capabilities. Every turn goes through omnia:model, which routes it by the model it names: judgment turns to a small local model or the agent host, build turns to a small model in steps, a coding agent or the host's worker.](0008-architecture.svg)

### 1. Route each turn by the model it names

| | Judgment turn | Build turn |
| --- | --- | --- |
| **Asked for** | A survey, a seam's claims, grouping, scenarios, decisions, contracts | An [assignment](../docs/glossary.md#assignment), or one marker of it, in a lent tree |
| **Reach** | The seam's files, read-only. No shell and no write tool. | The lent tree, the toolchain and the adapter's grants |
| **Held to** | A schema and findings in code, each round | Gates over the tree afterwards, then the verdict on a clean copy |
| **Fits** | A small local model | A small model in steps, or a coding agent |

A turn already names its model, and the host hands that name to its backend. Today [`src/main.rs`](../src/main.rs) connects one backend for the whole run. Instead:

- The engine and the SDK name `judge` for a judgment turn and `build` for a build turn.
- The runtime connects one backend per name and routes each request to it. A backend reads any name but `default` as its provider's model, so the router hands each backend `default`.
- An adapter built against an earlier SDK names no model. Its turns arrive as `default`, which a profile must still serve.

### 2. A coding agent as a build backend

A backend already supervises a worker process over a protocol: `omnia-cursor` runs its bridge that way. An ACP backend does the same for an agent such as `claude-agent-acp` or `codex-acp`:

- It opens a fresh session for each build turn, rooted at the lent working copy, so no earlier conversation reaches the build.
- It serves the turn's tools to the agent over that session: the adapter's documents and the check of the report.
- It answers each permission request from the lend. A path beneath the tree is allowed. `spec/`, `.git/` and anything outside are refused.
- It closes the session before the turn returns its report.

The agent edits with its own tools, not `write_files`, and it cannot run inside Emery's kernel sandbox. [What a builder is not trusted with](#what-a-builder-is-not-trusted-with) covers both. Standalone execution needs nothing more than these two steps.

### 3. Hosted authoring

An engineer signed in to a coding agent should author a change without giving Emery another model credential. A colleague should review it from a terminal and build it without the agent, the conversation or the original model. Given the same saved change and base, both see the same proposal ID.

A hosted backend answers judgment turns with the host's model:

- The plugin starts `emery change`, and the process offers its pending turns through a tool interface such as the Model Context Protocol. The call that starts the run returns control to the agent.
- The plugin hands each turn to an isolated worker: that turn's instructions, input, schema and tools, and nothing of the parent conversation.
- An answer is checked as any backend's is. Findings go back to the same worker, within the turn's budget.
- Each call is bound to its session, turn and round. A stale or duplicate answer is rejected. Cancellation, a timeout or a lost session ends the run, and nothing partial is saved.
- A host that cannot restrict a worker is refused.

The process lives for the run. A `change` over repository sources puts its turns in four waves (survey, extraction, grouping, drafting), several at once, so the parent conversation cannot relay them a file at a time. Where the profile names a local model for `judge`, hosted authoring uses it and needs none of this.

Nothing hosted starts in a host that sandboxes its terminal until #645 is settled: both the startup failure and whether Emery may run without its own sandbox inside a host's. This RFC does not decide it.

### 4. Hosted builds: take the turn out of the target adapter

A host's worker can build only between two Emery processes: one that prepares the tree and one that judges it. A target adapter's `build` task holds the turn inside one call, so this step changes the contract.

`emery build` gains three steps. The names are placeholders:

- **Prepare** resolves the change, checks the approved proposal ID, claims the tree, and has the adapter lay its skeleton.
- **Check** holds the tree to the adapter's rules and its toolchain. The worker calls it while it edits.
- **Finish** runs the gates, commits the candidate, verifies a clean copy, publishes and completes the change.

Every rule of a build holds at the step that owns it. A finish whose change no longer resolves to the approved proposal is `proposal-stale`. Do not hand the assignment to the parent agent: the worker is confined to the lent tree, or the build is refused.

The adapter answers in code and exports its prompts and grants. The build turn, and the reading of whatever checks code left, become the engine's:

```wit
record target-metadata {
  emery-version: option<string>,
  /// What a build's worker and the toolchain reach beyond the lent tree.
  grants: list<grant>,
  /// `build.md`, `verify.md` and their references.
  prose: list<doc>,
}

variant task {
  init,
  /// Lay the skeleton for the assignment.
  scaffold(assignment),
  /// Hold the tree to the layout's rules and the toolchain.
  check(report),
  /// Run the checks and replays code can, over a clean copy of the candidate.
  verify(assignment),
}

variant outcome {
  initialised,
  scaffolded(scaffold),
  checked(list<string>),
  verified(decided),
}

run: async func(id: adapter-id, workspace: string, task: task) -> result<outcome, error>;
```

This has a cost. `scaffold` and `decided` are SDK types today, free to change with an adapter release. As WIT records they bind every engine version to every adapter version. The SDK's build and verify turns ([`target.rs`](../crates/sdk/src/target.rs)) move into the engine. Take this step when hosted builds are wanted, and after #645.

### 5. Source adapters keep their turns

Splitting the source axis the same way would put seams, surfaces and survey facts into the contract. No setting above needs it: a source adapter's turns already reach whichever backend the profile names. Leave it until something does, such as a `change` that must stop and resume across processes.

## What a builder is not trusted with

Today a build's worker writes through two guarded tools, inside the [kernel sandbox](../docs/explanation/security-and-sandbox.md#3-kernel-confinement-for-model-workers). A coding agent or a host's worker does neither. Treat either as the author of a candidate and nothing more.

- **Markers live in the file.** A scaffold's marker is a key that `edit_files` resolves to a block. The Omnia adapter already writes each key into its block, in a `todo!`. Make that a rule of every scaffold, so any editor can find a marker.
- **Guards are checked after the turn.** No scaffolded file is deleted and every token it must keep is present. The tree is held to that after the turn, beside `spec-rewritten` and `secret-detected`.
- **Git reads what the builder wrote.** `omnia-git` runs Git inside a kernel boundary held to the guest's mounts. It reads a working copy through the Git folder it recorded, never through the `.git` file a builder could rewrite. Keep both.
- **Emery does not confine an agent.** An ACP agent needs its own home directory for credentials and sessions, so it cannot run in a sandbox that replaces `HOME`. Naming an agent for `build` is the operator's choice to accept that, for build turns alone. Permission answers bound what the agent asks for. They are not a sandbox.
- **The verdict comes from a clean copy.** Emery commits the build with the proposed specification, and the adapter verifies a fresh copy of that commit under its grants, in the sandbox. A tracked change refuses the verdict.
- **The builder cannot write the expectation.** A recorded example stands under `spec/` before the build starts. Code observes each replay and compares it; a model never answers one. Every build judges untouched requirements too, and a failed verdict is repaired once, from the base.

## Organising a specification into plans

![Sources and captured examples become claims, a reconciled change and a milestone plan. One approved proposal is built in a lent tree, held to gates, committed and verified on a clean copy. Only a passing verdict publishes.](0008-pipeline.svg)

One change resolves to one proposal and one build. That suits an amendment. It does not suit a mined service of 40 to 100 requirements, where one failed requirement publishes nothing. Plan at two levels, with no return to an unapproved staging slot.

### Steps inside one build

When a team wants one commit for a large proposal, the build is stepped, not the proposal:

- The SDK takes the scaffold's markers in order, one build turn each.
- After each step the adapter runs its toolchain and feeds the output back ([emery-adapters#265](https://github.com/augentic/emery-adapters/issues/265)). A step that fails is repaired alone.
- Where the profile names two build backends, a step the small model cannot land goes to the coding agent.
- Nothing in the specification, the change or the proposal changes. There is still one candidate, verified whole.

### Milestones across changes

When the work should land as several reviewed commits, one mined change is delivered in ordered milestones. A plan is to its milestones what an Outcome is to its sub-issues, with code holding the order:

- **The mined change is the plan.** It is mined once and saved as an ordinary change, outside `spec/`, and no second record of the plan is stored. Mining again for each milestone would drift: one source gave 81, 62 and 68 changes on three runs ([the fresh round](https://github.com/augentic/emery-adapters/blob/f7beeb095bf744696df34eae35b4aa1df221d7b1/evals/cards/scenarios.md#the-fresh-round)).
- **Code cuts it.** At each review, requirements are grouped by stem and packed to a size the project sets, with no model turn. An earlier engine cut build slices this way ([the slicing card](https://github.com/augentic/emery-adapters/blob/f7beeb095bf744696df34eae35b4aa1df221d7b1/evals/cards/slicing.md)). A model asked to cut under a cap exhausted 5 of 204 turns, each discarding its run. A cut by code held, and at six requirements a step every build turn finished inside 600 seconds.
- **Each milestone is a complete specification.** A contract that covers requirements in two milestones is added with the first's requirements and widened by the second. A widened contract is a changed definition, so that build judges every earlier requirement again, scenario by scenario.
- **A milestone's change is opened after the one before it publishes.** The larger change is then brought up to date by code: delivered records leave it, and their permanent IDs replace placeholders such as `REQ-NEW-1`. No placeholder is left open across changes, and what remains is always an ordinary change.
- **Each milestone is approved on its own.** It is an ordinary change, reviewed and built by proposal ID. Earlier milestones are kept by every later build, with their recorded examples replayed.
- **The change store keeps the link.** A milestone names the change it was opened from, beside the request and outside its digest. In a GitHub store that is the sub-issue link. A work item stays a grouping for people. It has no approval, build or delivery of its own, so it gets no issue.

### What code can add to a plan

A runbook asks an agent to keep a plan's state. Emery's code can hold that state and answer from it:

- **Size before spend.** A review can count what each milestone adds and what its verification must judge, with no model turn, before anything is built.
- **A verdict that outlives the run.** A build prints its checks once, and its receipt names only IDs. Kept with the delivery ([#735](https://github.com/augentic/emery/issues/735)), they let a plan report what was delivered and how it was shown. The time and turns each attempt took would add what it cost, and no issue carries those yet.
- **Overlap before the build.** Two open changes that edit one record meet only when the second is reviewed after the first lands. The store holds both, so a list can name the overlap while both are open.
- **A conflict that holds one milestone.** One conflict at the top rank saves nothing from the whole run, as on three of three runs in one express-orders round. A plan could save the rest and hold only the milestone the conflict falls in. That changes a rule Emery keeps, so it needs its own decision.

## Direct edits, captured examples and adoption

Three things keep Emery off repositories such as its own:

1. **Every edit goes through extraction.** The gate protects the specification: the request's own rules, the document checks, the technology names, the IDs, the secret scan and the review. An author who knows the exact scenario should state it as a checked record edit, with no turn. A recorded example should be imported the same way, from captured traffic, an OpenAPI example or a legacy fixture.
2. **The technology names have no project vocabulary.** [`Lexicon`](../crates/lexicon/src/lib.rs) keeps a legacy stack's products out of the requirements. A product whose subject is a technology, such as a Git tool or a WebAssembly loader, needs its own words allowed: a `[spec] vocabulary` list in `emery.toml`. Decisions should also be able to name the stems they govern, so a contract edit does not judge every decision again.
3. **A target needs a house stack.** Scaffolding matters most for a small model. A coding agent can build in a general repository and still be held to the specification, the clean-copy verdict and the receipt. Start with a generic target adapter that runs the test and lint commands a project names. Add scaffolding and replay to a dedicated adapter where the evidence shows a failure class worth moving into code.

## How to test the delivery model

**Let observed failures decide what moves into code.**

1. Freeze the task, the independent expectations and the pass rule. Pin the engine, the adapters and each model.
2. Compare the service's behaviour with the expected results and Emery's verdict. Trace the first discrepancy to its stage.
3. Change one thing and repeat the same evaluation. Compare all runs, not just the best.

| Stage | What would convince us? |
| --- | --- |
| 1. Two kinds of turn | The order-export journey passes with `judge` on a local model and `build` on the reference model, with no change to an adapter or a contract. |
| 2. Agent build | An ACP agent builds the count amendment. Emery refuses a deliberately wrong build whose own tests pass, one that drops a marker, and one that writes `spec/`. |
| 3. Hosted authoring | An adapter's question and an engine brief both run through the host with no model credential. A rejected answer returns its findings to the same worker. The worker sees neither the earlier discussion nor a tool it was not offered. Standalone review then resolves the same proposal ID. |
| 4. Hosted build | A host's worker builds between prepare and finish. The receipt matches a standalone build's, and a stale approval is refused at finish. |
| 5. Served | The engine guest answers `show spec` and `show change` over HTTP under a second profile, with storage on a remote backend and no change to an engine crate. Then list what `change` and `build` need, starting with the request deadline a command does not have. |
| 6. Independent verification | An independent caller exports CSV and JSON on the first commit, gets only JSON with the right count after the amendment, and agrees with Emery's verdict on wrong builds and on regressions in unchanged behaviour. |
| 7. Scale and planning | Express-orders is mined, planned in milestones and built three times. Results are reported by group for all 57 recorded scenarios, telling a measured failure from an exhausted budget or a check that never ran. |
| 8. Small-model capability | The largest stepped build a pinned local model lands unaided in two of three runs, and what stops the next. |
| 9. Field viability | With adapters already in the store and a local model, another engineer repeats a handoff with external network access blocked throughout ([#533](https://github.com/augentic/emery/issues/533)). |
| 10. Emery on Emery | Emery specifies, builds and verifies one real change to this repository, with a project vocabulary and the generic target adapter. |

Review the Omnia cost issues at each stage against [when to leave](#when-to-leave).

Report routes found, behaviour observed, regressions missed, steps passed from a small model to an agent, hands-on engineer minutes and metered watt-hours per accepted change. Include failed attempts in the cost. Record unmetered remote inference as `[unknown]`.

The roadmap is in Outcome issues. The [Emery board](https://github.com/orgs/augentic/projects/3/views/4) sets the order they are taken up in, which this RFC does not repeat:

- [#432](https://github.com/augentic/emery/issues/432), find the largest change a small local model can deliver.
- [#433](https://github.com/augentic/emery/issues/433), B2B web workflow.
- [#520](https://github.com/augentic/emery/issues/520), deliver Omnia changes verified against recorded examples.
- [#538](https://github.com/augentic/emery/issues/538), on-premises delivery.
- [#564](https://github.com/augentic/emery/issues/564), manage changes through GitHub Issues.
- [#709](https://github.com/augentic/emery/issues/709), build an approved proposal with a coding agent.
- [#710](https://github.com/augentic/emery/issues/710), author a change inside a coding agent.
- [#711](https://github.com/augentic/emery/issues/711), deliver a change to Emery with Emery.
- [#712](https://github.com/augentic/emery/issues/712), deliver a mined specification as milestones.
- [#713](https://github.com/augentic/emery/issues/713), serve the engine as a web service.

The limits that would reopen the choice of runtime are agreed in [#708](https://github.com/augentic/emery/issues/708).

## Open questions

- What limit on build time and engineer time, agreed now, would trigger a move off Omnia?
- A served request is held to a deadline, and a `change` or a `build` runs far longer. Does a service start the work and report it later, or serve reading and review alone?
- Which host can start a worker with only the tools it is handed, and what can the plugin verify before it shares source material?
- Which ACP session options keep an agent's own memory and user instructions out of a build?
- How large is a build step: a marker, a file or a stem? Smaller steps run the toolchain more often.
- Every decision goes with a plan's first milestone, since a decision names no requirement. Should a decision name the stems it governs, so code can place it?
- Is a wider list of requirements, over unchanged content, a change to a definition? Today it is, so a milestone that widens a contract judges every earlier requirement again. The rule stands until the cost is measured.
- When does a GitHub store keep a change's milestones as sub-issues? A first change of 36 requirements nearly fills one issue.
