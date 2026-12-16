# RFC 0006: The system specification

**An idea on the whiteboard, not a released format.** Emery reads and writes the [grammar 11 pair](../docs/glossary.md#pair) today. This RFC proposes grammar 12. [RFC 0005](0005-change-driven-delivery.md) describes how a team changes it.

**The specification records what the operator needs the build to respect. The target adapter decides how to implement it, deterministically wherever possible.**

A requirement describes observable behaviour. An architecture decision records a choice the operator has already made. A contract supplies an exact definition the implementation must honour. The operator can supply these directly or through authoritative sources. Do not manufacture decisions or contracts to fill gaps the adapter can legitimately decide.

Suppose a carrier revises its delivery tariffs. Quoting a delivery, charging for it and refunding it all depend on the same table. Nothing about those behaviours or the choice of delivery API need change. The team should be able to review one tariff change, see every affected behaviour and verify all three against the new table.

![The tariff and response schema both apply to the quotation requirement. The operator's architecture decision stands independently. The target adapter chooses implementation details that the specification leaves open. A tariff change requires checks of every affected behaviour.](0006-system-specification.svg)

## What belongs in Git

Keep canonical JSON beside the implementation and tests. Read and commit the whole specification together. Markdown remains a view, never an input to parse back.

```text
spec/
├── spec.json
├── design.json
└── contracts.json
```

| Document | Records | What survives delivery |
| --- | --- | --- |
| `spec.json` | Requirements (`REQ-NNN`) | Behaviour by role, illustrated by named scenarios (`SCN-NNN` within a requirement). |
| `design.json` | Decisions (`ADR-NNN`) | Current architectural commitments, their context and consequences. |
| `contracts.json` | Contracts (`CON-NNN`) | Authoritative definitions, each held inline as Markdown text, and the requirements they apply to. |

The catalogue earns its own document because a contract can change independently and apply to many behaviours. Keep the link in one direction: **contract → requirement**. Changing an API need not rewrite a behavioural specification or an ADR.

All three documents carry `emery: 12`. A behaviour-only request can leave `decisions: []` and `contracts: []`. A missing document, mixed stamps, unknown fields, duplicate IDs or broken links invalidate the whole specification. Preserve list order, write fields in declaration order and end each document with one newline, as [the pair does today](../crates/engine/src/pair.rs#L107-L114).

Keep intent, sources cited in support, work items, tracker IDs, approval and delivery state in the change store. Git records history. Neither a feature hierarchy nor a separate collection of acceptance criteria is needed to describe the delivered system.

## Behaviour: `spec.json`

Here is a small quotation service. All three JSON examples below describe the same system.

```json
{
  "emery": 12,
  "requirements": [
    {
      "id": "REQ-006",
      "subject": "delivery.quote",
      "statement": "A customer can obtain the delivery charge for a parcel under the applicable tariff.",
      "scenarios": [
        {
          "id": "SCN-001",
          "name": "Quote a parcel at the weight limit",
          "given": [
            "The destination is in zone A",
            "The parcel weighs 2 kilograms"
          ],
          "when": "The customer requests a delivery quotation",
          "then": [
            "The charge is the zone A rate for parcels up to and including 2 kilograms",
            "The quotation identifies the currency of the charge"
          ]
        }
      ]
    }
  ]
}
```

**Describe an observable behaviour, not its wiring.** Keep the subject, statement and at least one scenario. A format is behaviour when the client needs it, for example a CSV file their accounting system accepts. An exact response schema belongs in a contract. If the encoding is immaterial to the client, leave it to the adapter.

Each scenario has a descriptive name, zero or more `given` conditions, one `when` action or event and one or more `then` outcomes. Each line is non-blank. All outcomes must hold; one check can establish several. A scenario is a concrete acceptance example, not a second place to maintain the tariff table.

### Scenario identity

Today a [check names a scenario by position](../wit/emery.wit#L200-L215). Inserting an example ahead of it changes that number. Instead use `REQ-006/SCN-001` in review and verification. `SCN-001` on another requirement is unrelated. Neither name nor position is identity.

- Keep the ID when rewording, reordering or revising the same example. A new independently testable case gets a new ID. Show additions, revisions and withdrawals explicitly; do not treat a move as a withdrawal.
- The engine assigns IDs, not the model. Within each requirement, resolve new scenario placeholders in proposed order above the highest number in its reachable history. Never reuse a retired ID. A new requirement starts at `SCN-001`. If continuity is ambiguous, ask the author.
- The **requirement** is still the unit of change and conflict. Two open changes editing different scenarios of one requirement still need reconciliation. There are no independent scenario operations, work items keyed by scenario or automatic scenario merges.

## Architecture decisions: `design.json`

```json
{
  "emery": 12,
  "decisions": [
    {
      "id": "ADR-002",
      "title": "Use synchronous HTTP for interactive requests",
      "context": "Our checkout clients need an immediate answer and cannot receive callbacks.",
      "decision": "Use synchronous HTTP for interactive client requests.",
      "consequences": [
        "Clients need no callback service.",
        "A slow dependency can delay checkout."
      ]
    }
  ]
}
```

An ADR records a significant architectural choice, not a behaviour-to-handler mapping. Context explains the problem and reasons for the choice. Consequences describe the benefits and costs the operator identified; leave the list empty rather than invent them. The choice binds the build, but a consequence is not an acceptance criterion.

Keep only decisions in force. When a change supersedes a choice, retire the old ADR and add its replacement under a new ID. Git and the change store preserve history. A clarification of the same choice keeps its ID. Retiring a requirement does not retire an ADR.

### What the target adapter decides

Give the adapter the complete approved specification. It must respect the operator's decisions and contracts. For everything else, use deterministic target conventions where available, then build judgement where necessary. Do not turn the adapter's defaults into new ADRs or write them back into `spec/`. For example:

- **An interface is prescribed.** If a supplied OpenAPI contract specifies `GET /delivery/quote`, the adapter reads the method and path from that definition in code. Do not duplicate them in an ADR or a requirement. The same applies to a message contract that fixes a topic.
- **Only the response is prescribed.** In the example below the schema fixes the response, not the route. The ADR requires synchronous HTTP. The adapter can choose the route and handler by convention.
- **An obligation is unclear or unsupported.** If the client requires compatibility but the definition is missing, or the adapter cannot establish which operation implements a behaviour, report the gap. Do not substitute a default for a required interface.

An observed registration in legacy code remains evidence for analysis, not a commitment to reproduce it. This supersedes the grammar 11 rule in `AGENTS.md` that the engine binds a surveyed trigger to a requirement. Keep target-specific routing types out of the shared grammar.

## Authoritative definitions: `contracts.json`

```json
{
  "emery": 12,
  "contracts": [
    {
      "id": "CON-001",
      "name": "Delivery tariffs",
      "description": "The inclusive upper weight limit and delivery charge for each zone.",
      "requirements": ["REQ-006"],
      "content": "| Zone | Up to and including (kg) | Charge (minor units) | Currency |\n| --- | --- | --- | --- |\n| A | 2 | 500 | GBP |\n"
    },
    {
      "id": "CON-002",
      "name": "Quotation response schema",
      "description": "The JSON Schema the checkout client requires.",
      "requirements": ["REQ-006"],
      "content": "```json\n{\"type\":\"object\",\"required\":[\"charge\",\"currency\"],\"properties\":{\"charge\":{\"type\":\"integer\"},\"currency\":{\"type\":\"string\"}}}\n```\n"
    }
  ]
}
```

Decoded, `CON-001` reads as this Markdown table:

```markdown
| Zone | Up to and including (kg) | Charge (minor units) | Currency |
| --- | --- | --- | --- |
| A | 2 | 500 | GBP |
```

Both contracts name `REQ-006`. One fixes the business tariff and the other fixes the response shape. The requirement needs no knowledge of either format. Preserve the contract ID across revisions and moves. A different obligation gets its own ID.

**Content is inline Markdown.** A table, a list or a fenced block can carry a tariff, a schema or a message format. Keep each contract to one definition a reader can review: split a large document into several contracts, each naming the requirements it governs, rather than embedding it whole. The engine never parses or renders the content. It compares it byte for byte and hands it to the target adapter as written.

**Why not files?** A file outside `contracts.json` needs a pin to prove its bytes, a check that the file matches the pin at every step, and an attachment beside each stored change. Inline content needs none of these: the record is the definition, so editing the definition edits the record, and Git and review see it directly.

`requirements` lists distinct requirement IDs to which the contract applies. Reserve `[]` for an explicitly system-wide contract, never an unknown mapping. A contract can cover several behaviours. Its list defines the scope of conformance checks, not a positional mapping between requirements and operations within a document.

### Evidence, obligation and proof

Finding an OpenAPI document in a legacy repository tells us something about the old system. It becomes a contract only if the operator or an authoritative source requires compatibility. A citation explains why a record exists; it cannot impose that obligation. Today's source claim called [`contract`](../wit/emery.wit#L67-L90) describes an observed registration. Distinguish it from a binding contract when revising the source interface.

| Concern | Who answers it | Example |
| --- | --- | --- |
| Authority | Author and source reconciliation | Must the new service honour this tariff? |
| Binding | Engine | Is this the exact text that was reviewed? |
| Conformance | Verification against the implementation | Does a 2 kg zone A parcel actually cost £5.00? |

Resolve authority before comparing content. Compare winning definitions by their bytes, not by source label. Missing mandatory content or conflicting winners stop authoring. A description, a URL or a model's reconstruction cannot substitute for the definition.

Content is verbatim, non-blank UTF-8 text after JSON decoding. It lives in `contracts.json` with the rest of the specification, so the checks that hold the three documents to what was reviewed hold it too. Only the engine writes `spec/`.

### Change a contract without rewriting its consumers

Suppose `CON-001` also names the charging and refund requirements. [Change 151](0005-change-driven-delivery.md#change-151-revise-a-tariff) raises the zone A charge from 500 to 525 minor units. Its two sides differ only in one row of `CON-001`'s content. Neither the quotation requirement nor the HTTP decision needs rewording.

1. Resolve references against the **complete** system. A surviving contract cannot name a retired requirement. Amend or retire it explicitly; never remove the last link automatically and thereby broaden its scope.
2. For each added, revised or retired contract, take the union of its scope before and after the change. Include all requirements on a side where the contract is system-wide. Show the affected behaviours separately from the edited records. A change of scope matters even if the content stays the same.
3. Give the target the reviewed definitions and the affected obligations. Check the contract and its consumers, including unchanged scenarios and applicable decisions. A test of the example must now expect £5.25, not read the answer from the implementation. Holding the reviewed text alone cannot establish conformance. Missing conformance evidence cannot count as a pass.

If a scenario itself promises £5.00, the tariff change alone is insufficient. Surface the conflict; do not silently rewrite the scenario to make the build pass.

## Shared WIT grammar

**`emery:spec/types` owns the records.** Both `emery:adapter/target` and [the change grammar](0005-change-driven-delivery.md#wit-data-model-for-review) import these types. Neither needs the other's operations. The package is data only. This draft is not a shipped interface.

```wit
package emery:spec@0.1.0;

interface types {
  record scenario {
    id: string,
    name: string,
    given: list<string>,
    when: string,
    then: list<string>,
  }

  record requirement {
    id: string,
    subject: string,
    statement: string,
    scenarios: list<scenario>,
  }

  record decision {
    id: string,
    title: string,
    context: string,
    decision: string,
    consequences: list<string>,
  }

  record contract {
    id: string,
    name: string,
    description: string,
    /// The behaviours this definition governs. Empty only for system-wide scope.
    requirements: list<string>,
    /// The definition, as verbatim Markdown text.
    content: string,
  }

  record specification {
    requirements: list<requirement>,
    decisions: list<decision>,
    contracts: list<contract>,
  }
}
```

`specification` carries the three lists. Git stores one list per document with its grammar stamp; a change states its stamp once for both sides. JSON represents `content` as a string. Empty lists stay explicit. Code checks the invariants WIT cannot express. The target receives the complete resolved specification, never unresolved placeholders.

## Moving from grammar 11

This is a breaking change to the engine, adapter contract, SDK, checks and fixtures, including first-party adapters outside this repository. Settle the shared grammar before building the change store. Do not pass grammar 12 assignments to grammar 11 adapters.

- **Read explicitly.** Distinguish a valid old pair from an incomplete new specification. Never infer an empty catalogue from a missing grammar 12 document. Keep grammar 10 legacy. Do not upgrade on read or silently reinterpret an old open change.
- **Propose a reviewed conversion.** Preserve requirement IDs and the IDs of continuing architectural choices. Assign initial scenario IDs in existing order, keep each old `then` as one outcome and review descriptive names. Do not split prose heuristically. Review which old triggers and interface details in decisions are binding. Move those definitions into contracts under new IDs, not into ADRs. Leave unconstrained implementation choices to the adapter.
- **Preserve exact content.** Use the existing [bound-data reader](../crates/adapter/src/bound.rs) to lift each versioned block out of prose. For a bound file, check its pin in the target base first; refuse a file that is not UTF-8 text. Place the bound data or file bytes in the contract's content as one fenced Markdown block, tagged by its format and fenced longer than any backtick run inside, so the bytes survive unchanged within valid Markdown. Refuse blank data. Ask the operator whether a large definition should be split into several contracts; never split it automatically. Retain origin as evidence. Review each contract's scope with the operator, using old links as evidence only. Equal bytes alone do not establish shared business identity. Refuse a malformed block or missing file.
- **Publish together.** Review the complete conversion, rebuild and verify before advancing Git. No mixed-grammar commit. An old change must be reconciled against the converted specification and approved afresh.

## Questions for implementation

- How should the author confirm scenario continuity when one example splits into several, or several become one?
- When a contract covers several operations and behaviours, what extra information, if any, does a concrete adapter need to match them deterministically? Keep this separate from ADRs.
- How should a target report conformance to a contract format it cannot check directly? Start with actual consumers, not a universal schema or rules language.
- When conversion copies a bound file that code still reads, the file stays as part of the implementation and the contract becomes the authority. How should verification notice the two drifting apart? Never move or delete the file behind the implementation's back.

## Issues to review

When a rule or example changes, check the corresponding work under [the system specification Goal](https://github.com/augentic/emery/issues/561) and the changes that use it.

| Design change | Issues to check |
| --- | --- |
| Shared types and Git documents | [Record types](https://github.com/augentic/emery/issues/567), [three-document reader](https://github.com/augentic/emery/issues/568), [change grammar](https://github.com/augentic/emery/issues/574) |
| Behaviour and scenario identity | [Authoring](https://github.com/augentic/emery/issues/576), [ID allocation](https://github.com/augentic/emery/issues/578), [adapter checks](https://github.com/augentic/emery/issues/571), [review](https://github.com/augentic/emery/issues/579) |
| Decisions, evidence and who chooses an interface | [Source adapters](https://github.com/augentic/emery/issues/570), [decisions and contracts](https://github.com/augentic/emery/issues/577), [target adapters](https://github.com/augentic/emery/issues/571) |
| Contract content and scope | [Inline content](https://github.com/augentic/emery/issues/599), [affected behaviours](https://github.com/augentic/emery/issues/572), [conformance](https://github.com/augentic/emery/issues/583) |
| Moving from grammar 11 | [Conversion review](https://github.com/augentic/emery/issues/573), [verified conversion](https://github.com/augentic/emery/issues/586), [local examples](https://github.com/augentic/emery/issues/587) |

For changes to how a request carries these records between stores, see [the change-driven delivery issues](0005-change-driven-delivery.md#issues-to-review).
