# Glossary

This glossary defines the core concepts and terminology used across the `emery` CLI, configuration files, and documentation. Use it as a quick translation reference when reading command help, error hints, or architectural guides.

## Contents

- [Specifications and revisions](#specifications-and-revisions)
  - [Pair](#pair)
  - [Revision](#revision)
  - [Proposal](#proposal)
  - [Result branch](#result-branch)
  - [Current](#current)
  - [New target](#new-target)
  - [Baseline](#baseline)
- [Requirements and planning](#requirements-and-planning)
  - [Stem and floor](#stem-and-floor)
  - [Trigger](#trigger)
  - [Retire claim and whole-scope retirement](#retire-claim-and-whole-scope-retirement)
  - [Part](#part)
  - [Budget, schedule, and over-budget slice](#budget-schedule-and-over-budget-slice)
  - [Slice](#slice)
  - [Wave](#wave)
- [Adapters, extraction, and execution](#adapters-extraction-and-execution)
  - [Source adapter and target adapter](#source-adapter-and-target-adapter)
  - [Seam](#seam)
  - [Target repository](#target-repository)
  - [Turn and brief](#turn-and-brief)

---

## Specifications and revisions

### Pair

A target's grammar 11 specification: two JSON documents under `spec/` in its repository.

- `spec.json`: Technology-neutral behavioural requirements (`REQ-001`, `REQ-002`, ...), each with its subject, statement, optional trigger, and observable scenarios.
- `design.json`: Design decisions (`ADR-001`, `ADR-002`, ...), each with its title, the requirements it governs, its context, and the choice.

[`emery show spec`](reference/cli/show.md) and `emery show design` read it, and [`emery specify`](reference/cli/specify.md) proposes changes to it.

### Revision

A grammar 10 specification bundle of three JSON documents (`spec.json`, `design.json`, and a `plan.json` of logical parts), identified by a content-addressed SHA-256 digest across all three. [`emery build`](reference/cli/build.md) builds one. A target holding one is never amended in place (`spec-legacy`).

### Proposal

The next pair [`emery specify`](reference/cli/specify.md) proposes for a target: both documents whole, staged under `.emery/storage/` outside the target's repository and bound to the target and the commit they were drafted over. Each target has one slot; a run clears the target's earlier proposal before it reads any source, so only the latest run's proposal is ever ready. Its ID is a SHA-256 over the target, the base commit, and both documents. Its changes are derived, never stored: each requirement and decision it adds, changes, or retires against the pair at its base commit, matched by ID. A run whose sources change no record stages nothing. Review it with [`emery show amendment`](reference/cli/show.md#reviewing-a-proposal-emery-show-amendment). Nothing commits it yet.

### Result branch

The one local Git branch `emery/<target>` in a target's repository, named for the target rather than for any revision. [`emery build`](reference/cli/build.md) moves it onto each verified wave. Emery never pushes it, and never reads a remote's branch of the same name.

### Current

What a verb reads for a target: the tip of its result branch where the branch exists, else the commit its repository stands at. A checkout holding commits the tip lacks is refused (`checkout-ahead`, `checkout-diverged`) until the operator moves the branch onto a commit they have verified. Nothing in `.emery/storage`, no trailer, and no earlier seal decides it.

### New target

A target Emery can bootstrap: `repository` is omitted from `[target]` and its managed repository is absent or has no commit. [`emery specify`](reference/cli/specify.md) proposes additions alone for it. It cannot bootstrap an empty project checkout or an empty remote.

### Baseline

The target's current documents as [`emery specify`](reference/cli/specify.md) reads them against a change. Each standing requirement joins the grouping under the reserved source name `baseline`, carrying its own `REQ-NNN`, and ranks below every source of the run whatever their ranks, so a claim always revises what it matches. A claim is matched to a record by its ID, never to the first requirement sharing a subject; a withdrawal that could match two records is refused (`proposal-unresolved`).

---

## Requirements and planning

### Stem and floor

Every requirement has a dotted subject identifier such as `orders.cancel` or `orders.items.add`:

- **Stem:** The first segment of the subject (for example, `orders`).
- **Floor:** The minimum grouping unit used when partitioning requirements into logical plan parts. A requirement's floor is its **stem**—all requirements sharing a stem stay together in one part, and a stem is never split across parts in a grammar 10 plan.

### Trigger

An inbound entry point attached to a requirement by code analysis—never guessed by the language model. A trigger is either:

- **HTTP route:** Method and normalized path pattern (for example, `POST /orders/{id}/cancel`), rendered in the specification as `Route: POST /orders/{id}/cancel`.
- **Message:** A subscribed message or topic name (for example, `order.created`), rendered as `Message: order.created`.

Requirements that share a trigger are always placed in the same part in `plan.json` and kept together in the same build slice when the schedule is cut, regardless of their stems.

### Retire claim and whole-scope retirement

A change can remove ("retire") an existing requirement or decision in these ways:

1. **Explicit withdrawal of a behaviour (`retire` claim):** A source emits a claim of kind `retire` matched to an existing requirement (for example, when an operator note states "Retire CSV order export").
2. **Explicit withdrawal of a decision:** A `retire` whose statement names one decision by ID (`Withdraw ADR-001, the JSON order export response decision.`) withdraws that decision and leaves the behaviour standing. Its claim ID is still the source's own (`orders.export-response`).
3. **Implicit withdrawal (`scope = "whole"`):** A behaviour source configured with `scope = "whole"` in `emery.toml` is treated as exhaustive for every stem its extracted `requirement` claims mention. Any existing requirement under one of those stems that no claim touches is retired ("retired by scope"). Silence retires nothing otherwise.

A decision whose last governed requirement retires is retired with it. Retired IDs are never reused.

### Part

A logical domain module (`PART-001`, `PART-002`, ...) stored in a grammar 10 revision's `plan.json`. Each part has a kebab-case `name`, a list of `requirements` (`REQ-NNN`), zero or more owned `data` type keys (`types`) from `design.json`, zero or more `data` type keys its code `uses` without owning, an engine-derived list of other parts it `depends-on` (the owners of the types its owned signatures name and the types in `uses`), and a prose `brief`. Parts carry no requirement count cap; during [`emery build`](reference/cli/build.md), each part is cut into one or more budget-sized [slices](#slice).

### Budget, schedule, and over-budget slice

- **Budget:** The maximum number of requirements (`REQ-NNN`) to implement in a single build slice during [`emery build`](reference/cli/build.md). Resolved in priority order from `--budget <N>` / `EMERY_BUDGET` (`flag`), `[target] budget = <N>` in `emery.toml` (`config`), the target adapter's `TargetMetadata.budget` (`adapter`), or the engine fallback of `12` (`default`).
- **Schedule:** The deterministic sequence of build slices (`SLICE-001`, `SLICE-002`, ...) and dependency waves cut from `plan.json` under the resolved budget, with no language-model turn spent. Inspect it ahead of time with [`emery show schedule [--budget <N>]`](reference/cli/show.md#previewing-the-build-schedule-emery-show-schedule).
- **Over-budget slice (`over-budget`):** A slice whose requirement count exceeds the budget because a single un-splittable group (such as one HTTP route or message handler) has more requirements than the budget on its own. Emery keeps the group intact as one slice and reports it under `over budget:` (text) and `over-budget` (JSON) as a warning rather than failing the build.

### Slice

A single budget-sized unit of build work (`SLICE-001`, `SLICE-002`, ...) cut from a [part](#part) in the build [schedule](#budget-schedule-and-over-budget-slice). Each slice carries its parent `part` ID (`PART-NNN`), the part's logical `name` and `brief`, its 1-based position within the part (`index` of `count`), its slice of `requirements`, and (on the first slice of an unbuilt part) the part's owned data `types`. During [`emery build`](reference/cli/build.md), slices within a part run in serial waves while independent parts run in parallel, each slice building in its own isolated temporary Git worktree (`.emery/vcs/worktrees/<slice-id>`).

### Wave

A group of build slices whose dependency parts and earlier intra-part slices have all been merged. [`emery build`](reference/cli/build.md) executes all ready slices in a wave concurrently (bounded by `--jobs`), merges their commits in slice ID order into `.emery/vcs/integration`, and runs a single verification pass over the integrated tree before moving to the next wave.

---

## Adapters, extraction, and execution

### Source adapter and target adapter

Sandboxed WebAssembly (Wasm) components compiled against the `emery:adapter` WIT (WebAssembly Interface Types) contract and executed under WASI (WebAssembly System Interface):

- **Source adapter:** Implements the `source-adapter` world (`metadata` + `extract`). It reads files from your project directory (read-only) or an inline `--description` string and emits an `Evidence` document of typed claims (`requirement`, `criterion`, `retire`, `decision`, `contract`, `type`, `call`, `excerpt`). Prose sources may include ADRs (Architecture Decision Records), Markdown runbooks, or short intent notes.
- **Target adapter:** Implements the `target-adapter` world (`metadata` + `run`). It declares file merge rules and worker sandbox grants, and executes three task kinds against a writable Git worktree:
  - `init`: Scaffolds missing project layout files deterministically without calling the language model.
  - `build(slice)`: Implements one slice's requirements and owned data types.
  - `verify`: Runs the workspace build, linter, and test suite across the integrated wave, repairing any failures before returning a `Verdict`.

Adapters are loaded from `~/.emery/adapters/` under a strict W^X (Write XOR Execute) boundary: the project directory is writable by the engine and build workers, while the adapter store is read-only and unreachable by guests. See [Adapters](reference/adapters.md).

### Seam

A bounded extraction unit chosen by a source adapter's survey pass before querying the language model. Each seam specifies which files to inspect, which requirement stems are permitted, which source line spans (`path#Lstart-Lend`) claims may anchor to, and the technology lexicon that keeps extracted requirements platform-neutral.

### Target repository

The Git repository whose `spec/` on the result branch `emery/<target>` is the target's specification, and where [`emery build`](reference/cli/build.md) commits generated code on that branch. Configured via `[target] repository` in `emery.toml` (or `--repository` on the CLI):

| `[target] repository` setting | Where revisions and builds land |
| --- | --- |
| `"."` | Directly in your current project repository (the working tree outside `.emery/` must be clean before `emery build`). |
| `"<url>"` | In a clone managed by Emery at `.emery/vcs/repos/<name>`, starting from `origin/HEAD`. |
| Omitted | In a local Git repository Emery keeps at `.emery/vcs/repos/<name>`; while it is absent or has no commit, the target is new. |

### Turn and brief

A **turn** is a single structured request sent to the language model, including automatic validation and self-correction rounds when a response violates an engine or SDK gate. In the engine, each turn is constructed from a **brief**—a typed prompt paired with a JSON schema and a deterministic verifier. (In `plan.json`, each part also carries a short prose `brief` describing what the part delivers.)
