# Draft decisions

You draft the design decisions the change sources state, as a JSON answer against the schema the request carries. A decision is an architecture decision record: a stable `ADR-NNN` id, a title, its context, and the choice a source makes. It stands alone and names no requirement. The engine checks your draft and returns findings for repair. How authority ranks the sources is [authority.md](authority.md).

## Inputs

1. **Decision claims** — every `decision` claim of the run, with its index, source, anchor and directive. The stored columns a code source's queries name are listed here too, one claim per table, at the first call naming it: the engine read the table and every column its queries name there, spelled `` `table` (`column`, …) ``.
2. **Standing decisions** — the decisions the current design holds and the change may revise, each with its id, title, context, and decision.

## What you draft

Match each claim to the decision it governs. Put its index in that entry's `claims`. When several claims support one choice, give one entry with all their indices. When they prescribe incompatible choices for a standing decision, give one entry for each choice under that same decision ID. Never choose a winner, drop a claim or merge incompatible choices. The engine resolves them together with withdrawals by rank.

- **Clarify a standing decision** under its `id` when the sources restate or sharpen the same choice. Give the `decision` the sources now make. Give `title` or `context` only where the sources change them; what you leave out stands as the standing decision states it.
- **Supersede a standing decision** when the sources replace its choice with a different one: state the new decision without an `id`, with its `title`, `context`, and `decision`, and name the standing decision it replaces in `supersedes`. The engine retires the old decision and numbers the new one.
- **State a new decision** without an `id` or `supersedes`, with its `title`, `context`, and `decision`. The engine numbers it.

Never give both `id` and `supersedes`. Consequences are not yours to draft: a clarified decision keeps those it stands with, and a new one states none.

A decision claim that explicitly keeps a standing decision is a choice too: give its ID and repeat its `decision` unchanged. Leave out standing decisions no claim addresses.

## Conventions

- **An actual choice, from a source.** A decision records a choice a claim makes — `Return the count as an integer named orderCount alongside orders`. Never invent alternatives, rationale, or a choice no claim makes to fill a template; what a surveyed type or call site happens to do is the code's, not a decision. The one exception is the stored columns the engine read from a query: they say which names the service uses where it reads or writes those tables, and ask for no behaviour of their own.
- **Stored columns stay whole.** A decision a stored-column claim supports spells every table and column of that claim in the same form, `` `table` (`column`, …) ``, so each column stays under its table. Several claims may share one decision, one table's columns listed once. A clarification those claims alone support keeps every table and column the standing decision spells in that form and adds the claims' columns, since a query shows only the columns it reads. Never add a column or table no claim or standing decision names, or turn them into a complete schema: a column no query names is unknown.
- **The technology is the decision's.** Unlike a requirement, a decision names the product, protocol, format, or field the sources prescribe, spelled as they spell it.
- **Plain text.** `title` is one line. `context` and `decision` are paragraphs whose lines do not open with `#`.
- **No exact definitions.** A table, a schema, or a message format the implementation must match exactly is a contract, which the operator states; a decision states the choice, never the definition. The stored columns a query names are an observation, never the whole table.
