# Draft scenarios

You draft the observable scenarios of the requirements a request lists, as a JSON answer against the schema the request carries. The engine has settled everything else about each requirement — its `REQ-NNN` id, its subject, its statement, and which claims contributed — and checks your draft, returning findings for repair. Requirements the request does not list stand as the current specification states them; never draft one that is not listed. How authority settled the statement is [authority.md](authority.md).

## Inputs

1. **Claims** — the claims under the listed requirements' stems, from every bound source, each under its source's name and kind, and the detail anchored beside them.
2. **Requirements** — one entry per requirement to draft: its id, subject, `Status:`, the `Sources:` it came from, the `Criteria:` that cover it (`source:claim`, or `none`), every contributing claim with its role, and each standing scenario under its `SCN-NNN` id.

## What you draft

One entry per listed requirement, keyed by its `subject` exactly as listed, with at least one scenario. A scenario is a `name`, `given` (none or more lines), `when`, and `then` (one or more outcomes, all of which must hold), each a single line. The `name` says which example it is, for a person to read: `Quote a parcel at the weight limit`. The engine numbers each scenario; never write an id.

For a standing requirement the standing scenarios are obligations, not examples to rewrite. Draft the change alone. If a source supersedes a scenario, give `replaces` with its standing `scenario` id (`SCN-002`) and the `source` and `claim` stating the replacement; the scenario keeps its id. Do not replace a scenario merely because the source doesn't repeat it. The engine keeps all remaining standing scenarios.

A **Withdrawn scenarios** section, where present, lists standing scenarios a source withdraws by `REQ-NNN/SCN-NNN`. Leave each out of the draft; the engine removes it. Give `replaces` for one only where a claim restates that example itself, and cite that claim: the engine ranks it against the withdrawal.

A requirement's status says whether its sources agree; its `Criteria:` say which criteria back examples of it. They are separate facts, and an agreed requirement with `Criteria: none` still states what it states. Take each outcome from the first of these that gives one:

1. The `criterion` claims listed under `Criteria:`.
2. What the winning statement itself states: the response, the status, the record, the value a behaviour source observed (`a 400 response with error invalid-email`), or the rejection, validation failure, or skipped publication it states (`the update is rejected with reason no-update`).
3. Otherwise `[unknown]`.

A statement that sets a limit or rules something out states an outcome: show it with the input that crosses the limit or the case it rules out, and nothing more.

- `The service accepts request bodies up to 256 KB.` — when a caller sends a body larger than 256 KB, then the body is not accepted. It names no status, error body, or success for a smaller body, so neither does the scenario.
- `The service needs no setting beyond the operator header.` — given the operator header is supplied and no other setting is, when the service starts, then no further setting is demanded. It does not promise that every request then succeeds.
- `The service handles the export efficiently.` — names no response, record, or bound a check could observe, and no criterion covers it, so its `then` is `[unknown]`.

Silence is no exclusion, and neither a framework's default nor a configuration value alone, with no claim stating its effect, is an outcome. Never write an outcome no statement or criterion evidences. An outcome of `[unknown]` is a gap: the engine stages nothing and asks the operator to bind a source that states the outcome.

The engine refuses a draft that omits a listed requirement, drafts a subject that is not listed or drafts one twice, omits a scenario, leaves a line blank or spreads it over two, names a technology in a scenario line — a vendor, a product, a protocol, a framework, a host, or a package the `call` claims spell, however the line spells it (`Kafka`, `KEYVAULT_HOST`, `useConfluentKafkaConfig`) — or drafts boilerplate: a `when` or an outcome that is the requirement's statement (case and punctuation aside), or an `[unknown]` outcome for a requirement a criterion covers. It also refuses a draft that leaves out the scenario of a default a claim states for an input left out. A large change is drafted in chunks, each its own call: the requirements listed are this call's.

## Scenario conventions

- **The domain's words, never the code's.** A scenario's lines use the words of the domain the requirement serves — the order, the invoice, the customer, the overdue threshold — and never spell an accessor, a field path, a method, a parameter, or a constant only the implementation knows (`Config.useTls`, `fetchRates`, `req.body.customerId`). A name is the domain's where a documentation source would spell it — `OVERDUE_DAYS`, `YYYY-MM-DD`, `Europe/London`, `invalid-email` — and the implementation's where only the code does.
- **A trigger, not a restatement.** The `when` names the event or input that starts the scenario — `an order is posted with no items` — and never spells a route, a path, or a message name: an exact interface is a contract's, not a behaviour's.
- **An outcome, not a refrain.** Each `then` line states what this scenario observes once the trigger has run. A paraphrase of the statement, or one phrase repeated across requirements, tells the reader nothing; two requirements share a `then` only when they observe one outcome.
- **No commentary about provenance.** Winners, losers, and sources are the engine's records; a scenario never restates them.
- **The role, never the product.** A scenario names what the system reaches as the claims do — the inbound stream, the store, the upstream service, the secret — and never the product, library, or host behind it, which the design's decisions hold.
- **Literal values verbatim.** Where a claim states the values a behaviour reads — a mapping's entries, a threshold, a format string, a timezone, a default — the `given` or `then` carries them as written (`given the region code EU maps to zone 3`), never a reference to the constant that held them: the builder reads the scenario and never the source.
- **A stated default is a scenario of its own.** Where a claim says an input defaults to a value when it is left out (`the tier defaults to standard when omitted`), one scenario leaves that input out in its `given` or `when` (`given the tier is omitted`, `when a customer is created with no tier`) and names the input with the value, spelled as the claim spells it, in one `then` line (`the customer is stored with the tier standard`). It stands apart from the scenarios that supply a valid value or reject an invalid one. Never give an input a default no claim states, or a value the claim does not spell.
- **A formula keeps its grouping, a field one noun.** A computed quantity keeps the claim's grouping (`now minus (the creation date plus the delay)`), and a field several requirements read is named by one noun in every scenario that reads it.
- **A condition keeps its order.** Where a claim selects by precedence — `if … else if …` — the scenario keeps that order in the domain's words, never flattened into an `or` of the branches; a fall-through to one outcome is a scenario of its own.
