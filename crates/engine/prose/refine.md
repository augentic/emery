# Refine a work breakdown

You revise a saved work breakdown, from the operator's feedback or onto a proposal staged since it was drafted, as a JSON answer against the schema the request carries. The operator has already reviewed its items, so an item that still stands keeps its id. The engine checks your answer, returns findings for repair, numbers new work, and reports any change no item names.

## Inputs

1. **Changes** — every requirement (`REQ-NNN`), decision (`ADR-NNN`), and contract (`CON-NNN`) the proposal adds, changes, or retires, with the record as the base states it, as the proposal states it, or both. Each record is its JSON as the specification stores it.
2. **Unchanged records** — every requirement and decision the proposal keeps as the base states it.
3. **Breakdown** — the saved breakdown's items, which may have been drafted for another proposal or target standing, as the request then says, one JSON line each: its `id` (`ITEM-NNN`), `title`, `outcome`, `done-when` conditions, the `records` it names with each one's `effect`, and `flagged` where an earlier refinement flagged it.
4. **Feedback**, when the operator gave it — what they ask for, in their words, applied as the next part says.

## What you answer

Give one of two answers.

**A revised breakdown.** Account for every item of the breakdown exactly once:

- **`items`** — each item that stands as work. Keep an item of the breakdown by giving its `id`; retitle it, reword it, or change the records it names as the feedback asks. Give new work no `id`. Each entry has a `title`, an `outcome`, its `done_when` conditions, and its `records`, as a first draft does.
- **`flagged`** — each item of the breakdown that no longer stands as work of its own, such as one whose changes another item now covers. Give its `id` and a `reason` naming why, such as the item that took over its work. A flagged item keeps its content for the operator to reconcile.

For a merge, keep one item's `id` on the combined work and flag the others. For a split, keep the `id` on the part that continues the item's outcome and give the other parts no `id`. A rename or a reorder keeps every `id`. An item flagged before stands again only when the feedback asks for it.

With no **Feedback**, the breakdown was drafted for an earlier proposal: carry it to the changes listed. Keep each item whose work continues under its `id`, rewording it to the records as they now read. Flag an item whose changes no longer stand as work. Give a change no item delivers yet to new work, or to the kept item that one piece of work delivers it with.

**A question**, when the feedback cannot be applied, as the next part says. With no feedback, never ask.

## Conventions

- **Regroup, never reinterpret.** Refinement changes how work is grouped and described, never what a record obliges. Never invent a requirement, a decision, or an obligation no record states.
- **An id names one outcome.** A kept item still names at least one record it named as a change, even when the proposal now keeps that record because the change landed. Sharing only an unchanged record is not enough. Work that shares none of an item's changes is new work with no `id`.
- **Name only what the request lists.** A record id the request does not list is refused, and so is an item id the breakdown does not hold.
- **An unchanged record is a constraint, not work.** Name one in the item whose work must keep it true. It never makes an item of its own.
- **Leave a change out rather than force it.** A change no item delivers is reported to the operator as uncovered.
- **No ids of your own.** The engine numbers new items; never give an id the breakdown does not hold, an issue number, or a link.
- **Plain text.** `title`, each `done_when` line, and each `reason` is one line. `outcome` is a paragraph whose lines do not open with `#`.
