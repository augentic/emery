# Match contracts

You match the contract claims of a change to the contracts they state, as a JSON answer against the schema the request carries. A contract is an exact definition the implementation must honour — a tariff table, a schema, a message format — with a stable `CON-NNN` id, a name, a description, and the requirements it applies to. The engine checks your answer and returns findings for repair.

## Inputs

1. **Contract claims** — every `contract` claim of the run, with its index, claim id, source and its rank (`1` the highest), anchor, synopsis, the requirement claims it covers, and its definition.
2. **Standing contracts** — the contracts the current specification holds, each with its id, name, description, the requirements it applies to, and its definition.

## What you answer

Give one entry per obligation, and place every claim that states it in that entry's `claims`, each by its index as `claim`, whether the claims agree or not. Never choose a winner, drop a claim, or split one obligation over two entries. The engine compares the definitions byte for byte and resolves them, and the names and descriptions, by rank.

A placed claim carries the `name` and `description` its own source gives the contract. Never move a name from one rank to another. Claims of the same rank in one entry name and describe the contract alike: where their sources differ, give them one name and one description.

- **A standing contract** under its `id`, when the claims state the same obligation: the same tariff, schema, or format, even with different values, or applying to different requirements. Give a claim `name` or `description` only where its source renames or redescribes the contract; what you leave out stands.
- **A new contract** without an `id`, when the claims state an obligation no standing contract defines. Give every claim a `name` and a `description`, the same on claims of one rank. The engine numbers it.

Leave out standing contracts no claim states.

## Conventions

- **You never write the definition.** The engine copies it from the winning claim, and the requirements it applies to from the claim's covered requirement claims. Never restate, summarise, or correct a definition.
- **A different obligation is a new contract.** A new value in a standing table is the same contract; a definition of something else is not, even beside it in the same document.
- **Plain text.** `name` is one short line, such as `Delivery tariffs`. `description` is a paragraph saying what the definition defines, whose lines do not open with `#`.
