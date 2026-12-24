# Set authority ranks and resolve source conflicts

This guide shows how to configure source authority ranks (`rank`) so higher-authority sources override lower-authority ones, and how to resolve a disagreement between sources tied at the top rank, which `emery change` refuses to settle (`proposal-unresolved`). It also shows what to do when a saved change request no longer applies to what is current.

## Contents

- [Understand default authority ranks](#understand-default-authority-ranks)
- [Override authority rank in `emery.toml`](#override-authority-rank-in-emerytoml)
- [Divergence and conflict](#divergence-and-conflict)
- [Resolve a conflict](#resolve-a-conflict)
  - [Option 1: Correct the contradicting source](#option-1-correct-the-contradicting-source)
  - [Option 2: Assign distinct `rank` values in `emery.toml`](#option-2-assign-distinct-rank-values-in-emerytoml)
- [Resolve a saved change that no longer applies](#resolve-a-saved-change-that-no-longer-applies)
- [See also](#see-also)

---

## Understand default authority ranks

When two sources make different statements about the same requirement, Emery compares their **authority ranks** (`1` is the highest authority; lower numbers outrank higher numbers).

If you omit `rank` on a `[[source]]` entry, Emery uses the default rank for the adapter's kind:

| Adapter kind | Default `rank` | Typical adapters |
| --- | --- | --- |
| `intent` | `1` (highest) | `emery:intent` |
| `documentation` | `2` | `emery:documentation` |
| `behaviour` | `3` | `emery:typescript`, `emery:python` |

By default, an `intent` prompt (`rank = 1`) overrides `documentation` (`rank = 2`), which in turn overrides existing code (`behaviour`, `rank = 3`). Every source of a run outranks the target's current documents, whatever its rank, so a change always revises what it matches.

---

## Override authority rank in `emery.toml`

Set `rank` (a positive integer `>= 1`) on any `[[source]]` entry in `emery.toml` to customize priority.

For example, if you are extracting behaviour from production TypeScript code (`rank = 3`) alongside an older internal wiki (`emery:documentation`, default `rank = 2`), and you want the production code to win whenever they disagree, assign `rank = 4` to the wiki:

```toml
[[source]]
name = "production-api"
adapter = "emery:typescript@0.39.0"
path = "src/"
# Uses default behaviour rank = 3

[[source]]
name = "legacy-wiki"
adapter = "emery:documentation@0.39.0"
path = "wiki/"
rank = 4
```

Now `production-api` (`rank = 3`) outranks `legacy-wiki` (`rank = 4`).

---

## Divergence and conflict

When sources disagree on a requirement, one of two things happens:

- **Divergence (one winner at the top rank):** One agreement class holds the unique highest authority rank. Emery proposes the winning statement; the losing sources are cited in the proposal's `citations`, and the scenarios follow the winner.
- **Conflict (tie at the top rank):** Two or more disagreeing sources share the top rank (for example, two `documentation` sources both at `rank = 2`). Emery refuses to guess. The run saves nothing and fails with `proposal-unresolved`, naming every conflicted requirement with each competing statement, its sources, kind, and rank:

  ```text
  error[proposal-unresolved]: the sources leave the proposal unresolved, so nothing was saved:
  - `greeting.behaviour` (REQ-001) is in conflict between sources tied at the top rank: docs (documentation, rank 2, `greeting.behaviour`): GET /greeting returns the static string 'hello, world'. | rfc (documentation, rank 2, `greeting.behaviour`): GET /greeting returns the static string 'howdy'.
    hint: correct the named sources or change a source's `rank` in `emery.toml`, then re-run `emery change`
  ```

The same refusal lists, at once, any claim that could revise or withdraw two standing records, and any scenario whose outcome no source evidences.

---

## Resolve a conflict

### Option 1: Correct the contradicting source

Edit the outdated source so the sources agree, or remove the contradicting inline `--description`, then run `emery change` again with the same configuration.

### Option 2: Assign distinct `rank` values in `emery.toml`

If both sources must remain as written (for example, an authoritative RFC and an older README, both read by `emery:documentation`), give the authoritative source a higher rank (lower integer) in `emery.toml`:

```toml
[[source]]
name = "rfc"
adapter = "emery:documentation@0.39.0"
path = "docs/rfc.md"
rank = 1

[[source]]
name = "docs"
adapter = "emery:documentation@0.39.0"
path = "docs/greeting.md"
rank = 2
```

Run `emery change` again. `rfc` (`rank = 1`) now wins over `docs` (`rank = 2`): a divergence, which Emery proposes.

---

## Resolve a saved change that no longer applies

A saved change request holds the records it edits as they stood when it was authored. Another change may land first. Review the request against what is current:

```bash
emery show change 142
```

If the change still applies, the review shows the complete proposal. Each of these sections appears when it applies, and both can appear together:

- **`## The base moved`:** the target moved after the change was authored, so the review shows a new proposal ID. Review the complete proposal again, since an earlier approval named the old ID. The section says whether every operation still applies, or names those that change nothing because what is current holds them already.
- **`## Additions to compare`:** Git added records after the change was authored. They are listed beside the change's own additions. Emery never matches them, even when two records describe the same behaviour under different IDs. If they overlap, author the change again over the current specification.

If the change no longer applies, the review is refused, and nothing is written:

- `proposal-unresolved` names each record whose edit conflicts with what is current: the current record matches neither the change's original nor its replacement, for example a requirement another change reworded, or a record the change edits is now retired. When no edit conflicts, it names a link the result breaks instead, such as an untouched contract naming a requirement the change retires. Compare a named requirement or decision with `emery show spec` and `emery show design`, and a named contract with `spec/contracts.json` at the current commit.
- `revision-not-found` means the target repository no longer holds the commit the change was authored at, or what is current does not descend from it.

For an open local change with overlapping edits, decide which conflicts to keep. **An omitted conflict drops that edit from the request.** It does not retire the current record. Restate only the conflicting edits you want, using the same number. For example, if another delivery added a count to `CON-003` and your change sorted that response, use your configured `intent` source:

```bash
emery change 142 --reconcile -d intent="Sort exported orders by id, keeping the orderCount."
emery show change 142
```

Check `dropped conflicting edits` in the reconciliation output. If it lists additions, compare those added in Git with those added by this change. **The next review lists only later Git additions.** If two additions describe the same behaviour, resolve the overlap before approval. Emery never merges them automatically.

Review the complete proposal. Use only the new review's build command after approval. Emery keeps unaffected edits byte for byte. Make unrelated edits separately with an ordinary refinement. If no edit would remain, run `emery change 142 --abandon` instead.

For `revision-not-found`, abandon the request and author it again over the current specification. Reconciliation cannot restore missing history. If the store cannot prevent concurrent overwrites, author a new request rather than retrying reconciliation. The shipped runtime reads GitHub changes but does not write them.

---

## See also

- [Synthesis, authority, and the technology boundary](../explanation/synthesis-and-authority.md#3-authority-ranks-and-reconciliation) — how agreement classes and authority ranks work.
- [Configuration (`emery.toml`)](../reference/config.md#authority-rank-defaults) — `rank` field reference.
- [`emery show change`](../reference/cli/show.md#reviewing-a-saved-change-emery-show-change) — what the review of a saved change shows.
- [Resolving a change request](../explanation/revision-lifecycle.md#resolving-a-change-request) — how a saved change is applied to what is current.
