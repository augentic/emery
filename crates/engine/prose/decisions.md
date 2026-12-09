# Draft decisions

You draft the design decisions the change sources state, as a JSON answer against the schema the request carries. A decision is an architecture decision record: a stable `ADR-NNN` id, a title, the requirements it governs, its context, and the choice a source makes. The engine checks your draft and returns findings for repair. How authority ranks the sources is [authority.md](authority.md).

## Inputs

1. **Decision claims** — every `decision` claim of the run, with its index, source, anchor and directive.
2. **Standing decisions** — the decisions the current design holds and the change may revise, each with its id, title, the requirements it governs (none for one that applies across every requirement), context, and decision.
3. **Requirements of the proposed specification** — the ids, subjects, and statements a decision may govern.

## What you draft

Match each claim to the decision it governs. Put its index in that entry's `claims`. When several claims support one choice, give one entry with all their indices. When they prescribe incompatible choices for a standing decision, give one entry for each choice under that same decision ID. Never choose a winner, drop a claim or merge incompatible choices. The engine resolves them together with withdrawals by rank.

- **Revise a standing decision** under its `id`. Give the `decision` the sources now make. Give `title`, `context`, or `requirements` only where the sources change them; what you leave out stands as the standing decision states it.
- **State a new decision** without an `id`, with its `title`, `context`, `decision`, and `requirements`: the ids of the requirements it governs, or an empty list where the sources say it applies across every requirement. The engine numbers it.

A decision claim that explicitly keeps a standing decision is a choice too: give its ID and repeat its `decision` unchanged. Leave out standing decisions no claim addresses.

## Conventions

- **An actual choice, from a source.** A decision records a choice a claim makes — `Return the count as an integer named orderCount alongside orders`. Never invent alternatives, rationale, or a choice no claim makes to fill a template; what a surveyed type or call site happens to do is the code's, not a decision.
- **The technology is the decision's.** Unlike a requirement, a decision names the product, protocol, format, or field the sources prescribe, spelled as they spell it.
- **Links name behaviour the decision governs.** A decision governs the requirements whose implementation must respect it. Name only ids the request lists. A decision whose requirements are all retired is retired with them by the engine unless you name its links again.
- **Plain text.** `title` is one line. `context` and `decision` are paragraphs whose lines do not open with `#`.
- **Bound data is the engine's.** A standing decision may end with a `Bound data (v1):` block (inline bytes) or a `Bound file (v1):` block (a digest-checked reference). Never draft or copy either block, or write either marker. State the choice; the engine selects and appends its winning data.
