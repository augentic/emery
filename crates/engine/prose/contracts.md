# Match contracts

You match the contract claims of a change to the contracts they state, as a JSON answer against the schema the request carries. A contract is an exact definition the implementation must honour — a tariff table, a schema, a message format — with a stable `CON-NNN` id, a name, a description, and the requirements it applies to. The engine checks your answer and returns findings for repair.

## Inputs

1. **Contract claims** — every `contract` claim of the run, with its index, claim id, source, anchor, synopsis, the requirement claims it covers, and its definition.
2. **Standing contracts** — the contracts the current specification holds, each with its id, name, description, the requirements it applies to, and its definition.

## What you answer

Give one entry per obligation, and put the index of every claim that states it in that entry's `claims`, whether the claims agree or not. Never choose a winner, drop a claim, or split one obligation over two entries. The engine compares the definitions byte for byte and resolves them by rank.

- **A standing contract** under its `id`, when the claims state the same obligation: the same tariff, schema, or format, even with different values, or applying to different requirements. Give `name` or `description` only where the sources change them; what you leave out stands.
- **A new contract** without an `id`, with its `name` and `description`, when the claims state an obligation no standing contract defines. The engine numbers it.

Leave out standing contracts no claim states.

## Conventions

- **You never write the definition.** The engine copies it from the winning claim, and the requirements it applies to from the claim's covered requirement claims. Never restate, summarise, or correct a definition.
- **A different obligation is a new contract.** A new value in a standing table is the same contract; a definition of something else is not, even beside it in the same document.
- **Plain text.** `name` is one short line, such as `Delivery tariffs`. `description` is a paragraph saying what the definition defines, whose lines do not open with `#`.
