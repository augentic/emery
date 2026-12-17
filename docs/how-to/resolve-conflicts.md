# Set authority ranks and resolve source conflicts

This guide shows how to configure source authority ranks (`rank`) so higher-authority sources override lower-authority ones, and how to resolve a disagreement between sources tied at the top rank, which `emery specify` refuses to settle (`proposal-unresolved`).

## Contents

- [Understand default authority ranks](#understand-default-authority-ranks)
- [Override authority rank in `emery.toml`](#override-authority-rank-in-emerytoml)
- [Divergence and conflict](#divergence-and-conflict)
- [Resolve a conflict](#resolve-a-conflict)
  - [Option 1: Correct the contradicting source](#option-1-correct-the-contradicting-source)
  - [Option 2: Assign distinct `rank` values in `emery.toml`](#option-2-assign-distinct-rank-values-in-emerytoml)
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
- **Conflict (tie at the top rank):** Two or more disagreeing sources share the top rank (for example, two `documentation` sources both at `rank = 2`). Emery refuses to guess. The run stages nothing and fails with `proposal-unresolved`, naming every conflicted requirement with each competing statement, its sources, kind, and rank:

  ```text
  error proposal-unresolved: the sources leave the proposal unresolved, so nothing was staged or saved:
  - `greeting.behaviour` (REQ-001) is in conflict between sources tied at the top rank: docs (documentation, rank 2, `greeting.behaviour`): GET /greeting returns the static string 'hello, world'. | rfc (documentation, rank 2, `greeting.behaviour`): GET /greeting returns the static string 'howdy'.
    hint: correct the named sources, or change a source's `rank` in `emery.toml`, then re-run `emery specify` with the same configuration
  ```

The same refusal lists, at once, any claim that could revise or withdraw two standing records, and any scenario whose outcome no source evidences.

---

## Resolve a conflict

### Option 1: Correct the contradicting source

Edit the outdated source so the sources agree, or remove the contradicting inline `--description`, then run `emery specify` again with the same configuration.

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

Run `emery specify` again. `rfc` (`rank = 1`) now wins over `docs` (`rank = 2`): a divergence, which Emery proposes.

---

## See also

- [Synthesis, authority, and the technology boundary](../explanation/synthesis-and-authority.md#3-authority-ranks-and-reconciliation) — how agreement classes and authority ranks work.
- [Configuration (`emery.toml`)](../reference/config.md#authority-rank-defaults) — `rank` field reference.
