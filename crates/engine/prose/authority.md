# Authority hierarchy

Every source is read under one closed `kind`, declared by its adapter, and carries one authority **rank**: an integer, `1` the highest, equal ranks tied. A source's rank is its kind's default unless the project's config gives that source a rank of its own:

1. **`intent`** — inline operator directives (the `intent` source adapter is the only first-party emitter). Default rank `1`.
2. **`documentation`** — operator-provided written product or technical intent (internal docs, RFCs, product notes). Emitted by the `documentation` source adapter. Default rank `2`.
3. **`behaviour`** — what legacy code actually does. Emitted by behaviour sources such as `typescript` and future code or observation adapters. Default rank `3`.

A configured rank may place a source anywhere on the scale — a wiki beneath the code at `4`, a trusted document level with intent at `1` — so read each contributor's rank, not its kind alone, for where it stood. The current specification ranks below every source of the run, whatever their ranks: a change always wins over what it revises.

The **engine** resolves authority before you are called; the requirements carry the outcome. You never pick winners or order sources — you draft honest content for the requirements as they stand.

## Status (engine-computed)

A requirement's contributing claims were grouped into agreeing classes. The engine orders the classes by their leading contributor's rank: one class is `agreed`, or `unknown` when no acceptance criterion is in evidence; a class alone at the top rank winning over lower ones is `divergence`. Two classes tied at the top rank are a `conflict`, which the engine never proposes: it names the competing statements and asks the operator to correct a source or its rank. Every requirement you are asked to draft therefore has one winning statement.

- **`agreed`** / **`unknown`** — the shared statement is the requirement's.
- **`divergence`** — the winning class's statement is the requirement's. Your scenarios follow the winner and never mention the losers.
