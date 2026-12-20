# RFC 0004: Directed analysis and house-stack builds with a small language model

**An idea on the whiteboard, not a delivery plan.** Decisions, evidence and the roadmap belong in issues.

## Why Emery exists: the ARTEX analog

A general-purpose coding agent can already do everything Emery does: read a legacy repository, draft requirements, write an Omnia service or a web screen, and run tests. An agent with a shell can likewise run `nmap` and `curl` to scan for vulnerabilities.

[ARTEX](https://github.com/BaaRai/ARTEX) exists because an undirected agent scans poorly: it floods its context with raw scanner output, samples targets unevenly, drifts across runs, and reports findings nothing backs. ARTEX puts a deterministic layer around the model (structured tool ingestion, persistent asset and task graphs, scoped worker turns, and findings bound to captured traffic) and gets far better results from the same model, a self-hosted one included.

Emery applies that principle to client delivery, in analysis and in builds. The hypothesis: **code before, around and after each model turn lets a small, local model do work an undirected agent needs a frontier model for, more completely and with fewer resources.** Three of the four layers below are built on both axes. The fourth, a receipt the model did not write, is built for analysis and not yet for builds.

| Harness layer | ARTEX (offensive security) | Emery analysis adapters (`change`) | Emery build adapters (`build`) |
| --- | --- | --- | --- |
| **1. Enumeration before inference** | Parsers ingest raw scanner output into an asset graph, so noise never reaches the prompt. | The adapter's code parses the source and reads its manifest, bootstrap and every registration. The model names the surfaces among them; code derives each surface's stem, trigger and reach, and refuses an answer that leaves a registration's module unaccounted for. | The engine derives the change list by record ID (`add`, `change`, `retire`). The adapter lays the skeleton before the turn: crates, handlers, registrations, and one test per scenario. |
| **2. Bounded, directed turns** | Narrow worker intents run within a frozen scope, budgets and loop brakes. | One extraction turn per [seam](../docs/glossary.md#seam): the files its surfaces reach, the stems it may emit, the lines its claims may cite. | The model fills marked blocks in guarded files. The toolchain's output reaches it through its own shell today; the adapter feeding it back is proposed. |
| **3. State outside the conversation** | Linked asset and exploration graphs survive sessions; scope freezes at approval. | The [system specification](../docs/glossary.md#system-specification), `spec.json`, `design.json` and `contracts.json`, reconciled by record ID and authority rank; each numbered [change request](../docs/glossary.md#change-request) resolved to one [proposal](../docs/glossary.md#proposal) when it is reviewed. | One candidate commit over the base holding code, tests and the proposed specification, published to [`emery/<target>`](../docs/glossary.md#result-branch) only on a pass. |
| **4. A receipt the model did not write** | A server-side gate binds every finding to captured HTTP traffic. | The claim gate: cited lines must stand in the seam's files, stems and technology names are checked, and a conflict at the top rank saves nothing. | **Not built.** A build's model writes the assertions its verification accepts. Proposed: recorded examples the builder cannot write, replayed against the candidate with no model turn. |

![In one emery change run, each source adapter surveys its source, extracts claims in one bounded model turn per seam and checks them against that seam. The engine reconciles evidence from all seams and sources by record ID and authority rank. It saves one change request holding the affected records. An unresolved conflict stops the run before anything is saved. After a reviewer approves the proposal, the build checks that it was given the same proposal ID; then a target adapter lays the skeleton and a model fills the marked blocks. Only a passing verdict on a clean copy advances the result branch. Proposed: replay recorded examples the builder cannot write, without a model turn.](0004-directed-delivery.svg)

## What the evidence says

Each line is from an eval card in [`augentic/emery-adapters`](https://github.com/augentic/emery-adapters/tree/3162c0321a6813015adfa448d261196b68d05144/evals/cards):

- **Moving work into the adapter moves the result.** A build of the express-orders service passed 102 of 102 of its own checks and 10 of 57 requests recorded from the service it replaced. Four rounds each moved one class of failure from the model into Rust: the number rule, the body extractor and error codes, the gate, the data table. The best run reached 51 of 57; the same arm also gave 10 and 27 ([scenario oracle](https://github.com/augentic/emery-adapters/blob/3162c0321a6813015adfa448d261196b68d05144/evals/cards/scenarios.md)).
- **A build's own tests are not a receipt.** In the one live order-export round, three of four deliberately wrong builds had passing tests that asserted the wrong outcome. They were refused only because that adapter's verification has a model read each assertion ([order-export](https://github.com/augentic/emery-adapters/blob/3162c0321a6813015adfa448d261196b68d05144/evals/cards/order-export.md)).
- **A small model has built one small part.** An untrained small model built a five-scenario part twice and nothing larger: every larger turn failed on an imagined API or a test the compiler refused. Feeding the toolchain's output back stopped every bad merge and repaired only the small part ([Round M](https://github.com/augentic/emery-adapters/blob/e8069e47047bddfcfa7bb2c8e4d1a975f5774fe3/evals/cards/omnia.md#round-m--the-gate-sees-the-compiler)).
- **Analysis is exact for surfaces and a band for requirements.** Surfaces, stems and triggers held or moved exactly on every arm. Requirement recall on one component varied from 29 to 35 of 36 over six runs ([card protocol](https://github.com/augentic/emery-adapters/blob/3162c0321a6813015adfa448d261196b68d05144/evals/cards/README.md#protocol)).

Those rounds built a first build in slices. A build is now one whole assignment, and no card since grades a mid-sized service.

## Two adapter axes, one rule

The engine stays stack-neutral. It owns the system specification (its requirements kept free of technology names by `Lexicon`), reconciliation by authority, the change request and its proposal, the candidate commit, and publication. An adapter belongs in Emery only when its code shrinks the model's job:

- **Analysis adapters (`change`).** Code reads the source first and the model names what code located. A turn inlines up to 64 KiB of its seam's files and reads the rest through a read-only lend. A [trigger](../docs/glossary.md#trigger) is read at the registration, never asked of the model.
- **House-stack target adapters (`build`).** A stack qualifies when its adapter has three properties:

| Property | `emery:omnia` (backend services) | `emery:mui` (operator and B2B web; proposed, held) |
| --- | --- | --- |
| **1. Structure laid in code before the turn** | Built: a crate per stem, handlers, route and topic registrations, one test per scenario, each file guarded with its markers. | The application shell, router, house theme, typed API client and test harness. |
| **2. A closed idiom the toolchain enforces** | Built: Omnia's macros and capability traits, `rustc`, `clippy`, and the adapter's own checks of the tree. | Workflow components (tables, filters, forms, dialogs, role-gated actions); raw stylesheets, inline styles, untyped values and compiler suppressions refused in code. |
| **3. Verification against recorded examples, with no model** | Not built. Today a model runs the toolchain and reports on the tests the build wrote. | In Node, with no browser: the backend's recorded examples replayed against each screen. |

Bespoke visual UI and general-purpose stacks fail the test and stay outside Emery.

## From client sources to a verified handoff

1. **Extract and reconcile behaviour.** [`emery change`](../docs/reference/cli/change.md) extracts claims from legacy code, documentation and operator intent, matching records by ID under authority rank, and saves a numbered change request. A conflict at the top rank, or a scenario no source evidences, stops with `proposal-unresolved` for the client or engineer to settle.
2. **Approve one proposal.** [`emery show change <number>`](../docs/reference/cli/show.md) resolves the change against what is current and prints the complete proposal with its ID ([one review, one delivery](archive/0005-change-driven-delivery.md#one-review-one-delivery)). Pass both the change number and the approved proposal ID to the build. A different proposal or base stops the build before the target adapter loads.
3. **Build inside the rail.** The adapter lays the skeleton and the model fills the marked blocks, through a local backend the standard binary carries ([#542](https://github.com/augentic/emery/issues/542)). The adapter running the toolchain between rounds is a guard before it is a repair ([emery-adapters#265](https://github.com/augentic/emery-adapters/issues/265)); one repair build follows a failed verification ([#480](https://github.com/augentic/emery/issues/480)).
4. **Verify against what the builder did not write.** Emery commits the build with the specification as a candidate and judges a clean copy that cannot be changed. Proposed: a requirement carries recorded examples, a request or a delivered message with what must come back ([#544](https://github.com/augentic/emery/issues/544)); the adapter replays them with no model turn ([#541](https://github.com/augentic/emery/issues/541)), for the requirements a change leaves untouched too ([#526](https://github.com/augentic/emery/issues/526)). Until then a pilot grades its result with a probe outside the build.
5. **Publish locally or finish by hand.** A passing [verdict](../docs/glossary.md#verdict) advances `emery/<target>` and nothing else. A commit an engineer finishes is judged the same way before it becomes current ([#513](https://github.com/augentic/emery/issues/513), held).

In a full-stack engagement the backend's verified contract and its recorded examples become a ranked source, and the fixtures, of the web target.

## Host-agent independent without building a host agent

The CLI and its `--format json` contract are sufficient on their own: an engineer on an air-gapped client machine can author a change, review it and build it from a terminal with no coding-agent session or cloud credential.

Inside Delta, Claude Code, Cursor or Codex, the thin skills in [`plugins/emery`](../plugins/emery/README.md) run those same commands and relay their results verbatim. Emery builds no `acp` editor server, no chat loop and no host-agent-as-builder mode. One risk has been seen: macOS refuses the sandboxes Emery starts inside a host agent's sandbox, so Emery does not start in a Delta agent's terminal ([#645](https://github.com/augentic/emery/issues/645)). The rest of that check waits for the fix ([#521](https://github.com/augentic/emery/issues/521)).

Teams keep change requests locally. [GitHub Issues as a change store](archive/0005-change-driven-delivery.md#how-the-backends-keep-a-change) is built, and the released binary only reads it until its writes are enabled ([#564](https://github.com/augentic/emery/issues/564)). Neither path publishes a board of tasks from an approved proposal.

## Next steps

Each step is steered by the one before it:

1. **Run the adapters on numbered changes** ([emery-adapters#280](https://github.com/augentic/emery-adapters/issues/280)): they are built against an Emery from before `emery change`, and nothing below can run until they follow.
2. **Finish the Omnia HTTP pilot** ([emery-adapters#262](https://github.com/augentic/emery-adapters/issues/262)): the first live round through the Omnia adapter since builds became one assignment.
3. **Grade a mid-sized service** ([emery-adapters#269](https://github.com/augentic/emery-adapters/issues/269)): express-orders against its 57 recorded requests. That number steers the rest.
4. **Build the receipt**: recorded examples in the product ([#544](https://github.com/augentic/emery/issues/544)), then verification with no model turn ([#541](https://github.com/augentic/emery/issues/541)), then untouched requirements re-checked ([#526](https://github.com/augentic/emery/issues/526)).
5. **Find the largest change a local model lands** ([#432](https://github.com/augentic/emery/issues/432)): a ladder of changes to express-orders, each rung graded on the recorded requests, and each failure read for what can move into Rust before the model is blamed. A local first build for a client who needs sovereignty is open, not promised.

Alongside: closing out [named change authoring](https://github.com/augentic/emery/issues/562), whose [approved builds](https://github.com/augentic/emery/issues/563) are done, the local backend ([#542](https://github.com/augentic/emery/issues/542)), and starting inside a host agent's sandbox ([#645](https://github.com/augentic/emery/issues/645)) so the sandbox check can run ([#521](https://github.com/augentic/emery/issues/521)).

Held until those report: `emery:mui` ([#433](https://github.com/augentic/emery/issues/433)), adoption of an engineer's commit ([#513](https://github.com/augentic/emery/issues/513)), a client handoff on premises ([#536](https://github.com/augentic/emery/issues/536), [#537](https://github.com/augentic/emery/issues/537)) and the offline kit ([#543](https://github.com/augentic/emery/issues/543)).

Judge a build first by recorded examples its builder did not write. Then read: every stage passing with network egress blocked, routes found, the largest change the local model lands, regression escapes, hands-on engineer minutes, and metered watt-hours per accepted change, with unmetered remote inference recorded as `[unknown]`.

The roadmap is in Goals [#520](https://github.com/augentic/emery/issues/520), [#432](https://github.com/augentic/emery/issues/432), [#433](https://github.com/augentic/emery/issues/433) and [#538](https://github.com/augentic/emery/issues/538).
