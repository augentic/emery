# Glossary

This glossary defines the core concepts and terminology used across the `emery` CLI, configuration files, and documentation. Use it as a quick translation reference when reading command help, error hints, or architectural guides.

## Contents

- [Specifications and proposals](#specifications-and-proposals)
  - [System specification](#system-specification)
  - [Change request](#change-request)
  - [Proposal](#proposal)
  - [Milestone](#milestone)
  - [Result branch](#result-branch)
  - [Current](#current)
  - [New target](#new-target)
  - [Baseline](#baseline)
- [Requirements](#requirements)
  - [Stem](#stem)
  - [Retire claim and whole-scope retirement](#retire-claim-and-whole-scope-retirement)
- [Adapters, extraction, and execution](#adapters-extraction-and-execution)
  - [Source adapter and target adapter](#source-adapter-and-target-adapter)
  - [Assignment](#assignment)
  - [Verdict](#verdict)
  - [Unproven](#unproven)
  - [Seam](#seam)
  - [Target repository](#target-repository)
  - [Turn and brief](#turn-and-brief)

---

## Specifications and proposals

### System specification

A target's specification: three JSON documents under `spec/` in its repository. All three must be present, even when a list is empty.

- `spec.json`: Technology-neutral behavioural requirements (`REQ-001`), each with its subject, statement, and named scenarios. A scenario ID (`SCN-001`) is unique within its requirement, and each scenario states one or more outcomes.
- `design.json`: Architectural decisions (`ADR-001`), each with its context, choice and consequences. Decisions stand independently of requirements. A clarification of a choice keeps its ID; a choice that supersedes it retires it and takes a new ID.
- `contracts.json`: Exact definitions (`CON-001`), such as a tariff table, held as verbatim Markdown strings. Each contract names the distinct requirements it covers. An empty list means the contract applies system-wide. A contract keeps its ID when its content or its requirements change; a different obligation takes a new one.

A document carries no version: one that holds any other field is malformed (`spec-malformed`). Each document stands in the one layout Emery writes: fields in the format's order, two-space indentation, one field or list item per line, characters escaped only where JSON requires it, and one final newline. A document in any other layout is malformed too, so a proposal keeps the bytes of every record it does not touch. Every verb reads and validates all three documents. [`emery change`](reference/cli/change.md) authors changes to all three, a contract only from a source that states it as a `contract` claim or, for a recorded example, from an example file (`--example`); [`emery show spec` and `emery show design`](reference/cli/show.md#reading-what-is-current) print them.

### Change request

A numbered request to change one target's system specification, which [`emery change`](reference/cli/change.md) saves in the change store `[change] store` names, outside the target's repository. It holds only the records it edits: each original whole beside its replacement, and each addition under a placeholder (`REQ-NEW-1`). A record outside the request is untouched. Work items group its records, and citations name the source claims behind them. A request opened as a [milestone](#milestone) of another carries the number of that change in the store, outside the request and its digest. Each request has its own number and a version that every write checks and advances, so requests for one target stand side by side. An open request can be refined, reconciled or abandoned; a completed or abandoned one stays readable and never changes again.

`authored-at` names the commit the request was opened or last reconciled against. Ordinary refinement keeps it, reading each newly affected original from the current commit. [Reconciliation](how-to/resolve-conflicts.md#resolve-a-saved-change-that-no-longer-applies) replaces conflicting originals with their current versions and advances `authored-at` only when the save succeeds.

### Proposal

The complete next system specification a [change request](#change-request) resolves to against what is current: each original compared byte for byte with the current record of its ID, each placeholder numbered above every ID the target's history held, each scenario added to a standing requirement numbered above every scenario ID that requirement held, and every untouched record standing as it is. Its ID is a SHA-256 over the target, the commit it was resolved against, and the three documents. Its changes are derived, never stored: each requirement, decision, and contract it adds, changes, or retires against that commit, matched by ID. [`emery show change`](reference/cli/show.md#reviewing-a-saved-change-emery-show-change) reviews it and prints the build command for its ID, which is the approval. [`emery build`](reference/cli/build.md) builds only that ID, commits the documents with the code, publishes that commit locally once it passes verification, and completes the request.

### Milestone

One of the ordered steps a change too large to build at once would be delivered in. The project's [`[plan]` table](reference/config.md#the-plan-table) sets the most requirements a milestone adds, changes or retires, and may order the [stems](#stem). [`emery show change`](reference/cli/show.md#milestones) lists an open change's milestones, worked out by code from the saved change, with no model and saving nothing. Each holds whole stems where they fit, the recorded examples of its requirements, and the contracts that name them, a contract naming only the requirements delivered by then. Every decision goes with the first. The proposal the review shows is still the whole change. [`emery change <number> --milestone`](reference/cli/change.md#numbered-changes) opens the next milestone as a change request of its own, holding exactly its records, which is reviewed, approved by its own proposal ID and built like any change. The change store records beside it the change it was opened from. Once a milestone is delivered, the next such run first carries the larger change forward: the records the milestone delivered leave it, and permanent IDs replace their placeholders, so the larger change always holds exactly what is not yet delivered. Once what is left is no longer divided, the larger change is its own last milestone, built under its own number. A run that finds a milestone of the change open opens no other; two runs at once can each open one, and the next run names both.

### Result branch

The one local Git branch `emery/<target>` in a target's repository. A passing build sets it to the verified commit only if its previous tip or absence still matches where the change was resolved. Emery never pushes it and never reads a remote's branch of the same name.

### Current

What a verb reads for a target: the tip of its result branch where the branch exists, else the commit its repository stands at. A checkout holding commits the tip lacks is refused (`checkout-ahead`, `checkout-diverged`) until the operator moves the branch onto a commit they have verified. Nothing in the change store, no trailer, and no earlier proposal decides it.

### New target

A target Emery starts and keeps: `repository` is omitted from `[target]`, and its managed repository has no result branch and holds an empty specification. While that repository is absent or has no commit, [`emery change`](reference/cli/change.md) creates it and makes a first commit holding the three documents with empty lists, then authors additions alone over it. [`emery build`](reference/cli/build.md) builds a new target like any other, in a working copy cut at that first commit, after the target adapter initialises it. Emery cannot start an empty project checkout or an empty remote.

### Baseline

The target's current documents as [`emery change`](reference/cli/change.md) reads them against a change. Each standing requirement joins the grouping under the reserved source name `baseline`, carrying its own `REQ-NNN`, and ranks below every source of the run whatever their ranks, so a claim that states something else always revises what it matches, and a claim that says the same thing leaves it as it stands. A claim is matched to a record by its ID, never to the first requirement sharing a subject; a withdrawal that could match two records is refused (`proposal-unresolved`).

---

## Requirements

### Stem

Every requirement has a dotted subject identifier such as `orders.cancel` or `orders.items.add`. Its **stem** is the first segment of the subject (for example, `orders`). A behaviour source read with `scope = "whole"` speaks for each stem its claims mention.

### Retire claim and whole-scope retirement

A change can remove ("retire") an existing requirement, decision or contract in these ways:

1. **Explicit withdrawal of a behaviour (`retire` claim):** A source emits a claim of kind `retire` matched to an existing requirement (for example, when an operator note states "Retire CSV order export").
2. **Explicit withdrawal of a decision:** A `retire` whose statement names one decision by ID (`Withdraw ADR-001, the JSON order export response decision.`) withdraws that decision and leaves the behaviour standing. Its claim ID is still the source's own (`orders.export-response`).
3. **Explicit withdrawal of a scenario:** A `retire` whose statement addresses one scenario by requirement and scenario ID (`Withdraw REQ-002/SCN-003.`) removes that scenario alone: the requirement keeps its ID, subject, statement and other scenarios, whatever claim keeps it. Only a standing requirement's scenario can be withdrawn this way: one of a requirement the change adds (`REQ-NEW-1/SCN-002`) is refused (`proposal-unresolved`), since review renumbers those scenarios; restate the addition, or withdraw it whole. It competes by rank with a scenario draft that restates that scenario, and a tie at the top rank is refused (`proposal-unresolved`). A reference outside the `REQ-NNN/SCN-NNN` grammar, an address beside another record or beside a withdrawal named only in words, and a withdrawal that leaves a requirement with no scenario are refused (`proposal-unresolved`); none is read as the whole requirement.
4. **Explicit withdrawal of a contract:** A `retire` whose statement names one contract by ID (`Withdraw CON-001.`) withdraws that contract. It competes by rank with any `contract` claim that states the same contract.
5. **Implicit withdrawal (`scope = "whole"`):** A behaviour source configured with `scope = "whole"` in `emery.toml` is treated as exhaustive for every stem its extracted `requirement` claims mention. Any existing requirement under one of those stems that no claim touches is retired ("retired by scope"). Silence retires nothing otherwise.

Decisions name no requirement, so retiring a requirement retires no decision. A requirement a proposed contract names cannot retire: the run is refused (`proposal-unresolved`) naming the contract, unless the same run states the contract without it or withdraws the contract. A contract never retires by silence, or with its requirements. Retired IDs are never reused, and neither is a withdrawn scenario's ID within its requirement.

---

## Adapters, extraction, and execution

### Source adapter and target adapter

Sandboxed WebAssembly (Wasm) components compiled against the `emery:adapter` WIT (WebAssembly Interface Types) contract and executed under WASI (WebAssembly System Interface):

- **Source adapter:** Implements the `source-adapter` world (`metadata` + `extract`). It reads files from your project directory (read-only) or an inline `--description` string and emits an `Evidence` document of [typed claims](explanation/synthesis-and-authority.md#typed-claim-kinds). An `endpoint` records an inbound route or message the source's code handles, and binds nothing; a `contract` states an exact definition the source requires, copied verbatim. Prose sources may include ADRs (Architecture Decision Records), Markdown runbooks, or short intent notes.
- **Target adapter:** Implements the `target-adapter` world (`metadata` + `run`). It declares worker sandbox grants, and executes three task kinds against a Git working tree:
  - `init`: Scaffolds missing project layout files deterministically without calling the language model, before a new target's first build.
  - `build`: Implements an [assignment](#assignment) in the tree, never under `spec/`. A repair after a failed [verdict](#verdict) runs in a fresh tree at the base holding what the failed build wrote, and is handed the verdict's failures. A run builds at most twice.
  - `verify(assignment)`: Runs the checks the assignment needs over a clean copy of the candidate commit Emery made of the build and the proposed specification, without changing it, and returns a [verdict](#verdict).

Adapters are loaded from `~/.emery/adapters/` under a strict W^X (Write XOR Execute) boundary: the project directory is writable by the engine and build workers, while the adapter store is read-only and unreachable by guests. See [Adapters](reference/adapters.md).

### Assignment

What a build and its verification are held to: the [proposal](#proposal)'s changes as operations (each requirement, decision, or contract added, changed, or retired, with the record as the base held it beside each change and retirement), the records the build keeps standing (each kept requirement judged too): on any build, every untouched requirement; on a target's first build, every untouched record; and on a build that adds, changes, or retires a definition, every decision, judged too; and the proposed [system specification](#system-specification) whole as reference. [`emery build`](reference/cli/build.md) derives it from the approved proposal and the specification at the commit it was resolved against.

### Verdict

What a verification answers: one check per check it ran or skipped, each naming the record — and, for a requirement, the scenario by its ID (`SCN-001`), never its position — it judges, the contracts it shows that requirement honours or the recorded example it replays, the command, how it ended (`passed`, `failed`, `skipped`, or `unsupported`), and its provenance: who decided it, `code` where the target adapter's code decided it from a rule or a command it ran, or `model` where a model read the tree. Provenance records who decided, not proof that a command ran. It carries no pass of its own. Emery passes it only when every check passed, every record the [assignment](#assignment) needs judged has a check, and the verification changed no file the candidate it judged tracks. The records judged are every scenario of an added or changed requirement, every retired requirement, every added or changed decision or definition contract, and every kept requirement. Where the proposal adds, changes, or retires a definition contract, each kept requirement is judged scenario by scenario and each kept decision too. A scenario of a requirement an added or changed definition applies to needs a check naming that contract. Each recorded example of an added, changed or kept requirement needs its own replay, a check naming the example and nothing else; a replay never stands for another check, nor another check for a replay, and an `unsupported` replay fails, as does a replay a model decided, whatever its status. See [recorded examples](explanation/builds.md#recorded-examples). A contract's own check may be `unsupported`, when the adapter cannot test the definition itself, only if its output names what it cannot check and every scenario judged against it has a passing check naming it. See [evidence of conformance](explanation/builds.md#evidence-of-conformance).

### Unproven

A requirement no [recorded example](explanation/builds.md#recorded-examples) proves. The review of a change ([`emery show change`](reference/cli/show.md#reviewing-a-saved-change-emery-show-change)) lists each proposed requirement no recorded example names. A published build ([`emery build`](reference/cli/build.md)) lists each requirement it judged with no passing replay that the target adapter's code decided. The checks of an unproven requirement rest on the build's own tests or a model's reading. The list blocks nothing: a requirement may have no example.

### Seam

A bounded extraction unit chosen by a source adapter's survey pass before querying the language model. Each seam specifies which files to inspect, which requirement stems are permitted, which source line spans (`path#Lstart-Lend`) claims may anchor to, and the technology lexicon that keeps extracted requirements platform-neutral.

### Target repository

The Git repository whose `spec/` on the result branch `emery/<target>` is the target's specification, and from which [`emery build`](reference/cli/build.md) cuts the working copy it builds in. Configured via `[target] repository` in `emery.toml` (or `--repository` on the CLI):

| `[target] repository` setting | Where the target lives |
| --- | --- |
| `"."` | Directly in your current project repository (the working tree outside `.emery/` must be clean before `emery build`). |
| `"<url>"` | In a clone managed by Emery at `.emery/vcs/repos/<name>`, starting from `origin/HEAD`. |
| Omitted | In a local Git repository Emery keeps at `.emery/vcs/repos/<name>`. `emery change` creates it, with a first commit holding an empty specification, when it is absent or has no commit. While it has no result branch and holds an empty specification, the target is new. |

### Turn and brief

A **turn** is a single structured request sent to the language model, including automatic validation and self-correction rounds when a response violates an engine or SDK gate. In the engine, each turn is constructed from a **brief**—a typed prompt paired with a JSON schema and a deterministic verifier.
