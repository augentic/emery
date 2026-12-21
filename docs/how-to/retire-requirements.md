# Retire requirements and decisions explicitly or by scope

This guide shows how to remove an obsolete requirement or design decision from a target's specification with `emery change`: explicitly through a source that states the withdrawal, or by whole-source scope (`scope = "whole"`) on a behaviour adapter.

## Contents

- [Choose the right retirement method](#choose-the-right-retirement-method)
- [Method 1: Retire a requirement explicitly](#method-1-retire-a-requirement-explicitly)
  - [Fix `retire-unmatched` errors](#fix-retire-unmatched-errors)
- [Method 2: Withdraw a design decision](#method-2-withdraw-a-design-decision)
- [Method 3: Retire automatically with `scope = "whole"` on code sources](#method-3-retire-automatically-with-scope--whole-on-code-sources)
  - [Important rule: stem coverage in `scope = "whole"`](#important-rule-stem-coverage-in-scope--whole)
- [What happens to the design when requirements retire](#what-happens-to-the-design-when-requirements-retire)
- [See also](#see-also)

---

## Choose the right retirement method

Against an existing specification, a requirement a source does not mention stays as it is, byte for byte. To withdraw one, use one of these:

| Method | Best when | Adapter types |
| --- | --- | --- |
| **Explicit withdrawal (`retire` claim)** | An `--description`, an `emery:intent` prompt, or an RFC or changelog states that a behaviour is removed. | Prose adapters (`emery:intent`, `emery:documentation`) |
| **Decision withdrawal** | A source withdraws a design decision, naming it by ID, while the behaviour it governed stands. | Prose adapters |
| **Whole-source silence (`scope = "whole"`)** | You removed a handler or behaviour from your codebase and want the specification to follow what the code still implements under that stem. | Behaviour adapters (`emery:typescript`, `emery:python`) |

---

## Method 1: Retire a requirement explicitly

Prose adapters emit a `retire` claim whenever a passage explicitly withdraws a behaviour. Check the requirement in `emery show spec` first (for example, `orders.export-csv` under `REQ-001`), then put the withdrawal in a change file that names only the source:

```toml
# changes/retire-csv.toml
[[source]]
name = "intent"
adapter = "emery:intent@0.39.0"
description = "Retire CSV order export."
```

```bash
emery change --config changes/retire-csv.toml
emery show change 1 --config changes/retire-csv.toml
```

The change file inherits the project's `[target]`. The review shows `REQ-001` retired, and the proposal leaves it out while every other requirement stands as it was. `emery show spec` still reads the committed specification until you build the proposal the review approved.

> [!NOTE]
> If one source withdraws a behaviour *and* restates it under the same claim ID, Emery reads the restatement and passes the withdrawal over, never a self-conflict.

### Fix `retire-unmatched` errors

If a `retire` claim matches no requirement of the current specification, the run fails with `retire-unmatched` (exit `1`) and saves nothing:

```text
error retire-unmatched: retire `orders.csv` from `intent` withdraws a behaviour no requirement of the current specification states
  hint: compare the claim against `emery show spec` and `emery show design`, then remove or reword the withdrawal
```

Run `emery show spec` to check the requirement you meant, and name that behaviour in your prompt or document. If two standing requirements share the subject the withdrawal names, the run is refused with `proposal-unresolved`, listing both IDs, rather than choosing one.

---

## Method 2: Withdraw a design decision

A `retire` claim whose statement names one decision by ID withdraws that decision and leaves the behaviour standing:

```toml
# changes/withdraw-adr.toml
[[source]]
name = "intent"
adapter = "emery:intent@0.39.0"
description = "Withdraw ADR-001, the JSON order export response decision."
```

The claim's ID is the source's own (for example, `orders.export-response`), never the decision's. The statement may name the technology the decision chose. A withdrawal naming a decision the design does not hold is `retire-unmatched`; one naming two decisions, or a decision beside a behaviour it names by no ID (`Retire JSON export. Withdraw ADR-001.` as one claim), is `proposal-unresolved`.

---

## Method 3: Retire automatically with `scope = "whole"` on code sources

When extracting from a codebase with `emery:typescript` or `emery:python`, deleted code leaves no trace for the adapter to emit a `retire` claim from. Instead, set `scope = "whole"` on that `[[source]]` entry in `emery.toml`:

```toml
[[source]]
name = "orders-service"
adapter = "emery:typescript@0.39.0"
path = "src/"
scope = "whole"

[target]
adapter = "emery:omnia@0.39.0"
repository = "."
```

When you run `emery change`:

1. `orders-service` extracts all current `requirement` claims from `src/`.
2. Emery collects every stem (`<stem>.*`) covered by at least one `requirement` claim emitted by `orders-service` (for example, `orders`).
3. Any existing requirement under `orders.*` that no claim of any source touched is retired, cited by `orders-service`.

### Important rule: stem coverage in `scope = "whole"`

`scope = "whole"` only retires untouched requirements under stems where that behaviour source emitted **at least one** `requirement` claim during the run.

- This protects requirements belonging to *other* stems (such as `billing.*` or `audit.*` owned by other sources) from being wiped out when `orders-service` is read whole.
- Consequently, if you delete an **entire stem** from your codebase so the adapter emits no `requirement` claim under it, `scope = "whole"` will not retire that stem's requirements. Use Method 1 to retire them explicitly.

*(Setting `scope = "whole"` on a prose source like `emery:documentation` or `emery:intent` has no effect: prose sources only retire through explicit `retire` claims.)*

---

## What happens to the design when requirements retire

- **Specification (`spec.json`):** The requirement is left out. Remaining requirements keep their `REQ-NNN` IDs without renumbering, and the retired ID is never given to another requirement.
- **Design (`design.json`):** Unchanged. A decision names no requirement, so retiring a requirement retires no decision. Withdraw a decision explicitly ([Method 2](#method-2-withdraw-a-design-decision)).
- **Contracts (`contracts.json`):** Unchanged unless a source states or withdraws a contract. A requirement a proposed contract names cannot retire: the run is refused (`proposal-unresolved`), naming the contract. To retire it, state the contract in the same run as a `contract` claim that no longer covers it, or withdraw the contract in the same run with a `retire` whose statement names it (`Withdraw CON-001.`). A contract never retires with its requirements, so retiring a behaviour with a contract of its own takes both withdrawals, each its own `retire` claim. A source such as `--description "Retire CSV order export. Withdraw CON-001."` should yield two claims; one `retire` claim whose statement withdraws both is refused (`proposal-unresolved`).

---

## See also

- [`emery change` CLI reference](../reference/cli/change.md) — what a change edits and keeps, and when nothing is saved.
- [Glossary: retire claim](../glossary.md#retire-claim-and-whole-scope-retirement) — the retirement rules in brief.
