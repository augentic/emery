# Draft scenarios

You draft the observable scenarios of the requirements a request lists, as a JSON answer against the schema the request carries. The engine has settled everything else about each requirement — its `REQ-NNN` id, its subject, its statement, the trigger a source's code registered it at, and which claims contributed — and checks your draft, returning findings for repair. Requirements the request does not list stand as the current specification states them; never draft one that is not listed. How authority settled the statement is [authority.md](authority.md).

## Inputs

1. **Claims** — the claims under the listed requirements' stems, from every bound source, each under its source's name and kind, and the detail anchored beside them.
2. **Requirements** — one entry per requirement to draft: its id, subject, `Status:`, the `Sources:` it came from, whether an acceptance criterion evidences it, its `Route:` or `Message:` where one reaches it, and every contributing claim with its role.

## What you draft

One entry per listed requirement, keyed by its `subject` exactly as listed, with at least one scenario. A scenario is `given` (none or more lines), `when`, and `then`, each a single line.

For a standing requirement the numbered standing scenarios are obligations, not examples to rewrite. Draft the change alone. If a source supersedes a scenario, give `replaces` with its standing `scenario` number and the `source` and `claim` stating the replacement. Do not replace a scenario merely because the source doesn't repeat it. The engine keeps all remaining standing scenarios.

Draft from the `criterion` claims covering the requirement. For a requirement no criterion evidences, a scenario states what is checked, with `then` the outcome the requirement's own statements name — the response, the status, the record, the value a behaviour source observed (`a 400 response with error invalid-email`), or the rejection, validation failure, or skipped publication the statement itself states (`the update is rejected with reason no-update`) — and `[unknown]` when they name none. Never write an outcome no statement or criterion evidences. A `then` of `[unknown]` is a gap: the engine stages nothing and asks the operator to bind a source that states the outcome.

The engine refuses a draft that omits a listed requirement, drafts a subject that is not listed or drafts one twice, omits a scenario, leaves a line blank or spreads it over two, names a technology in a scenario line — a vendor, a product, a protocol, a framework, a host, or a package the `call` claims spell, however the line spells it (`Kafka`, `KEYVAULT_HOST`, `useConfluentKafkaConfig`) — or drafts boilerplate: a `when` or a `then` that is the requirement's statement (case and punctuation aside), or an `[unknown]` `then` for a requirement a criterion covers. A large change is drafted in chunks, each its own call: the requirements listed are this call's.

## Scenario conventions

- **The domain's words, never the code's.** A scenario's lines use the words of the domain the requirement serves — the order, the invoice, the customer, the overdue threshold — and never spell an accessor, a field path, a method, a parameter, or a constant only the implementation knows (`Config.useTls`, `fetchRates`, `req.body.customerId`). A name is the domain's where a documentation source would spell it — `OVERDUE_DAYS`, `YYYY-MM-DD`, `Europe/London`, `invalid-email` — and the implementation's where only the code does.
- **A trigger, not a restatement.** The `when` names the event or input that starts the scenario. Where a `Route:` or a `Message:` reaches the requirement, the `when` is the request or the delivery that reaches it — `an order is posted with no items` — and never spells the route or the message, which the engine records from the source's own registration.
- **An outcome, not a refrain.** The `then` states what this scenario observes once the trigger has run. A paraphrase of the statement, or one phrase repeated across requirements, tells the reader nothing; two requirements share a `then` only when they observe one outcome.
- **No commentary about provenance.** Winners, losers, and sources are the engine's records; a scenario never restates them.
- **The role, never the product.** A scenario names what the system reaches as the claims do — the inbound stream, the store, the upstream service, the secret — and never the product, library, or host behind it, which the design's decisions hold.
- **Bound data stands after the statement.** A requirement may list the bound data the engine appends to its statement. A scenario may quote an entry of a `Bound data (v1):` block verbatim. Never copy the block or invent an entry. When a `Bound file (v1):` block names a table without showing its rows, describe the expected lookup rather than guessing a row.
- **Literal values verbatim.** Where a claim states the values a behaviour reads — a mapping's entries, a threshold, a format string, a timezone, a default — the `given` or `then` carries them as written (`given the region code EU maps to zone 3`), never a reference to the constant that held them: the builder reads the scenario and never the source.
- **A formula keeps its grouping, a field one noun.** A computed quantity keeps the claim's grouping (`now minus (the creation date plus the delay)`), and a field several requirements read is named by one noun in every scenario that reads it.
- **A condition keeps its order.** Where a claim selects by precedence — `if … else if …` — the scenario keeps that order in the domain's words, never flattened into an `or` of the branches; a fall-through to one outcome is a scenario of its own.
