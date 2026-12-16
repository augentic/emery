# Glossary

This glossary defines the core concepts and terminology used across the `emery` CLI, configuration files, and documentation. Use it as a quick translation reference when reading command help, error hints, or architectural guides.

## Contents

- [Specifications and revisions](#specifications-and-revisions)
  - [System specification](#system-specification)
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
- [Adapters, extraction, and execution](#adapters-extraction-and-execution)
  - [Source adapter and target adapter](#source-adapter-and-target-adapter)
  - [Assignment](#assignment)
  - [Verdict](#verdict)
  - [Seam](#seam)
  - [Target repository](#target-repository)
  - [Turn and brief](#turn-and-brief)

---

## Specifications and revisions

### System specification

A target's complete grammar 12 specification. All three JSON documents under `spec/` carry `emery: 12` and must be present, even when a list is empty.

- `spec.json`: Behavioural requirements (`REQ-001`), each illustrated by named scenarios. A scenario ID (`SCN-001`) is unique within its requirement.
- `design.json`: Architectural decisions (`ADR-001`), each with its context, choice and consequences. Decisions stand independently of requirements.
- `contracts.json`: Exact definitions (`CON-001`), such as a tariff table, held as verbatim Markdown strings. Each contract names the distinct requirements it covers. An empty list means the contract applies system-wide.

[`emery show spec` and `emery show design`](reference/cli/show.md#reading-what-is-current) validate the whole system specification before showing either document. Grammar 12 is read-only. Emery does not convert a [pair](#pair) into a system specification.

### Pair

A target's grammar 11 specification: two JSON documents under `spec/` in its repository.

- `spec.json`: Technology-neutral behavioural requirements (`REQ-001`, `REQ-002`, ...), each with its subject, statement, optional trigger, and observable scenarios.
- `design.json`: Design decisions (`ADR-001`, `ADR-002`, ...), each with its title, the requirements it governs, its context, and the choice.

[`emery show spec`](reference/cli/show.md) and `emery show design` read it, and [`emery specify`](reference/cli/specify.md) proposes changes to it.

### Revision

A grammar 10 specification bundle of three JSON documents (`spec.json`, `design.json`, and a `plan.json` of logical parts), identified by a content-addressed SHA-256 digest across all three. [`emery show`](reference/cli/show.md) still reads one, but a target holding one is never amended in place or built (`spec-legacy`).

### Proposal

The next pair [`emery specify`](reference/cli/specify.md) proposes for a target: both documents whole, staged under `.emery/storage/` outside the target's repository and bound to the base commit and result branch it read. Each target has one slot; a run claims it before it reads any source, which makes the earlier proposal ineligible, and only the latest run to claim the target can stage one. Its ID is a SHA-256 over the target, the base commit, and both documents. Its changes are derived, never stored: each requirement and decision it adds, changes, or retires against the pair at its base commit, matched by ID. A run whose sources change no record stages nothing. Review it with [`emery show amendment`](reference/cli/show.md#reviewing-a-proposal-emery-show-amendment). [`emery build`](reference/cli/build.md) commits the pair with the code and publishes that commit locally once it passes verification.

### Result branch

The one local Git branch `emery/<target>` in a target's repository. A passing build sets it to the verified commit only if its previous tip or absence still matches the proposal. Emery never pushes it and never reads a remote's branch of the same name.

### Current

What a verb reads for a target: the tip of its result branch where the branch exists, else the commit its repository stands at. A checkout holding commits the tip lacks is refused (`checkout-ahead`, `checkout-diverged`) until the operator moves the branch onto a commit they have verified. Nothing in `.emery/storage`, no trailer, and no earlier seal decides it.

### New target

A target Emery starts and keeps: `repository` is omitted from `[target]`, and its managed repository has no result branch and holds an empty pair. While that repository is absent or has no commit, [`emery specify`](reference/cli/specify.md) creates it and makes a first commit holding a pair with no requirement and no decision, then proposes additions alone over it. [`emery build`](reference/cli/build.md) builds a new target like any other, in a working copy cut at that first commit, after the target adapter initialises it. Emery cannot start an empty project checkout or an empty remote.

### Baseline

The target's current documents as [`emery specify`](reference/cli/specify.md) reads them against a change. Each standing requirement joins the grouping under the reserved source name `baseline`, carrying its own `REQ-NNN`, and ranks below every source of the run whatever their ranks, so a claim that states something else always revises what it matches, and a claim that says the same thing leaves it as it stands. A claim is matched to a record by its ID, never to the first requirement sharing a subject; a withdrawal that could match two records is refused (`proposal-unresolved`).

---

## Requirements and planning

### Stem and floor

Every requirement has a dotted subject identifier such as `orders.cancel` or `orders.items.add`:

- **Stem:** The first segment of the subject (for example, `orders`).
- **Floor:** The minimum grouping unit a grammar 10 plan partitioned requirements by. A requirement's floor is its **stem**—all requirements sharing a stem stayed together in one part.

### Trigger

An inbound entry point attached to a requirement by code analysis—never guessed by the language model. A trigger is either:

- **HTTP route:** Method and normalized path pattern (for example, `POST /orders/{id}/cancel`), rendered in the specification as `Route: POST /orders/{id}/cancel`.
- **Message:** A subscribed message or topic name (for example, `order.created`), rendered as `Message: order.created`.

A target adapter receives each requirement's trigger typed in its [assignment](#assignment), so it never parses one out of Markdown.

### Retire claim and whole-scope retirement

A change can remove ("retire") an existing requirement or decision in these ways:

1. **Explicit withdrawal of a behaviour (`retire` claim):** A source emits a claim of kind `retire` matched to an existing requirement (for example, when an operator note states "Retire CSV order export").
2. **Explicit withdrawal of a decision:** A `retire` whose statement names one decision by ID (`Withdraw ADR-001, the JSON order export response decision.`) withdraws that decision and leaves the behaviour standing. Its claim ID is still the source's own (`orders.export-response`).
3. **Implicit withdrawal (`scope = "whole"`):** A behaviour source configured with `scope = "whole"` in `emery.toml` is treated as exhaustive for every stem its extracted `requirement` claims mention. Any existing requirement under one of those stems that no claim touches is retired ("retired by scope"). Silence retires nothing otherwise.

A decision whose last governed requirement retires is retired with it. Retired IDs are never reused.

### Part

A logical domain module (`PART-001`, `PART-002`, ...) stored in a grammar 10 revision's `plan.json`. Each part has a kebab-case `name`, a list of `requirements` (`REQ-NNN`), zero or more owned `data` type keys (`types`) from `design.json`, zero or more `data` type keys its code `uses` without owning, an engine-derived list of other parts it `depends-on` (the owners of the types its owned signatures name and the types in `uses`), and a prose `brief`. No verb builds a part.

---

## Adapters, extraction, and execution

### Source adapter and target adapter

Sandboxed WebAssembly (Wasm) components compiled against the `emery:adapter` WIT (WebAssembly Interface Types) contract and executed under WASI (WebAssembly System Interface):

- **Source adapter:** Implements the `source-adapter` world (`metadata` + `extract`). It reads files from your project directory (read-only) or an inline `--description` string and emits an `Evidence` document of typed claims (`requirement`, `criterion`, `retire`, `decision`, `contract`, `type`, `call`, `excerpt`). Prose sources may include ADRs (Architecture Decision Records), Markdown runbooks, or short intent notes.
- **Target adapter:** Implements the `target-adapter` world (`metadata` + `run`). It declares worker sandbox grants, and executes three task kinds against a Git working tree:
  - `init`: Scaffolds missing project layout files deterministically without calling the language model, before a new target's first build.
  - `build`: Implements an [assignment](#assignment) in the tree, never under `spec/`. A repair after a failed [verdict](#verdict) runs in a fresh tree at the base holding what the failed build wrote, and is handed the verdict's failures. A run builds at most twice.
  - `verify(assignment)`: Runs the checks the assignment needs over a clean copy of the candidate commit Emery made of the build and the proposed pair, without changing it, and returns a [verdict](#verdict).

Adapters are loaded from `~/.emery/adapters/` under a strict W^X (Write XOR Execute) boundary: the project directory is writable by the engine and build workers, while the adapter store is read-only and unreachable by guests. See [Adapters](reference/adapters.md).

### Assignment

What a build and its verification are held to: the [proposal](#proposal)'s changes as operations (each requirement or decision added, changed, or retired, with the record as the base held it beside each change and retirement), the records a target's first build keeps standing (each kept requirement judged too), and the proposed pair whole as reference. [`emery build`](reference/cli/build.md) derives it from the proposal and the pair at its base commit.

### Verdict

What a verification answers: one check per check it ran or skipped, each naming the record — and, for a requirement, the 1-based scenario — it judges, the command, and how it ended (`passed`, `failed`, or `skipped`). It carries no pass of its own. Emery passes it only when no check failed or was skipped, every scenario of an added or changed requirement, every retired requirement, every added or changed decision, and every kept requirement has a check, and the verification changed no file the candidate it judged tracks.

### Seam

A bounded extraction unit chosen by a source adapter's survey pass before querying the language model. Each seam specifies which files to inspect, which requirement stems are permitted, which source line spans (`path#Lstart-Lend`) claims may anchor to, and the technology lexicon that keeps extracted requirements platform-neutral.

### Target repository

The Git repository whose `spec/` on the result branch `emery/<target>` is the target's specification, and from which [`emery build`](reference/cli/build.md) cuts the working copy it builds in. Configured via `[target] repository` in `emery.toml` (or `--repository` on the CLI):

| `[target] repository` setting | Where the target lives |
| --- | --- |
| `"."` | Directly in your current project repository (the working tree outside `.emery/` must be clean before `emery build`). |
| `"<url>"` | In a clone managed by Emery at `.emery/vcs/repos/<name>`, starting from `origin/HEAD`. |
| Omitted | In a local Git repository Emery keeps at `.emery/vcs/repos/<name>`. `emery specify` creates it, with a first commit holding an empty pair, when it is absent or has no commit. While it has no result branch and holds an empty pair, the target is new. |

### Turn and brief

A **turn** is a single structured request sent to the language model, including automatic validation and self-correction rounds when a response violates an engine or SDK gate. In the engine, each turn is constructed from a **brief**—a typed prompt paired with a JSON schema and a deterministic verifier. (In a grammar 10 `plan.json`, each part also carries a short prose `brief` describing what the part delivers.)
