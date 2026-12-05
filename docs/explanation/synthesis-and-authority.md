# Synthesis, authority, and the technology boundary

This page explains how Emery extracts claims from your sources, groups them into requirements, resolves disagreements using authority ranks, and keeps specifications technology-neutral while capturing concrete technologies in the design. It is for developers and architects who want to understand how `emery specify` proposes specifications.

## Contents

- [The synthesis pipeline at a glance](#the-synthesis-pipeline-at-a-glance)
- [1. Source survey and claim extraction](#1-source-survey-and-claim-extraction)
  - [Typed claim kinds](#typed-claim-kinds)
- [2. Grouping claims into requirements](#2-grouping-claims-into-requirements)
  - [How a change matches existing records](#how-a-change-matches-existing-records)
- [3. Authority ranks and reconciliation](#3-authority-ranks-and-reconciliation)
  - [Default and custom ranks](#default-and-custom-ranks)
  - [Requirement statuses: `agreed`, `divergence`, and `conflict`](#requirement-statuses-agreed-divergence-and-conflict)
- [4. The technology boundary: role vs. implementation](#4-the-technology-boundary-role-vs-implementation)
  - [Why specifications stay technology-neutral](#why-specifications-stay-technology-neutral)
  - [How the `Lexicon` gate works](#how-the-lexicon-gate-works)
  - [How concrete technologies reach the design](#how-concrete-technologies-reach-the-design)
  - [Data types vs. mechanism types](#data-types-vs-mechanism-types)
- [5. Deterministic triggers](#5-deterministic-triggers)
- [See also](#see-also)

---

## The synthesis pipeline at a glance

Model turns never author raw Markdown files in Emery. Instead, synthesis is a deterministic pipeline of schema-gated model questions (**briefs**) verified against code-derived facts:

1. **Extract:** Source adapters inspect each configured source in parallel and return a document of typed **claims**.
2. **Group:** Claims describing the same behaviour are merged into requirement groups, and code-derived **triggers** (HTTP routes or messages) are attached.
3. **Rank and reconcile:** Each requirement group is evaluated by source **authority rank** to determine its winning statement (`agreed` or `divergence`); a tie at the top rank (`conflict`) refuses the run.
4. **Draft:** Schema-gated model turns draft observable scenarios for each added or changed requirement in `spec.json`, and the decisions in `design.json` that `decision` claims state or revise. Records no claim touches are never redrafted.

The resulting JSON documents (`spec.json`, `design.json`) are the sole source of truth. Markdown views are read-only projections rendered by [`emery show`](../reference/cli/show.md).

---

## 1. Source survey and claim extraction

When you run `emery specify`, Emery loads every configured source adapter (WebAssembly components implementing the `emery:adapter/source` WebAssembly Interface Types (WIT) contract) and dispatches extraction across all sources concurrently.

For multi-file workspaces, an adapter first runs a **survey** pass to divide the input into bounded extraction units called **seams**. Each seam constrains what the extraction turn may inspect, which requirement stems (`<stem>.<behaviour>`) it may emit, and which source line spans (`path#Lstart-Lend`) claims may anchor to.

### Typed claim kinds

Every source adapter returns an `Evidence` document containing a list of typed claims:

| Claim kind | Emitted by | What it captures | Where it lands |
| --- | --- | --- | --- |
| `requirement` | All source adapters | Observable system behaviour, stated by role (`statement`) under a dotted subject ID (`orders.create`). | `spec.json` requirements |
| `criterion` | All source adapters | Concrete acceptance condition (`criterion`) paired with a `statement` under a requirement subject. | `spec.json` scenarios |
| `retire` | Prose adapters (`intent`, `documentation`) | Explicit withdrawal of an existing behaviour, or of a design decision its statement names (`ADR-001`) (`statement` required). | Retires a requirement, or withdraws a decision |
| `contract` | Code adapters (survey pass) | Deterministic inbound trigger (`route` for HTTP or `message` for topic subscriptions). | Requirement `trigger` (`Route:` / `Message:`) and `design.json` APIs section |
| `decision` | Prose adapters (`intent`, `documentation`) | Architectural or technology prescription (such as an ADR (Architecture Decision Record) or operator note naming a database or broker). | `design.json` (`## APIs and integrations` and informed sections) |
| `type` | Code adapters (AST parser) | Exported data structure, class, or table-initialized constant copied verbatim from source code. | `design.json` (`## Domain model`) |
| `call` | Code adapters | Outbound call to an external package or upstream dependency (`callee`, `synopsis`). | `design.json` (`## APIs and integrations`) |
| `excerpt` | Code adapters | Significant implementation mechanism or algorithm excerpt (`synopsis`). | `design.json` (`## Technical logic`) |

---

## 2. Grouping claims into requirements

Once all sources finish extracting, Emery groups `requirement` claims that describe the same behaviour:

- **Exact ID match:** Claims from different sources with byte-identical subject IDs (for example, `orders.cancel`) are pre-merged automatically by code.
- **Cross-source semantic grouping:** When two or more sources are present, a schema-gated grouping turn matches claims that describe the same behaviour using different wording. During grouping, source authority ranks are withheld from the model so grouping decisions are purely semantic.
- **Within-source separation:** Two distinct `requirement` claims from the *same* source are never merged unless they share the exact same ID.

Within each group, the grouping step also partitions claims into **agreement classes**—sets of claims whose statements agree with one another versus those that state something different.

### How a change matches existing records

Against an existing pair, Emery includes the target's current requirements under the reserved source name `baseline`:

- Each standing requirement enters as one baseline contributor carrying its own `REQ-NNN`, so a claim is matched to a record by ID, never to the first requirement sharing a subject. A withdrawal that could match two standing records is refused with `proposal-unresolved`, naming their IDs.
- A claim that matches a standing requirement keeps its `REQ-NNN`. Its statement, subject, and trigger are the claims', and its scenarios are drafted anew; a `criterion` alone redrafts the scenarios and keeps the statement.
- A claim that matches no standing requirement is added under a new ID, above the highest that kind held anywhere in the target's history.
- Two standing requirements are never merged into one group, and a `retire` claim that matches no standing record is refused with `retire-unmatched`.
- A requirement no claim touches is carried through byte for byte.

---

## 3. Authority ranks and reconciliation

When multiple sources describe the same requirement differently, Emery resolves the disagreement deterministically using **authority rank** (`rank`), a positive integer where **`1` is the highest authority**.

### Default and custom ranks

Every source has a default rank determined by its adapter's declared kind, which you can override per `[[source]]` entry in `emery.toml`:

| Source kind | Example adapters | Default `rank` | Typical role |
| --- | --- | --- | --- |
| `intent` | `emery:intent` | `1` (highest) | Operator instructions, prompt descriptions, and product briefs. |
| `documentation` | `emery:documentation` | `2` | Markdown specifications, runbooks, and ADRs. |
| `behaviour` | `emery:typescript`, `emery:python` | `3` | Existing application source code and test suites. |
| `baseline` *(against a pair)* | *(Engine internal)* | Below every source | The target's current requirements, ranked below every source of the run, including one at the largest rank, so a change always wins over the baseline. |

For example, if you want existing production code (`rank = 3`) to take precedence over an outdated internal wiki (`documentation`, default `rank = 2`), set `rank = 4` on the wiki source in `emery.toml`.

### Requirement statuses: `agreed`, `divergence`, and `conflict`

After grouping claims into agreement classes, Emery looks at the highest authority rank (lowest number) present in each class:

| Status | When it occurs | What lands in `spec.json` |
| --- | --- | --- |
| `agreed` | All contributing sources belong to a single agreement class. | The statement is proposed. |
| `divergence` | Sources disagree, but one agreement class holds the unique highest authority rank (for example, `intent` at rank 1 overrides `behaviour` at rank 3). | The highest-ranked statement is proposed. The proposal's `citations` name every source behind the requirement, losers included, for traceability. |
| `conflict` | Two or more disagreeing classes tie at the top authority rank (for example, two `documentation` sources at rank 2 contradict each other). | Nothing: the run is refused with `proposal-unresolved`, naming each competing statement with its sources and ranks, and nothing is staged. |

Resolve a conflict by correcting the contradicting source or by giving one source a higher rank, then run `emery specify` again (see [Set authority ranks and resolve source conflicts](../how-to/resolve-conflicts.md)).

---

## 4. The technology boundary: role vs. implementation

A core architectural invariant of Emery is the strict separation between **what** the system does (`spec.json`) and **how** it is built (`design.json`):

- **The specification (`spec.json`) describes behaviour by role:** It speaks in domain terms and abstract architectural roles—such as *message stream*, *state store*, *relational store*, *secret store*, or *upstream payment service*.
- **The design (`design.json`) holds concrete technologies:** It records specific vendors, products, protocols, frameworks, hosts, and packages—such as *Kafka*, *PostgreSQL*, *Redis*, *AWS Secrets Manager*, *Express*, or *FastAPI*.

### Why specifications stay technology-neutral

Keeping `spec.json` free of source-platform technology names allows Emery to extract behaviour from a legacy Python or TypeScript service and rebuild that exact behaviour on a completely different target platform (such as a Rust WebAssembly component on `emery:omnia`) without leaking Express middleware, SQLAlchemy sessions, or Kafka client settings into the behavioural requirements.

### How the `Lexicon` gate works

Emery enforces this boundary mechanically at every stage that authors specification text—during the SDK's survey stem check, the SDK's claim extraction gate, and the engine's scenario verification:

1. **Built-in lexicon:** The `emery-lexicon` crate maintains a fixed list of vendor, product, protocol, framework, and host names (while excluding plain domain words like `express` or `vault`).
2. **Dynamic package lexicon:** For each run, Emery extends the lexicon with package terms derived from the source's imported packages (`call` claim callees)—splitting camelCase, snake_case, and CONSTANT_CASE identifiers into words so `useConfluentKafkaConfig` or `KEYVAULT_HOST` is caught automatically.
3. **Self-correction:** If a survey stem, a `requirement` or `criterion` claim, or a scenario line spells a forbidden technology name, the gate rejects the candidate answer with a specific finding instructing the model to restate the behaviour by role and move the technology name to a `call`, `excerpt`, or `decision` claim.

### How concrete technologies reach the design

Instead of being lost, concrete technologies become design decisions in `design.json`:

- When a prompt or document prescribes a technology (for example, *"Publish each order event to Kafka"*), the adapter emits two claims:
  1. A technology-neutral `requirement` claim stating the behaviour by role (*"When an order is created, publish an order event to the outbound message stream"*).
  2. A verbatim `decision` claim (*"Publish each order event to Kafka"*).
- The engine's decision turn reads the design's standing decisions and the run's `decision` claims, and answers each decision a claim states or revises: its title, its context, the choice, and the requirements it governs. The engine holds every link to a requirement the proposal keeps.
- A decision no claim touches is kept byte for byte, and one whose last governed requirement retires is retired with it.

Code sources' `call` and `excerpt` claims stay evidence for the scenarios; they author no decision.

---

## 5. Deterministic triggers

A requirement's inbound **trigger**—how external callers reach the behaviour—is derived deterministically by code during the source adapter's survey pass, never invented by the language model:

- **HTTP routes (`Trigger::Http`):** Normalized to uppercase HTTP method and `{param}` path syntax (for example, `POST /orders/{id}/cancel`), stored in `spec.json` as `{"http": {"method", "path"}}`.
- **Messages (`Trigger::Message`):** A single trimmed topic or event name subscribed by a handler (for example, `orders.placed`), stored in `spec.json` as `{"message": "orders.placed"}`.

The source adapter's parser extracts these registrations into `contract` claims. During requirement grouping, the engine binds each `contract` claim to matching requirements by ID prefix (or by overlapping file and line anchor). A trigger a standing requirement holds is kept unless a claim of the run binds another.

---

## See also

- [Revision lifecycle](revision-lifecycle.md) — where proposals and current specifications live, and how record IDs stay stable.
- [Wave-based builds and verification](wave-builds.md) — how requirements, triggers, and data types are sliced and built.
- [`emery specify` CLI reference](../reference/cli/specify.md) — command flags and configuration for generating specifications.
