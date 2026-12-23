# RFC 0004: Directed analysis and house-stack builds with a small language model

**The engine supports independent checks. The Omnia pilot still has to demonstrate them.** [Goal #520](https://github.com/augentic/emery/issues/520) carries the experiments and their exit criteria.

## What a working delivery model looks like

We'll know Emery's delivery model works when we can take an existing service, extract its behaviour, deliver an equivalent Omnia service, request a meaningful change to it, and independently demonstrate that the change works and nothing else has broken. We can repeat this, measure the results, and explain where the model succeeded or failed.

Once we've nailed that, we have something worth optimising, packaging, integrating into agent hosts, and taking to clients.

## Why Emery exists: the ARTEX analog

A general-purpose coding agent can already do everything Emery does: read a legacy repository, draft requirements, write an Omnia service or a web screen, and run tests. An agent with a shell can likewise run `nmap` and `curl` to scan for vulnerabilities.

[ARTEX](https://github.com/BaaRai/ARTEX) exists because an undirected agent scans poorly: it floods its context with raw scanner output, samples targets unevenly, drifts across runs, and reports findings nothing backs. ARTEX puts a deterministic layer around the model (structured tool ingestion, persistent asset and task graphs, scoped worker turns, and findings bound to captured traffic) and gets far better results from the same model, a self-hosted one included.

Emery applies that principle to analysis and builds. Test two hypotheses separately:

1. **Direction improves delivery.** With the same capable model, code before, around and after each turn helps an engineer deliver correct behaviour more completely and repeatably than an undirected agent. Establish what Emery can deliver with that model pinned, then compare the two workflows on the same tasks.
2. **Direction lets a smaller model do the work.** Keep Emery, the tasks and the independent checks fixed. Substitute a small, local model for the reference model. Measure how much work it can deliver unaided and at what cost.

The fourth layer matters most when the builder writes a test that agrees with its own mistake. A recorded example gives the verifier an expectation the builder cannot change.

| Harness layer | ARTEX (offensive security) | Emery analysis adapters (`change`) | Emery build adapters (`build`) |
| --- | --- | --- | --- |
| **1. Enumeration before inference** | Parsers ingest raw scanner output into an asset graph, so noise never reaches the prompt. | The adapter's code parses the source and reads its manifest, bootstrap and every registration. The model names the surfaces among them; code derives each surface's stem, trigger and reach, and refuses an answer that leaves a registration's module unaccounted for. | The engine derives the change list by record ID (`add`, `change`, `retire`). The adapter lays the skeleton before the turn: crates, handlers, registrations, and one test per scenario. |
| **2. Bounded, directed turns** | Narrow worker intents run within a frozen scope, budgets and loop brakes. | One extraction turn per [seam](../docs/glossary.md#seam): the files its surfaces reach, the stems it may emit, the lines its claims may cite. | The model fills marked blocks in guarded files. The toolchain's output reaches it through its own shell today; the adapter feeding it back is proposed. |
| **3. State outside the conversation** | Linked asset and exploration graphs survive sessions; scope freezes at approval. | The [system specification](../docs/glossary.md#system-specification), `spec.json`, `design.json` and `contracts.json`, reconciled by record ID and authority rank; each numbered [change request](../docs/glossary.md#change-request) resolved to one [proposal](../docs/glossary.md#proposal) when it is reviewed. | One candidate commit over the base holding code, tests and the proposed specification, published to [`emery/<target>`](../docs/glossary.md#result-branch) only on a pass. |
| **4. A receipt the model did not write** | A server-side gate binds every finding to captured HTTP traffic. | The claim gate: cited lines must stand in the seam's files, stems and technology names are checked, and a conflict at the top rank saves nothing. | The adapter supplies observations from the candidate. The SDK compares them with recorded examples in code. A missing replay or a model's account of one cannot pass. |

![Source adapters extract claims by seam. Emery reconciles them into a change and checks the approved proposal ID before building. The builder can read the approved examples but cannot change what verification expects. Only a passing verdict on a clean copy advances the result branch.](0004-directed-delivery.svg)

## What the evidence says

The [Omnia order-export pilot](https://github.com/augentic/emery-adapters/blob/77445484d556ce5e0263051e6251c0efd74e22bc/evals/cards/omnia-order-export.md) separated two failures. One build passed all 12 of its own checks but only two of six independent checks: it denied even authorised callers. A later first build passed all six. Review then caught an amendment that retired the CSV layout but kept the download. Neither the amendment nor the deliberately wrong build was tested in that round.

The [express-orders benchmark](https://github.com/augentic/emery-adapters/issues/269#issuecomment-7969221105) initially stopped three times before a build. A [later candidate](https://github.com/augentic/emery-adapters/issues/269#issuecomment-7983788932) reached the independent check, but its test harness could not start. Neither failure is a score of zero out of 57. Report whether the service was built and whether the caller ran before comparing scores.

Earlier [evaluation cards](https://github.com/augentic/emery-adapters/tree/3162c0321a6813015adfa448d261196b68d05144/evals/cards) explain why the distinction matters:

- **Moving work into the adapter moves the result.** A build of the express-orders service passed 102 of 102 of its own checks and 10 of 57 requests recorded from the service it replaced. Four rounds each moved one class of failure from the model into Rust: the number rule, the body extractor and error codes, the gate, the data table. The best run reached 51 of 57; the same arm also gave 10 and 27 ([scenario oracle](https://github.com/augentic/emery-adapters/blob/3162c0321a6813015adfa448d261196b68d05144/evals/cards/scenarios.md)).
- **A build's own tests are not a receipt.** In the first live order-export round on Node.js, three of four deliberately wrong builds had passing tests that asserted the wrong outcome. They were refused only because that adapter's verification has a model read each assertion ([order-export](https://github.com/augentic/emery-adapters/blob/3162c0321a6813015adfa448d261196b68d05144/evals/cards/order-export.md)).
- **A small model has built one small part.** An untrained small model built a five-scenario part twice and nothing larger: every larger turn failed on an imagined API or a test the compiler refused. Feeding the toolchain's output back stopped every bad merge and repaired only the small part ([Round M](https://github.com/augentic/emery-adapters/blob/e8069e47047bddfcfa7bb2c8e4d1a975f5774fe3/evals/cards/omnia.md#round-m--the-gate-sees-the-compiler)).
- **Analysis is exact for surfaces and a band for requirements.** Surfaces, stems and triggers held or moved exactly on every arm. Requirement recall on one component varied from 29 to 35 of 36 over six runs ([card protocol](https://github.com/augentic/emery-adapters/blob/3162c0321a6813015adfa448d261196b68d05144/evals/cards/README.md#protocol)).

The earlier Omnia rounds divided a first build into slices. Emery now builds one whole [assignment](../docs/glossary.md#assignment). Those scores cannot tell us how well it handles a mid-sized service today.

## Two adapter axes, one rule

The engine stays stack-neutral. It owns the system specification (its requirements kept free of technology names by `Lexicon`), reconciliation by authority, the change request and its proposal, the candidate commit, and publication. An adapter belongs in Emery only when its code shrinks the model's job:

- **Analysis adapters (`change`).** Code reads the source first and the model names what code located. A turn inlines up to 64 KiB of its seam's files and reads the rest through a read-only lend. The adapter reads the route or inbound message from its registration rather than asking the model to infer it.
- **House-stack target adapters (`build`).** A stack qualifies when its adapter has three properties:

| Property | `emery:omnia` (backend services) | `emery:mui` (operator and B2B web; proposed, held) |
| --- | --- | --- |
| **1. Structure laid in code before the turn** | Built: a crate per stem, handlers, route and topic registrations, one test per scenario, each file guarded with its markers. | The application shell, router, house theme, typed API client and test harness. |
| **2. A closed idiom the toolchain enforces** | Built: Omnia's macros and capability traits, `rustc`, `clippy`, and the adapter's own checks of the tree. | Workflow components (tables, filters, forms, dialogs, role-gated actions); raw stylesheets, inline styles, untyped values and compiler suppressions refused in code. |
| **3. Verification against recorded examples, with no model** | The engine requires replays. Until [the adapter observes them](https://github.com/augentic/emery-adapters/issues/285), the SDK reports them as skipped and the verdict fails. | In Node, with no browser: the backend's recorded examples replayed against each screen. |

Bespoke visual UI and general-purpose stacks fail the test and stay outside Emery.

## From client sources to a verified handoff

1. **Extract and reconcile behaviour.** [`emery change`](../docs/reference/cli/change.md) extracts claims from legacy code, documentation and operator intent, matching records by ID under authority rank, and saves a numbered change request. A conflict at the top rank, or a scenario no source evidences, stops with `proposal-unresolved` for the client or engineer to settle.
2. **Approve one proposal.** [`emery show change <number>`](../docs/reference/cli/show.md) resolves the change against what is current and prints the complete proposal with its ID ([one review, one delivery](archive/0005-change-driven-delivery.md#one-review-one-delivery)). Pass both the change number and the approved proposal ID to the build. A different proposal or base stops the build before the target adapter loads.
3. **Build the approved change.** The adapter lays the skeleton and the model fills the marked blocks. Emery gives the builder one repair attempt after a failed verdict ([#480](https://github.com/augentic/emery/issues/480)). Letting the adapter run the toolchain between rounds could catch mistakes earlier ([emery-adapters#265](https://github.com/augentic/emery-adapters/issues/265)).
4. **Verify the candidate.** Emery commits the build with the proposed specification and verifies a clean copy of that commit. A tracked change invalidates the [verdict](../docs/glossary.md#verdict). Today the pilot needs an independent caller outside the build to check what the service actually does.
5. **Publish locally.** Only a passing verdict advances `emery/<target>`. Judging a commit an engineer finishes by hand before it becomes current is proposed ([#513](https://github.com/augentic/emery/issues/513)).

## What independent verification must demonstrate

Git can prove which commit delivered an approved proposal. A passing test written by the builder cannot independently prove that the builder understood it. For [order export](order-export/README.md), a test can agree with a wrong count. An independent caller knows how many orders it supplied and which ones it should see.

The [order-export acceptance journey](order-export/README.md) exercises three rules. Its test adapter runs the candidate. That demonstrates the engine and SDK behaviour, not live replay by the Node.js and Omnia adapters.

1. **Independent expectations.** A source supplies a [recorded example](../docs/explanation/builds.md#recorded-examples) as an `emery-example/1` contract naming one requirement. For JSON export, expect both visible orders and `orderCount: 2` in one example, an empty list and `orderCount: 0` in another. The approved proposal fixes those expectations before the build.
2. **Independent execution.** The adapter can run confined commands against the exact candidate. The SDK compares each observation with its example in a separate check. A model may judge ordinary obligations that code leaves open, never a replay. Each check says who judged it, not whether a command ran. Keep the external caller to test the verifier itself.
3. **Continuing conformance.** Every build judges untouched requirements too. Renaming the count must not let a caller without permission see orders. The denial example runs again even when neither it nor the permission rule changed. A failure prevents publication.

## Host-agent independent without building a host agent

The CLI and its `--format json` contract let an engineer author, review and build a change from a terminal without a coding-agent session. The standard binary uses Cursor. A local model currently needs a [separate build](../README.md#developing-emery) with the `genai` feature ([#542](https://github.com/augentic/emery/issues/542)). Running every stage without external network access remains to be demonstrated ([#533](https://github.com/augentic/emery/issues/533)).

Inside Delta, Claude Code, Cursor or Codex, the thin skills in [`plugins/emery`](../plugins/emery/README.md) run those same commands and relay their results verbatim. Emery builds no `acp` editor server, no chat loop and no host-agent-as-builder mode. One risk has been seen: macOS refuses the sandboxes Emery starts inside a host agent's sandbox, so Emery does not start in a Delta agent's terminal ([#645](https://github.com/augentic/emery/issues/645)). The rest of that check waits for the fix ([#521](https://github.com/augentic/emery/issues/521)).

Teams keep change requests locally. The [GitHub change store](../docs/how-to/review-on-github.md) is built, but the runtime only reads it until writes are enabled ([#564](https://github.com/augentic/emery/issues/564)). Neither path publishes a board of tasks from an approved proposal.

## How to test the delivery model

| Stage | What would convince us? |
| --- | --- |
| 1. Authoring | Review shows exactly the requested change. Untouched records stand byte for byte, and no scenario lacks evidence. |
| 2. Delivery | An independent caller can export CSV and JSON on the first Omnia commit, gets only JSON with the right count after the amendment, and catches a deliberately wrong build that still serves CSV. |
| 3. Scale | Run express-orders three times. Report results by group for all 57 recorded HTTP scenarios, distinguishing a measured failure from an exhausted budget or a check that never ran. |
| 4. Independent verification | Repeat both experiments. Compare Emery's verdict with the independent caller's observations, including wrong builds and regressions in unchanged behaviour. |
| 5. Small-model capability | Increase the size of amendments to one verified service. Find the largest a pinned local model lands unaided in two of three runs and what stops the next. A local first build is a separate question. |
| 6. Field viability | Another engineer can repeat a permitted client handoff within the agreed review budget, with external network access blocked throughout. |

**Let observed failures determine which parts of the model's work should move into code.**

1. Freeze the task, independent expectations and pass rule. Pin the model, engine and adapters.
2. Compare the service's behaviour with the expected results and Emery's verdict. Trace the first discrepancy to extraction, reconciliation, adapter scaffolding, model reasoning or verification. Record what the engineer had to repair.
3. Change one thing and repeat the same evaluation. For example, if the adapter can generate missing route registrations, keep the model fixed and measure the effect of that change alone. Compare all runs, not just the best.

Report routes found, behaviour observed, regressions missed, hands-on engineer minutes and metered watt-hours per accepted change. Include failed attempts in the cost. Record unmetered remote inference as `[unknown]`.

The roadmap is in Goals [#520](https://github.com/augentic/emery/issues/520), [#432](https://github.com/augentic/emery/issues/432), [#433](https://github.com/augentic/emery/issues/433) and [#538](https://github.com/augentic/emery/issues/538).
