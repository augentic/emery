# `emery show`

This page is the CLI reference for `emery show`, which renders a Markdown projection (or typed JSON envelope) of `spec` or `design` from what is current for a target, or of a saved change request resolved against what is current as `change <number>`, a completed one as it was delivered. It is for developers and operators reviewing specifications, designs, and changes, and approving a change's proposal for a build.

## Contents

- [Synopsis](#synopsis)
- [Description](#description)
  - [Reading what is current](#reading-what-is-current)
  - [Reviewing a saved change (`emery show change`)](#reviewing-a-saved-change-emery-show-change)
  - [Output behaviour and front matter](#output-behaviour-and-front-matter)
- [Options](#options)
- [JSON output](#json-output)
- [Errors and recovery](#errors-and-recovery)
- [See also](#see-also)

---

## Synopsis

```bash
emery show spec
emery show design
emery show spec --config [<path>]    # name the [target] in another file
emery show change <number>           # resolve a saved change request against what is current, or show its delivery
```

---

## Description

`emery show` renders a read-only Markdown projection of one of three artifacts for the target the `[target]` table of `--config [<path>]` (or the project-root `emery.toml`) names. A run naming no target is refused with `build-target-required`.

- **`spec`:** Current behavioural requirements, each with its scenarios: ID, name, conditions, action and outcomes.
- **`design`:** Current architectural decisions with their context, choice and consequences.
- **`change <number>`:** A saved [change request](../../explanation/revision-lifecycle.md#resolving-a-change-request), resolved against what is current into one complete proposal, or, once completed, shown as delivered.

### Reading what is current

`spec` and `design` read the tip of the target's result branch `emery/<target>` if it exists. Otherwise they read the commit the repository stands at. Nothing in `.emery/storage/` decides it.

Both commands validate the whole [system specification](../../glossary.md#system-specification), `spec.json`, `design.json` and `contracts.json` together under `spec/`. A missing `contracts.json` is an error, not an empty list of contracts. A document carrying a field the format lacks, such as a version, or a field given twice, is malformed, and so is a document not laid out exactly as Emery writes it. A contract referencing an unknown requirement prevents either view. Neither command renders contract content or rewrites the files.

### Reviewing a saved change (`emery show change`)

`emery show change <number>` reads the change request numbered `<number>` whole from the store `[change] store` names ([`local`](../config.md#the-change-table) by default). It resolves an open or abandoned request against what is current for the target the `[target]` table names, as `spec` selects it, and shows the one complete proposal that results. A completed request is shown as delivered instead (see [Reviewing a completed change](#reviewing-a-completed-change)). The review writes nothing: no commit, no store update, and no change to the request's `authored-at` commit. It reads no source and asks no model.

Each original record the request holds is compared byte for byte with the record of its ID that is current. Additions take permanent IDs above every ID the target's history has held. A change is one unit of review, however many work items divide it. Use the review command `emery change` printed: with `--config changes.toml`, both select the target in `changes.toml`, or the project target if that file names only sources. An abandoned request is still resolved and shown, with its state, and never ends with a build command.

The Markdown opens with front matter naming the change number, its state (`open`, `completed` or `abandoned`), the proposal ID, the target, the commit the request was authored at (`authored-at`) and the commit it was resolved against (`base`). For a completed change it also names the commit that delivered it (`commit`), and for a milestone the change it was opened from (`milestone-of`). Then come:

1. **`# Change <number>: <title>`:** for a milestone, a line naming the change it was opened from; the request's intent and `## Work items`, each naming the records it groups. A placeholder shows the ID it took, as in `REQ-006 (REQ-NEW-1)`.
2. **`## Milestones`**, only for an open change the [`[plan]` table](../config.md#the-plan-table) divides: each milestone in delivery order, with the records it holds and how many requirements, scenarios and recorded examples it adds. The proposal the review shows is still the whole change. See [Milestones](#milestones).
3. **`## Delivered`**, for a completed change alone, in place of the next two sections: the commit that delivered the proposal and the `base` it was built over.
4. **`## The base moved`**, only when `base` differs from `authored-at`. The proposal ID binds the new base, so the change needs a fresh review. The section says whether every operation still applies, or names those that change nothing because what is current holds them already.
5. **`## Additions to compare`**, only when Git added records after `authored-at`. Those records are listed beside the request's own additions, and are never matched to them, even when they describe the same behaviour under another ID. If one overlaps, author the change again over the current specification.
6. **`# Changes`:** the summary line, then one `##` section per operation, matching requirements, decisions, and contracts by ID. `## Add <ID>` shows the new record, `## Retire <ID>` the old one, and `## Change <ID>` both, under **Before** and **After**. Each record sits one level below its section: a requirement as `emery show spec` renders it (`### Requirement:`), a decision as `### ADR-NNN:` with its context and decision under `####`, and a contract as `### CON-NNN:` with the requirements it applies to and its definition under `####`. A changed requirement opens with its scenarios added, revised and withdrawn, each by `SCN-NNN` (`Scenarios: add SCN-004; revise SCN-002; withdraw SCN-003`). Moving a scenario changes none of these. A changed contract whose definition differs opens with a line diff of it, in a `diff` code block. Lines compare with their endings: a changed line ending shows as a removed and an added line, and a line with no final newline is followed by `\ No newline at end of file`.
7. **`# Affected behaviours`**, only when a contract changes: every requirement the contract applies to before or after the change, edited or not. Verify each against the proposed contracts.
8. **Unproven requirements**, after affected behaviours and before the proposed documents: one line naming each proposed requirement no [recorded example](../../explanation/builds.md#recorded-examples) names, as in `Unproven requirements, with no recorded example: REQ-002, REQ-006`. The line is omitted when there are none. An unproven requirement's checks rest on the build's own tests or a model's reading.
9. The complete proposed `# Specification`, `# Design` and `# Contracts`.

#### Milestones

A milestone lists the records it holds as the request names them, so an addition keeps its placeholder:

```markdown
## Milestones

The `[plan]` table divides this change into 2 milestones, delivered in order. The proposal below is still the whole change.

1. REQ-NEW-1, REQ-NEW-2, ADR-NEW-1, CON-NEW-1: adds 2 requirements, 3 scenarios and 0 recorded examples
2. REQ-NEW-3, CON-NEW-1, CON-NEW-2: adds 1 requirement, 1 scenario and 1 recorded example
```

Each record of the change is in one milestone:

- A requirement goes with its stem, as the `[plan]` table orders and sizes them. A changed or retired requirement goes by the stem of its subject and counts against `budget`.
- A recorded example goes with the requirement it names.
- A definition contract goes with the first milestone that holds a requirement it names, naming only the requirements delivered by then, and each later milestone that holds another widens it. It is listed again in each milestone that widens it.
- A contract the change edits or retires is placed by the requirements its original or its replacement names.
- A contract that names no requirement of the change, and every decision, goes with the first milestone. That includes a contract that names no requirement at all, and one that names only requirements the change leaves alone.

The counts are of what a milestone adds: new requirements, their scenarios and scenarios added to a changed requirement, and new recorded examples.

The milestones are worked out from the saved change and the `[plan]` table at each review. The review still writes nothing and asks no model. Each milestone's specification, with the milestones before it applied to what is current, is held to every rule a specification keeps. A cut that breaks one, such as a contract edited away from a requirement an earlier milestone retires onto one a later milestone adds, is a `server_error` naming the milestone and the record.

[`emery change <number> --milestone`](change.md#numbered-changes) opens the first milestone listed as a change of its own, holding exactly its records. For an open change the `[plan]` table divides, the text output ends with the command that opens its next milestone, in place of a build command, carrying the run's `--config`:

```text
Open its next milestone as a change of its own with `emery change 3 --milestone --config changes/csv.toml`.
```

Once a milestone is built and published, the next `--milestone` run carries the larger change forward past it before it opens another, and the larger change's own review ends with its build command once what is left is no longer divided. An open change that still holds records a completed milestone delivered is refused (`proposal-unresolved`), naming the milestone and the `emery change <number> --milestone` command that brings it up to date, carrying the run's `--config`.

A milestone's review names the change it was opened from and, unless the `[plan]` table divides it in turn, ends with its own build command. For any other open change, the text output ends with the one command that builds exactly this proposal, carrying the run's `--config`:

```text
Build exactly this proposal with `emery build --change 3 --proposal 5e1f9a0c… --config changes/csv.toml`.
```

That line is the approval: [`emery build`](build.md) builds only the proposal ID it names, and refuses once the change or what is current moves. The JSON `body` holds the Markdown alone.

If the request no longer applies, the review is refused rather than guessed:

- **`proposal-unresolved`:** an edit the request makes conflicts with what is current, or the result breaks a link, such as a contract naming a retired requirement. An edit conflicts when the current record matches neither the request's original nor its replacement, for example because another change edited the same requirement, or when a record the request edits is now retired. An edit that is already applied is no conflict. The message names each conflicting record, or, when no edit conflicts, a link the result breaks.
- **`revision-not-found`:** the target repository no longer holds the `authored-at` commit, or what is current does not descend from it.

Reconcile overlapping edits of an open local change with `emery change <number> --reconcile <source>...`. For missing history, author the change again over the current specification. See [Resolve a saved change that no longer applies](../../how-to/resolve-conflicts.md#resolve-a-saved-change-that-no-longer-applies).

#### Reviewing a completed change

A completed change is reviewed as it was delivered, not against what is current. The change store records the proposal and the commit that delivered it. The review first proves that delivery from Git, as a [retried build](build.md#retrying-a-published-change) does: the result branch reaches the commit, the commit's message carries the receipt of that delivery, and its first parent and `spec/` resolve to the recorded proposal ID. It then resolves the request against that first parent, as its build did, and shows the result: `proposal` is the approved ID, `base` is the first parent, and `# Changes` lists what the delivery commit changed, each addition under the ID it was delivered as. A later delivery that edits the same records changes nothing in this review. There is no build command: a completed change is never built again.

A delivery that cannot be shown is refused, and no proposal is printed:

- **`revision-not-found`:** the result branch no longer reaches the recorded commit. The message names the change and the proposal and commit the store records; [`emery change <number>`](change.md) still prints them.
- **`bad_request`:** the result branch reaches the commit, but its message carries no receipt of that delivery, or it does not resolve to the recorded proposal. The message says the delivery cannot be confirmed.

### Output behaviour and front matter

In default `text` mode, `emery show` writes **only** the Markdown document to `stdout` with no status prefix line, so you can redirect it cleanly to a file (`emery show spec > spec.md`).

For `spec` and `design`, the Markdown begins with YAML front matter naming the Git commit read:

```markdown
---
commit: 9f8e7d6c…
---
```

---

## Options

| Option | Short | Description |
| --- | --- | --- |
| `<spec\|design\|change>` | — | Artifact to render, as a subcommand. |
| `<number>` | — | `change` only: the change's number in the change store. |
| `--config [<path>]` | `-c` | Configuration file containing the `[target]` (defaults to `emery.toml` when `<path>` is omitted; discovered automatically for bare `show`). For `change`, its `[change]` table names the store and its `[plan]` table divides an open change into milestones; a file with no `[target]`, `[change]` or `[plan]` table takes the project-root `emery.toml`'s. |
| `--format <text\|json>` | — | Output format (`text` outputs raw Markdown; `json` wraps the Markdown and typed document in a JSON object). |

---

## JSON output

For the current `spec` or `design`, `--format json` writes a single JSON object to `stdout` (see [CLI output shapes](../cli-output-shapes.md#emery-show-specdesignchange)):

| Field | Type | Description |
| --- | --- | --- |
| `revision` | `string` | The commit read. |
| `body` | `string` | Complete Markdown projection (identical to `text` mode output). |
| `document` | `object` | The selected requirements or design document as typed JSON. |

For `change`, `revision` is the proposal ID, and `document` carries the change number and the proposal ID together, beside the change list, affected behaviours, unproven requirements, intervening records and complete proposed documents. A completed change's `document` also carries `commit`, the commit that delivered it, and an open change the `[plan]` table divides carries `milestones`. [CLI output shapes](../cli-output-shapes.md#emery-show-change-number) lists every field.

---

## Errors and recovery

| Error code | Exit | Cause | Recovery |
| --- | --- | --- | --- |
| `build-target-required` | `1` | No `[target]` table in `--config` or `emery.toml`. | Add `[target]` to `emery.toml`, or pass `--config <path>` naming one. |
| `spec-not-generated` | `2` | The target repository is absent or has no commit. A new target `emery change` has started is not refused: its first commit holds an empty specification, which `show spec` prints. | Open the target's first change with `emery change`. |
| `target-unmanaged` | `1` | The target's commit holds code and no `spec/`. | Name a new `[target]`. |
| `revision-not-found` | `2` | `emery show change`: the target repository no longer holds the commit the request was authored at, or what is current does not descend from it; or, for a completed change, the result branch no longer reaches the commit that delivered it. Otherwise, the target `repository` URL could not be found. | For an open or abandoned change, author the change again over the current specification. For a completed change, read what the store records with `emery change <number>`, or restore the result branch. Otherwise check `repository` in `emery.toml`. |
| `bad_request` | `1` | `emery show change`: a completed change's recorded commit carries no receipt of that delivery, or does not resolve to the recorded proposal, so the delivery cannot be confirmed. | Read what the store records with `emery change <number>`, and inspect the named commit. |
| `proposal-unresolved` | `1` | `emery show change`: an edit conflicts with what is current, or the result breaks a link; or an open change still holds records a completed milestone delivered, the message naming the milestone. | Compare the named records with the current specification. Reconcile overlapping edits of an open local change, then review again. Otherwise author a new change. For a delivered milestone, run the `emery change <number> --milestone` command the message names, then review again. |
| `not_found` | `2` | `emery show change`: the change store holds no change of that number. | List the open changes with `emery change --list`. |
| `spec-incomplete` / `spec-malformed` / `spec-ambiguous` | `1` | A missing document, an invalid record, link or field, a document laid out otherwise than [Emery writes it](../../glossary.md#system-specification), or an unexpected entry in `spec/`. | Restore a complete, valid set of documents on a branch you own, then select that commit. |
| `server_error` | `3` | The change store cannot be opened, or a change in it cannot be read whole. Or the `[plan]` table cuts a milestone into a specification that breaks a rule: the message names the milestone and the record. | Check `[change] store` in `emery.toml`. For a milestone, change `[plan] order` or `budget`. |

---

## See also

- [`emery change`](change.md) — open and refine the changes `emery show change` reviews.
- [`emery build`](build.md) — build and verify the proposal a review approved.
- [CLI output shapes](../cli-output-shapes.md#emery-show-specdesignchange) — the current documents and the review of a saved change.
