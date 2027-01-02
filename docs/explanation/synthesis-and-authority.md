# Synthesis, authority, and the technology boundary

This page explains how Emery extracts claims from your sources, groups them into requirements, resolves disagreements using authority ranks, and keeps specifications technology-neutral while capturing concrete technologies in the design. It is for developers and architects who want to understand how `emery change` proposes specifications.

## Contents

- [The synthesis pipeline at a glance](#the-synthesis-pipeline-at-a-glance)
- [1. Source survey and claim extraction](#1-source-survey-and-claim-extraction)
  - [Typed claim kinds](#typed-claim-kinds)
- [2. Grouping claims into requirements](#2-grouping-claims-into-requirements)
  - [How a change matches existing records](#how-a-change-matches-existing-records)
  - [How a change request is refined](#how-a-change-request-is-refined)
- [3. Authority ranks and reconciliation](#3-authority-ranks-and-reconciliation)
  - [Default and custom ranks](#default-and-custom-ranks)
  - [Requirement statuses: `agreed`, `divergence`, and `conflict`](#requirement-statuses-agreed-divergence-and-conflict)
- [4. The technology boundary: role vs. implementation](#4-the-technology-boundary-role-vs-implementation)
  - [Why specifications stay technology-neutral](#why-specifications-stay-technology-neutral)
  - [How the `Lexicon` gate works](#how-the-lexicon-gate-works)
  - [How concrete technologies reach the design](#how-concrete-technologies-reach-the-design)
- [See also](#see-also)

---

## The synthesis pipeline at a glance

Model turns never author raw Markdown files in Emery. Instead, synthesis is a deterministic pipeline of schema-gated model questions (**briefs**) verified against code-derived facts:

1. **Extract:** Source adapters inspect each configured source in parallel and return a document of typed **claims**.
2. **Group:** Claims describing the same behaviour are merged into requirement groups.
3. **Rank and reconcile:** Each requirement group is evaluated by source **authority rank** to determine its winning statement (`agreed` or `divergence`); a tie at the top rank (`conflict`) refuses the run.
4. **Draft:** Schema-gated model turns draft observable scenarios for each added or changed requirement in `spec.json`, each named by the model and numbered (`SCN-NNN`) by the engine, and the decisions in `design.json` that `decision` claims state, clarify or supersede. A contract turn matches each `contract` claim to the contract in `contracts.json` it states, or names a new one; the definition itself is copied from the claim. Records no claim touches are never redrafted.

The resulting JSON documents (`spec.json`, `design.json`, `contracts.json`) are the sole source of truth. Markdown views are read-only projections rendered by [`emery show`](../reference/cli/show.md).

---

## 1. Source survey and claim extraction

When you run `emery change`, Emery loads every configured source adapter (WebAssembly components implementing the `emery:adapter/source` WebAssembly Interface Types (WIT) contract) and dispatches extraction across all sources concurrently.

For multi-file workspaces, an adapter first runs a **survey** pass to divide the input into bounded extraction units called **seams**. Each seam constrains what the extraction turn may inspect, which requirement stems (`<stem>.<behaviour>`) it may emit, and which source line spans (`path#Lstart-Lend`) claims may anchor to.

### Typed claim kinds

Every source adapter returns an `Evidence` document containing a list of typed claims. The table lists every kind the adapter contract defines:

| Claim kind | Emitted by | What it captures | Where it lands |
| --- | --- | --- | --- |
| `intent` | The intent adapter | The operator's statement of what the change is for. | Supporting evidence, not requirements |
| `requirement` | All source adapters | Observable system behaviour, stated by role (`statement`) under a dotted subject ID (`orders.create`). | `spec.json` requirements |
| `criterion` | All source adapters | Concrete acceptance condition (`criterion`) paired with a `statement` under a requirement subject. | `spec.json` scenarios |
| `retire` | Prose adapters (`intent`, `documentation`) | Explicit withdrawal of an existing behaviour, of one scenario its statement addresses (`REQ-002/SCN-003`), or of a design decision (`ADR-001`) or contract (`CON-001`) its statement names (`statement` required). | Retires a requirement, withdraws a scenario, or withdraws a decision or contract |
| `endpoint` | Code adapters (survey pass) | An observed inbound surface (`route` for HTTP or `message` for topic subscriptions), read by code at the registration. | Evidence for analysis; it binds nothing |
| `contract` | Sources that state a required definition | An exact definition the source requires a replacement to honour (`content`, copied verbatim), and the requirement claims it applies to (`requirements`). | A contract in `contracts.json` (see [How definitions become contracts](#how-definitions-become-contracts)), or a [recorded example](builds.md#recorded-examples) where `content` is one `emery-example/1` fence |
| `decision` | Prose adapters (`intent`, `documentation`) | A source-backed architectural or technology choice. | A decision in `design.json` |
| `type`, `call` | Code adapters | Observed data structures and outbound calls. | Supporting evidence. A query's stored columns, read by code, are decision evidence |
| `excerpt` | Source adapters | A verbatim passage of the source that no finer kind fits. | Supporting evidence, not design decisions |

---

## 2. Grouping claims into requirements

Once all sources finish extracting, Emery groups `requirement` claims that describe the same behaviour:

- **Exact ID match:** Claims from different sources with byte-identical subject IDs (for example, `orders.cancel`) are pre-merged automatically by code. A shared ID establishes identity, not agreement: a claim at a standing requirement's subject that words it differently, from any kind of source, is still judged by the grouping turn.
- **Semantic grouping:** When identity or agreement needs judgment, a grouping turn can match claims describing the same behaviour under different subjects, even across stems within one source. Source ranks do not decide whether two claims mean the same thing.
- **Within-source separation:** Distinct IDs under the same stem from one source stay distinct, even if the grouping turn would merge them.

Within each group, the grouping step also partitions claims into **agreement classes**—sets of claims whose statements agree with one another versus those that state something different.

### How a change matches existing records

Against an existing specification, Emery includes the target's current requirements under the reserved source name `baseline`:

- Each standing requirement enters as one baseline contributor carrying its own `REQ-NNN`, so a claim is matched to a record by ID, never to the first requirement sharing a subject. A withdrawal that could match two standing records is refused with `proposal-unresolved`, naming their IDs.
- A matched requirement keeps its `REQ-NNN` and its standing scenarios unless a source supports replacing them. A `criterion` alone can update its scenarios without changing its statement. A scenario a draft replaces keeps its `SCN-NNN`, and a new one takes the next above the highest its requirement holds.
- A claim the grouping turn places in a standing requirement's agreement class, because it says the same thing or only says the behaviour stays ("the export's authorization is kept"), leaves that requirement's subject and statement byte for byte, whatever the claim's own ID and wording. A claim that keeps the behaviour and adds a condition takes a class of its own and changes it.
- A `requirement` claim a source marks `keep-only` says only that a behaviour stays. The grouping turn decides which standing requirement it lands on, and code puts it in that requirement's agreement class, so the requirement stands byte for byte unless a higher-ranked claim changes it, a tied one conflicts with it, or a `criterion` redrafts its scenarios. A `keep-only` claim that lands on no standing requirement is refused with `proposal-unresolved`; it never adds one.
- A claim that matches no standing requirement, other than a `keep-only` one, is added under a placeholder; review numbers it above the highest ID that kind held anywhere in the target's history.
- Two standing requirements are never merged into one group, and a `retire` claim that matches no standing record is refused with `retire-unmatched`.
- A `retire` addressing one scenario (`Withdraw REQ-002/SCN-003`) joins no group: it removes that scenario alone and leaves the requirement's subject, statement and other scenarios as they stand. Its only competitor is a scenario draft's replacement of that scenario, which cites the winning requirement claim or covering criterion behind it; a claim restating or keeping the requirement casts no vote. The higher rank wins, the base ranking below every source, and a tie at the top rank refuses the run. A whole-requirement retirement keeps its own contest, and when it wins the scenario has nothing left to edit. A scenario reference the address grammar does not read, or an address beside another record, refuses the run rather than reading as the whole requirement.
- A requirement no claim touches stays out of the change, byte for byte as Git holds it.

### How a change request is refined

A change request holds only the records it edits: each original as Git holds it, and each replacement or addition. `emery change` opens a request with the matching above, and refines one with a single difference: the claims are matched against the current specification with the request's earlier edits already applied.

- **Earlier edits stand.** A record the request withdrew stays withdrawn, and a revised record keeps its revision until a claim touches it again. A `retire` of a record the request already withdrew matches nothing and is refused with `retire-unmatched`.
- **Untouched records stay out.** A record that ends as Git holds it is in neither set, so a request to retire CSV export and count JSON orders never carries the permission requirement.
- **Additions take placeholders.** A new requirement, decision or contract is added as `REQ-NEW-1`, `ADR-NEW-1` or `CON-NEW-1`, above the request's highest placeholder of its kind, and keeps it on every later refinement. A placeholder is never a permanent ID, and the model assigns neither. A `retire` can name a requirement, decision or contract addition by its placeholder (`Withdraw REQ-NEW-1`, `Withdraw CON-NEW-1`), as it names a standing record by its ID; opening a new request reads no placeholder, so there such a withdrawal is refused with `retire-unmatched`.
- **Scenario IDs are kept, never renumbered.** A rewritten scenario keeps its `SCN-NNN` only when a winning claim or covering criterion supports the rewrite. A new scenario takes the next ID, and the order the model lists them in decides nothing.
- **Each run is one work item.** The run's words (each source's inline text, or the source's name and path) title a work item naming the records the run changed. Several items may name one record. A new request also takes its title and intent from its first run.
- **Ordinary refinement refuses stale originals.** Each original must still match Git byte for byte (`proposal-unresolved`). A newly touched record is read as Git holds it now. Only [explicit reconciliation](../how-to/resolve-conflicts.md#resolve-a-saved-change-that-no-longer-applies) replaces stale originals and advances `authored-at`. Both require the current commit to descend from `authored-at` (`revision-not-found`).
- **Edits can leave the request.** A run that withdraws an addition, or puts a record back as Git holds it, drops that record from the request, with its citations and its place in each work item. A work item left naming nothing goes. A run that would leave the request no edit at all is refused: abandon the request instead. So is a run that would leave edits but no work item naming any of them.

Every refusal above applies, and a refused run saves nothing. A run never reads or writes another request.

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
| `baseline` *(against a specification)* | *(Engine internal)* | Below every source | The target's current requirements, ranked below every source of the run, including one at the largest rank, so a change always wins over the baseline. |

For example, if you want existing production code (`rank = 3`) to take precedence over an outdated internal wiki (`documentation`, default `rank = 2`), set `rank = 4` on the wiki source in `emery.toml`.

### Requirement statuses: `agreed`, `divergence`, and `conflict`

After grouping claims into agreement classes, Emery looks at the highest authority rank (lowest number) present in each class:

| Status | When it occurs | What lands in `spec.json` |
| --- | --- | --- |
| `agreed` | All contributing sources belong to a single agreement class. | The statement is proposed. |
| `divergence` | Sources disagree, but one agreement class holds the unique highest authority rank (for example, `intent` at rank 1 overrides `behaviour` at rank 3). | The highest-ranked statement is proposed. The proposal's `citations` name every source behind the requirement, losers included, for traceability. |
| `conflict` | Two or more disagreeing classes tie at the top authority rank (for example, two `documentation` sources at rank 2 contradict each other). | Nothing: the run is refused with `proposal-unresolved`, naming each competing statement with its sources and ranks, and nothing is saved. |

Resolve a conflict by correcting the contradicting source or by giving one source a higher rank, then run `emery change` again (see [Set authority ranks and resolve source conflicts](../how-to/resolve-conflicts.md)).

### How definitions become contracts

A contract is an exact definition the customer requires, such as a tariff table or a response schema. It becomes one only when a source states it as a `contract` claim, or, for a recorded example, when an operator adds it from an example file. An observed `endpoint` or `type` never does, and neither does a `decision` claim that prescribes the same thing.

- **Identity is matched, content is copied.** A contract turn tells which standing contract each claim states, by its `CON-NNN`, or that it states a new obligation, and what each claim's source names and describes it. It never writes the definition. A contract keeps its ID when its values change or it moves to other requirements. A different obligation takes a new ID, above the highest any commit in the target's history held.
- **Scope is resolved by code.** Each requirement claim ID a claim covers names the requirement a `requirement` claim of that ID states, or else the one requirement of the proposal under that subject. A `criterion` or a `retire` under that ID names nothing, even when it loses. One that names none, or two, refuses the run with `proposal-unresolved` when the claim is top-ranked; a lower-ranked claim loses whatever it covers. An empty list makes the contract system-wide.
- **Authority before bytes.** The definitions stated for one contract are ranked like requirement claims, and the top-ranked one wins. Two at the top rank that differ in content or in scope are a conflict, which refuses the run with `proposal-unresolved`. A winner equal to the standing contract changes nothing.
- **Authority names it too.** The winning definition's top-ranked claims decide the contract's name and description; a lower-ranked source cannot rename a contract. A claim that gives no name or description keeps the standing one, so it agrees with a claim that repeats it. Claims of one rank carry no name of their own, so the contract turn gives them one name and description; an answer that words them differently is sent back for repair.
- **Untouched records stay.** A tariff edit changes one row of the contract's content. The requirements it names, and every decision, stay byte for byte.
- **Withdrawal is explicit.** A `retire` whose statement names a contract (`Withdraw CON-001.`) withdraws it, matched by that ID with no contract turn. It is ranked with the definitions stated for that contract: a higher-ranked withdrawal retires the contract, and a lower-ranked one loses. One tied at the top rank with a definition is a conflict, which refuses the run with `proposal-unresolved`. A withdrawal naming a contract the specification lacks is `retire-unmatched`.

- **A recorded example is a contract too.** Content that is one `emery-example/1` fence is a [recorded example](builds.md#recorded-examples): a request or message and what must follow, which a build replays. It must cover exactly one requirement claim. A top-ranked example that is malformed, or covers none or several, refuses the run with `proposal-unresolved`. An example can also reach a change with no source at all: `emery change <number> --example <file>` adds each example a file lists beside its requirement's ID, checked in code and ranked against nothing, since it is the operator's own edit ([example files](../reference/adapters.md#example-files)).

A requirement a proposed contract names cannot retire: state the contract without it, or withdraw the contract, in the same run. A contract never retires by silence, or because the requirements it names retire.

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
- The engine's decision turn reads the design's standing decisions and the run's `decision` claims, and answers each decision a claim states: its title, its context, and the choice.
  - A clarification of the same choice keeps its ID and its consequences.
  - A choice that supersedes a standing one retires it. The replacement takes a new ID and states no consequence. A `retire` of the same decision agrees with the supersession on the retirement. Replacements are ranked among themselves, and two different ones tied at the top rank refuse the run.
  - A new decision states no consequence either. Consequences are never acceptance criteria.
- A decision names no requirement. One no claim touches is kept byte for byte, and retiring a requirement retires no decision.

Code sources' `call` and `excerpt` claims stay evidence for the scenarios; they author no decision, with one exception. Where a code source's `call` synopsis is a query, code reads each table and the stored columns it names, and that reading joins the decision turn as one claim per table and source, cited by every call naming the table and ranked as its source. The decision it supports names the tables and columns the service uses where it reads or writes them, and keeps every one. It is an observation, never a schema: a column no query names is unknown, and no contract is drafted from it. See [What changes and what is kept](../reference/cli/change.md#what-changes-and-what-is-kept) for the shapes Emery reads.

---

## See also

- [Specification lifecycle](revision-lifecycle.md) — where proposals and current specifications live, and how record IDs stay stable.
- [Building and verifying a proposal](builds.md) — how a proposal's changes are built and verified.
- [`emery change` CLI reference](../reference/cli/change.md) — command flags and configuration for generating specifications.
