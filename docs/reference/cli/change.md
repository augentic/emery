# `emery change`

This page is the CLI reference for `emery change`, which saves numbered change requests to a target's system specification (`spec.json`, `design.json` and `contracts.json`) from configured source adapters or example files, and reads, lists, and abandons them. It is for developers and operators starting a new target or changing an existing one.

## Contents

- [Synopsis](#synopsis)
- [Description](#description)
  - [The target](#the-target)
  - [Numbered changes](#numbered-changes)
  - [What the target holds](#what-the-target-holds)
  - [What changes and what is kept](#what-changes-and-what-is-kept)
  - [When nothing is saved](#when-nothing-is-saved)
- [The `emery.toml` config](#the-emerytoml-config)
- [Options](#options)
- [JSON output](#json-output)
- [Text output](#text-output)
- [Errors and recovery](#errors-and-recovery)
- [See also](#see-also)

---

## Synopsis

```bash
emery change -d intent="Retire CSV order export."   # open a change from one configured source
emery change <source>... [--description <source>=<text>]
emery change --config [<path>]
emery change <number> -d intent="Keep the JSON count."  # refine open change <number>
emery change <number> --reconcile <source>...        # restate only conflicting edits
emery change <number> --example <file>...           # add recorded examples, with no model turn
emery change <number> --milestone                   # open its next milestone as a change
emery change --list                                 # the target's open changes
emery change <number>                               # read one saved change, in any state
emery change <number> --abandon                     # abandon it; Git is unchanged
emery change <number> --abandon --confirm <destination>  # write to a remote store's destination
```

---

## Description

`emery change` resolves what is current for the target, runs your configured source adapters concurrently, and matches their claims to the target's requirements, decisions, and contracts by record, under [authority rank](../../explanation/synthesis-and-authority.md). It saves the result as a [change request](../../glossary.md#change-request) in the configured change store, outside the target's repository, under its own number. Nothing is committed. For a new target, `change` first commits an empty specification to the repository Emery keeps for it.

Review a change with [`emery show change <number>`](show.md). The review resolves it against what is current, numbers its additions, and prints the one command that builds exactly that proposal: [`emery build --change <number> --proposal <id>`](build.md). For a change the `[plan]` table divides, it prints instead the `emery change <number> --milestone` command that opens its next milestone.

You can provide sources on the command line, in [`emery.toml`](../config.md), or both. A command-line `<source>` is either an exact adapter reference (`namespace:name@version`) or the `name` of a `[[source]]` the config file sets:

- **Positional `<source>`:** Adds a workspace-backed source that reads files from your project directory (read-only). An adapter reference's source name defaults to the adapter's package name (`typescript` for `emery:typescript@1.2.0`).
- **`--description <source>=<text>` (`-d`):** Adds an inline text source passed directly to the adapter without lending any filesystem directory.
- **A configured source by name:** `-d intent="…"` or a positional `docs` takes that `[[source]]` entry's `adapter`, `digest`, `rank`, and `scope`, with the command line's input in place of the entry's `path`, `description`, or `repository`. A name is lowercase kebab-case; one that no `[[source]]` sets is refused with `adapter-reference`, and one that two entries share is refused with `bad_request`. Anything else must be an exact adapter reference.
- **`--config [<path>]` (`-c`):** Reads `[[source]]`, `[target]`, and `[change]` entries from `<path>` (or `emery.toml` when `<path>` is omitted). If you also pass positional adapters or `--description` flags, CLI sources replace matching `[[source]]` entries by name and append any new ones in CLI order (see [CLI flag layering rules](../config.md#cli-flag-layering-rules)).
- **Automatic discovery:** Running `emery change` with no sources and no `--config` discovers `emery.toml` in the project root.

### The target

Every run acts for one target: the `[target]` table of the file the run reads, else of the project-root `emery.toml`. A change file that names only `[[source]]` tables therefore inherits the project's target, and the project's own sources are never read with it. The change store is chosen the same way: the `[change]` table of the file the run reads, else of the project-root `emery.toml`, so a change file naming no `[change]` table saves to the project's store, and one with `store = "local"` keeps its changes local whatever the project's says. A run naming sources on the command line and no `--config` runs only those sources: the project file supplies the target and resolves any source given by name, and its other sources do not run. A run that resolves no target is refused with `build-target-required` before any source is extracted.

With an `intent` source configured in `emery.toml`, this is the one-line change:

```bash
emery change -d intent="Retire CSV order export. Keep JSON export and its authorization."
emery show change 1
emery build --change 1 --proposal <the ID the review printed>
```

### Numbered changes

Each change has its own number, which stays the same through every edit, and an opaque version that each write checks and advances.

- **Open:** a run naming no number opens a new change. Several open changes for one target stand side by side; opening one never reads, edits, or invalidates another, and two overlapping runs each open their own.
- **Refine:** a run naming an open change's number authors over that change, with its earlier edits applied, and saves the result over the version it read. Ordinary refinement keeps `authored-at` and refuses a changed original before reading sources.
- **Add examples:** `--example <file>` adds the [recorded examples](../adapters.md#example-files) a file lists to the numbered open change, with no source run and no model turn. Repeat it to add several files in one refinement. Each entry is added as a contract under a placeholder, naming its one requirement, and one work item names them all: `item-N` above the change's highest, titled `example: <path>` for the first file, with one such line per file as its description. No citation is added, since no source stands behind the examples. The change's other edits, work items, citations, `authored-at`, title and intent stay as saved. It refuses a changed original, and is refused for its target and checkout, as ordinary refinement is. See [Add recorded examples to a change](../../how-to/add-recorded-examples.md).
- **Reconcile:** `--reconcile` matches claims only to conflicting records. A replacement or retirement Git already holds is not a conflict. It needs no model judgment and is not reported as dropped. Other edits that still apply stay byte for byte. Each restated edit takes the current original. An omitted conflict drops the edit, not the record, even for a source with `scope = "whole"`. Work items and citations retain only links to surviving edits. A successful save advances `authored-at` to the current commit. [Review again](../../how-to/resolve-conflicts.md#resolve-a-saved-change-that-no-longer-applies) before building.
- **Milestone:** `emery change <number> --milestone` opens the next [milestone](../../glossary.md#milestone) of open change `<number>` as a new change for the same target. The new change is authored at the current commit and holds exactly that milestone's records, each addition under the placeholder the larger change gives it. The run reads no source and asks no model. See [Deliver a large change in milestones](../../how-to/deliver-in-milestones.md).
  - While a milestone opened from the change is open, a `--milestone` run opens nothing and names that milestone. Once it is abandoned, the next run cuts again from what is left once any completed milestone opened from the abandoned one is carried forward, so it opens the same milestone again under a new number unless such a milestone delivered part of it. A run that finds two open milestones of one change opens nothing and names both. A completed or abandoned change is refused `change-closed`.
  - Before it opens a milestone, a `--milestone` run brings the larger change up to date with each completed milestone whose records it still holds, a milestone opened from one of its milestones included, in number order. Each record the milestone delivered leaves the change. Each remaining contract, work item and citation names the permanent ID a delivered record took. A definition contract delivered naming only some of the requirements the change gives it stays as a change to the record Git holds, widened to name the rest. `authored-at` moves to the current commit, and the result is saved over the version the run read (`change-moved` otherwise). Records Git added since the previous `authored-at` that no carried milestone delivered are listed beside the change's own additions, as reconciliation lists them, since the review no longer shows them once `authored-at` moves.
  - A milestone delivered a record when it adds that record's placeholder with the same subject, title or name, or edits or retires the same original, byte for byte. A milestone refined before it was built is taken as it was delivered: the larger change drops each record the milestone delivered, whatever the larger change holds for it, and keeps a record the milestone dropped or renamed. A definition contract keeps what Git holds, and the larger change only widens its list of requirements.
  - A milestone is carried forward only when the result branch proves its delivery, as the review of a [completed change](show.md#reviewing-a-completed-change) proves one. Otherwise the run stops, naming the milestone and its commit, and saves nothing.
  - When the change, once up to date, edits no more requirements than `[plan] budget`, or the project has no `[plan]` table, the run opens nothing, exits `0` and prints the review command of the change itself. The change is its own last milestone, reviewed and built under its own number.
  - A change each of whose records a completed milestone delivered is refused (`bad_request`), naming `emery change <number> --abandon`, and nothing is saved.
  - A carry is saved before the next milestone is cut. When the cut or the new change's save then fails, the carried change stands at its new version and nothing is opened. Correct the cause of the failure, then run the same command again. It cuts from the saved change without repeating the carry.
  - The milestone's title is the larger change's with the milestone's stems after it, and one work item, `item-1`, names every record. Its citations are those of its records. The milestone is reviewed, approved by its own proposal ID, built and completed as any change. See [Milestones](show.md#milestones) for how the `[plan]` table divides a change.
- **Read:** `emery change <number>` prints the saved change in any state, without resolving it against Git, so a change whose originals no longer match what is current can still be read. Text output summarises it: its state, title, commit, version, operations and work items, and for a completed change the proposal and commit that delivered it. `emery change <number>` names the change a milestone was opened from, and for a divided change each milestone opened from it, with its number and state. `emery --format json change <number>` prints the whole request.
- **List:** `emery change --list` prints the target's open changes in number order.
- **Abandon:** `emery change <number> --abandon` abandons the open change at the version the run reads. Git is unchanged.

A first argument made of digits alone is always the change's number. A configured source whose name is digits alone can still be named after the number or another source, or bound with `--description`.

A write that finds the change moved since the run read it saves nothing and is refused with `change-moved`. A completed or abandoned change stays readable but never changes again (`change-closed`). A [build](build.md) completes the change it published.

### What the target holds

Emery reads `spec/` at the tip of the target's result branch `emery/<target>` where the branch exists, else at the commit the repository stands at:

| What the commit holds | Outcome |
| --- | --- |
| Nothing: a target with no `repository` key whose managed repository is absent or has no commit | Emery creates the repository and makes a first commit, `Start target <name>`, holding the three documents with empty lists, before any source is read. It then reads that specification, a **new target**. When another run starts the same target at the same moment and this run's first commit fails, Emery takes the other run's first commit instead, if it has no parent and holds exactly the three empty documents; otherwise it reports its own failure. |
| The empty specification of a new target's first commit, with no result branch | A **new target**. Every requirement and decision is new, and the sources must state at least one requirement. |
| A [system specification](../../glossary.md#system-specification) | The specification is the base the proposal changes. |
| Code and no `spec/` | Refused `target-unmanaged`. |
| A missing document, a record breaking the format's rules, a field the format lacks (such as a version), a document in another [layout](../../glossary.md#system-specification) than Emery writes, or something beside the three documents | Refused `spec-incomplete`, `spec-malformed`, or `spec-ambiguous`. |

The checkout is held to the branch too: a repository whose head holds commits the result branch lacks is refused `checkout-ahead`, or `checkout-diverged` where the branch holds commits the head lacks as well. Each refusal comes before any source is extracted, and none suggests regenerating, starting over, or deleting `spec/`.

### What changes and what is kept

A change holds only the records it touches: each original whole under its permanent ID, and each replacement or addition beside it. A record outside the change is untouched.


- A matched requirement keeps its ID. Scenarios the change does not supersede stay in place, each keeping its `SCN-NNN`; a `criterion` alone can change scenarios without changing the statement. Emery numbers scenarios: one that replaces a standing scenario keeps its ID, and a new one takes the next ID above the highest its requirement holds. The model drafts each scenario's name and outcomes.
- A default a claim states for an input left out keeps a scenario of its own, one per sentence that states one.
  - **What states one.** A sentence of a covering `criterion`, or of a winning `requirement` claim of the run, that says an input is left out (`omitted`, `absent`, `missing`, `not supplied`, `left out`) and that something defaults to, or has a default of, a literal (`defaulting to standard when omitted`, ``defaults to `EUR` when absent``, `if not supplied, defaults to basic`). The literal is a quoted span's text between its quotes, punctuation included, or at most three words up to a comma or a word such as `when`, `if`, `unless`, `and` or `or`, none of them a word such as `a`, `the` or `its`.
  - **What shows it.** A scenario that stands once the change applies, drafted or standing, and not removed by a winning scenario withdrawal. Its `given` or `when` leaves out an input that sentence names (`no tier`, `without a customer tier`, `the billing currency is omitted`, `no tier is supplied`). The input is read as up to three words that carry a name, either after `no` or `without` or before `omitted` or `not supplied`. At least one of them is a word of that sentence, and none is a word only another default's sentence holds. An input that only may be left out (`the tier may be omitted`) is not left out. Two defaults of the same literal are two inputs only where each sentence opens with a name of its own: a word such as `the` or `a`, then at most three words ending at the first `is` or `defaults` with no comma before the default (`The billing currency defaults …`, `The settlement currency is optional and defaults …`), the two names sharing their last word under different words before it. Such an input also holds its own words before the shared one, so `no currency` shows neither currency that defaults to `EUR`. Sentences that open otherwise, or restate one default, are never two inputs. One of its `then` lines names that input by every word of it that sentence holds, and carries the literal exactly as the claim spells it, as whole words and not negated (`the customer is stored with the tier standard`). A scenario that supplies the value or rejects an invalid one does not count.
  - **What demands nothing.** A required or optional input, a default with no literal (`defaults to the one the deployment sets`), a denied default (`does not default to standard`), a default in a sentence that does not say the input is left out, a default in a sentence that names no input (`If omitted, it defaults to standard.`), and a default whose literal is a technology no scenario may name (`defaults to slack`). Emery never infers a default.
- A claim that says what a standing requirement already states, or only that the behaviour stays (`Keep JSON export`), leaves that requirement's subject and statement byte for byte.
- A `requirement` claim a source marks `keep-only` says only that the behaviour stays. Emery puts it in the agreement class of the standing requirement it lands on, so that requirement stands byte for byte unless a higher-ranked claim changes it, a `criterion` redrafts its scenarios, or a withdrawal addresses one of its scenarios: a keep casts no vote on a scenario.
- A claim that states no standing requirement, other than a `keep-only` one, is added under a placeholder (`REQ-NEW-1`, `ADR-NEW-1`, `CON-NEW-1`). Review numbers each placeholder per kind above the highest ID that kind held in `spec/` in the history reachable from what is current then, so a retired ID is never reused. Each scenario a change adds to a standing requirement is numbered above every scenario ID that requirement held there or holds now; one already above them keeps its number. An added requirement's scenarios number from `SCN-001` in order, so no withdrawal may address one.
- A `retire` claim whose statement addresses one scenario (`Withdraw REQ-002/SCN-003`) removes that scenario alone, including one a refinement added to that standing requirement, with no turn spent when nothing restates it. The requirement keeps its ID, subject, statement and other scenarios. The withdrawal competes by rank with a scenario draft that cites a claim restating that scenario: a higher-ranked withdrawal removes it, a lower-ranked one loses, and a tie at the top rank is unresolved. A drafted scenario that repeats a standing one is not added twice. One that repeats a scenario a withdrawal addresses is returned to the draft, to restate it as a replacement the withdrawal is ranked against, or to leave it out.
- A `retire` claim withdraws the requirement it matches, or the decision or contract its statement names (`Withdraw ADR-001, …`, `Withdraw CON-001`), which leaves the behaviour standing. Decisions name no requirement, so none retires with one. A withdrawal of a contract competes by rank with any `contract` claim that states it: a higher-ranked withdrawal retires it, a lower-ranked one loses, and one tied at the top rank with a different definition is unresolved. A requirement a proposed contract names cannot retire: the run is unresolved, naming the contract, unless it states the contract without that requirement or withdraws the contract. A contract never retires by silence, or with its requirements.
- Silence retires nothing, except under a behaviour source with `scope = "whole"`: an untouched requirement under a stem its requirement claims cover is retired (see [Retire requirements](../../how-to/retire-requirements.md)).
- `decision` claims clarify standing decisions under their IDs, or state new ones. A clarified decision keeps its consequences. A new decision that supersedes a standing one retires it, and a `retire` of that decision agrees with it. Replacements are ranked among themselves, and two different ones tied at the top rank are unresolved. A new decision, a replacement included, states no consequence.
- A `call` claim from a code source (kind `behaviour`) whose synopsis is a query is decision evidence for the stored columns it names, under its source's rank. A `call` from any other source is not. Emery reads two shapes alone, each with its keywords (`SELECT` and `FROM`, or `INSERT` and `INTO`) written in capitals, so a sentence that reads like a query is not one: a `SELECT` over plain tables, each under an alias or none, listed or joined on a condition, whose items are plain columns, each under the one table its `FROM` names or the table its qualifier names; and an `INSERT` with an explicit column list. It takes the column, never the name `AS` gives it (`unit_cents AS price` names `unit_cents`). A computed item, a wildcard, a literal, a quoted name, a reserved word (`NOT`, `CURRENT_USER`), an item aliased without `AS`, a subquery, a function or column alias list in `FROM`, a column a join leaves ambiguous, and a select list or column list abbreviated (`…`), and a query built from interpolation (`${columns}`) name no column. What follows an explicit `INSERT` column list, such as `VALUES (...)`, is never read, so eliding it costs nothing, and a call that is no query names none. Each source's queries give one entry per table they name, holding every column they read there, listed at the first call naming it and cited by every call that does, so the turn grows with tables rather than calls. The decision turn matches these like any `decision` claim: it clarifies the standing decision it matches by ID, so the same evidence again adds nothing, or states a new one. The decision names every table and column its claims read, as `` `table` (`column`, …) ``, or the turn is sent back. One these claims alone support also keeps every column the standing decision it clarifies spells that way, since a query shows only the columns it reads, and names no other. It says which names the service uses where it reads or writes those tables. It is not a schema: a column no query names is unknown, and no contract is drafted from a query. `--reconcile` reads no query.
- `contract` claims revise the standing contract they state under its ID, or add a new one. The content is the top-ranked claim's, byte for byte. The requirements are those its covered requirement claim IDs name: the requirement a `requirement` claim of that ID states, else the one under that subject. `[]` is system-wide. The name and description are those the top-ranked claims behind that content give, or the standing contract's where they give none. A contract keeps its ID when its content or requirements change. See [How definitions become contracts](../../explanation/synthesis-and-authority.md#how-definitions-become-contracts).

Every source ranks above the current documents, whatever its configured rank.

### When nothing is saved

The run is refused and nothing is saved when the sources leave the change unresolved (`proposal-unresolved`). A valid `endpoint` claim records a route or message the source handles and imposes no obligation. The message names every item at once:

- sources tied at the top rank that disagree, with their statements or definitions, sources, and ranks;
- a contract claim covering a requirement claim ID that names no requirement of the proposal, or several;
- a claim that could revise or withdraw two standing records sharing a subject, with their IDs;
- a scenario whose outcome no source evidences: an outcome comes from a `criterion` covering the requirement, or from what its winning statement itself states, a limit or an exclusion included;
- a default a claim states for an input left out that no scenario shows, with the claim and the value;
- a `keep-only` claim that lands on no standing requirement, on a new target too;
- a retirement of a requirement a proposed contract names, with the contract;
- a withdrawal that names a contract beside another record, with the claim and the records;
- a scenario reference outside the `REQ-NNN/SCN-NNN` grammar (`SCN-003` alone, `REQ-002/SCN-3`, `REQ-001/REQ-002`), or an address beside another record, with the claim: it is never read as the whole requirement;
- a scenario withdrawal that leaves its requirement no scenario, with the requirement;
- a scenario withdrawal addressed to a requirement the change adds (`REQ-NEW-1/SCN-002`), with the claim: restate the addition, or withdraw it whole;
- a withdrawal that names a decision, contract or scenario beside a behaviour it names by no record ID (`Retire CSV order export. Withdraw CON-001.` as one claim), with the claim and the records: one `retire` claim names one record.

Correct the named sources or their ranks, then run `emery change` again. A withdrawal that matches no standing requirement, decision or contract is `retire-unmatched`.

Sources that change nothing save nothing unless reconciliation drops a conflicting edit. Reconciliation refuses ambiguous instructions and edits outside the conflicting records. If no edit would remain, abandon the change instead. No refusal advances `authored-at`.

A failed or interrupted run saves nothing to the local store. Every other change stands as it was. For GitHub writes, see `change-uncertain` and `change-overwritten` below.

This is the CLI command invoked by the [`/emery:change`](../../../plugins/emery/skills/change/SKILL.md) agent skill.

---

## The `emery.toml` config

`emery change` reads `[[source]]` entries (`name`, `adapter`, `path`, `description`, `repository`, `revision`, `digest`, `rank`, `scope`) and the `[target]` table (`name`, `adapter`, `digest`, `repository`), and `[change] store`, the change store, `local` by default. For the complete schema, field tables, and examples, see [Configuration (`emery.toml`)](../config.md).

```toml
[[source]]
name = "docs"
adapter = "emery:documentation@1.2.0"

[[source]]
name = "api-surface"
adapter = "emery:typescript@1.2.0"
path = "packages/api/src"

[target]
name = "shop"
adapter = "emery:omnia@0.12.0"
```

A change file beside it needs no target of its own:

```toml
# changes/export.toml
[[source]]
name = "intent"
adapter = "emery:intent@1.0.0"
description = "Retire CSV order export."
```

---

## Options

| Option | Short | Description |
| --- | --- | --- |
| `<number>` | — | The change to refine, read, or abandon. Leading the positional arguments, before any source. |
| `<source>...` | — | Workspace-backed sources, each an adapter reference (`namespace:name@version`) or the `name` of a configured `[[source]]`. Alongside `--config`, replaces the `[[source]]` entry with the same name or appends a new entry. |
| `--description <source>=<text>` | `-d` | Inline text source (`<source>=<text>`), the source being an adapter reference or a configured name. Repeatable. Layers over `--config` by name just like positional sources. |
| `--list` | — | Print the target's open changes. Takes no number or source. |
| `--abandon` | — | Abandon the numbered change at the version this run reads. Takes no source. |
| `--reconcile` | — | Reconcile an open change. Requires its number and a positional or inline source. Incompatible with `--list` and `--abandon`. |
| `--example <file>` | — | Add the recorded examples a file lists to the numbered open change, with no source run and no model turn. Repeatable. Takes the change's number alone, and refuses a source, `--description`, `--reconcile`, `--list` and `--abandon`. |
| `--milestone` | — | Carry the numbered change forward past each delivered milestone, then open its next milestone as a new change. Requires its number, takes no source, and is incompatible with `--list`, `--abandon`, `--reconcile`, `--description` and `--example`. |
| `--config [<path>]` | `-c` | Path to configuration file (defaults to `emery.toml` when `<path>` is omitted). Its `[plan]` table, or else the project-root `emery.toml`'s, divides a change for `--milestone`. |
| `--confirm <destination>` | — | Confirm writing to the `github` store's repository, as a `destination-unconfirmed` refusal names it: `owner/repository:visibility:id`. Takes no `--list`. Reading needs none. |
| `--format <text\|json>` | — | Output format (`text` or `json`; env `EMERY_FORMAT`). |

---

## JSON output

When `--format json` is passed, `emery change` writes a single JSON object to `stdout`, tagged by `outcome` (see [CLI output shapes](../cli-output-shapes.md#emery-change)):

| `outcome` | Fields |
| --- | --- |
| `opened`, `refined` | `change`, `milestone-of` (for a milestone just opened, the change it was opened from), `carried` (for a milestone just opened, the completed milestones the run first carried the larger change forward past, when there are any), `version`, `target`, `authored-at`, `changes` (each `{ operation, id }`, an addition by its placeholder), `dropped` (record IDs, only when reconciliation drops conflicting edits), `added-in-git` and `added-by-change` (additions to compare on reconciliation, or on a carry by `--milestone`, when present), `uncovered` (operations no work item names), and `repositories` when a source used `repository`. |
| `unchanged` | `target`, the `change` a refinement named, and `repositories`. |
| `read` | `change`, `version`, `state` (`open`, `completed`, or `abandoned`), `delivery` (`{ id, digest, proposal, commit }`) for a completed change, `digest`, `milestone-of` for a milestone, `milestones` (each `{ change, state }`) when any was opened from it, and the whole `request`. |
| `milestone-open` | `target`, the `change` the run named, and `milestones`, each open milestone's `{ change, state }`. Nothing was saved. |
| `milestone-last` | `target`, the `change` the run named, `carried`, the completed milestones the run carried it forward past, empty when there were none, and `added-in-git` and `added-by-change` as for `opened`, when the carry moved past additions in Git. The change is not divided, so nothing was opened; review and build it under its own number. |
| `listed` | `target`, and `changes`, each open change's `{ id, version, title }`. |
| `abandoned` | `target` and `change`. |

---

## Text output

When reconciliation drops an edit, `dropped conflicting edits: REQ-002` follows the changes line, even when that line says `0 changes`.

If Git added records since the previous `authored-at`, a successful reconciliation, or a `--milestone` run that carries the change forward, lists them beside the change's additions under `compare additions before approval`; a carry leaves out what its milestones delivered. The next `show change` lists only Git additions after the new `authored-at`.

```text
opened change 3 for target shop
  authored at 9f8e7d6c
  3 changes: retire REQ-001, change REQ-002, add REQ-NEW-1
  upstream-api read from https://github.com/acme/api.git at v2.3.0: 4e5f6a7b…
  review it with `emery show change 3 --config changes/csv.toml`
```

A refinement opens `refined change <number>`. An opened milestone adds `  a milestone of change <number>` below its first line, then `  change <number> carried forward past milestone <number>` when the run carried the larger change forward. A `--milestone` run on a change the `[plan]` table does not divide reads ``nothing opened for target <target>: the `[plan]` table does not divide change <number>, so it is its own last milestone``, then any carried line and its review command. A `--milestone` run that finds a milestone open reads `nothing saved for target <target>: change <number> already has an open milestone, <number> (open)`, then the review command of each. A read opens `change <number> (<state>) for target <target>: <title>`, then `  a milestone of change <number>` for a milestone and `  milestones: <number> (<state>), …` for a change milestones were opened from, then lists the commit, version, operations and each work item's records, the delivery of a completed change, and the review command. A line `  no work item names: …` lists operations the change's work items leave out. The review command carries the run's `--config` when it named a file other than `emery.toml`. Sources that change nothing read `nothing saved for target <target>: the sources change nothing`, and a refinement adds `  change <number> stands as it was`.

---

## Errors and recovery

| Error code | Exit | Cause | Recovery |
| --- | --- | --- | --- |
| `change-source-required` | `1` | No sources passed on the CLI and no `emery.toml` found at the project root. | Pass `<source>...` or create `emery.toml`. |
| `build-target-required` | `1` | No `[target]` table in the file the run read or the project-root `emery.toml`. | Add a `[target]` table to `emery.toml`, or pass `--config <path>` naming one. |
| `proposal-unresolved` | `1` | A saved original changed (with `--milestone` too), reconciliation attempts an unrelated edit, or sources conflict, leave a gap or break a link. With `--example`, a file is not a nonempty array of entries, an entry holds an unknown field or a malformed example, or names a requirement neither current nor added by the change, or one it retires; every entry at fault is named. | Reconcile overlapping edits with `--reconcile`; make unrelated edits separately with ordinary refinement. For source conflicts check claims and ranks. To retire a requirement a contract names, state the contract without it or withdraw the contract in the same run. Correct each example file entry the message names, then run again. |
| `change-reconcile-unsupported` | `1` | The opened store cannot prevent overwriting another edit. Even a confirmed GitHub destination cannot do this. The shipped runtime already refuses GitHub writes at open. | Read the request and author a new change over the current specification on a writable store. |
| `retire-unmatched` | `1` | A `retire` withdraws a requirement, scenario, decision or contract the target does not hold. | Compare the claim against `emery show spec` and `emery show design`, then reword or drop the withdrawal. |
| `change-closed` | `1` | The numbered change is completed or abandoned, including one named with `--milestone`. | Open a new change. |
| `secret-detected` | `1` | The request the run would save carries a credential the [secret gate](../../explanation/security-and-sandbox.md#the-secret-gate-secret-detected) recognises, in its title, intent, records, work items or citations. The message names each part (`intent`, a record as `proposed CON-001`, or a work item or citation by position) and never the credential. Nothing was saved, so a refined change keeps its version. When only records as the target's committed `spec/` holds them carry it (each named `base`), the message says `the target's specification already carries a credential`. | Remove the credential from the sources or example files and run again. When the specification carries it, no source or change can clear it: remove it from the named record in `spec/` on a branch you own, then run again. If the change you refine already holds it, in any part the message names (a refinement keeps its words, earlier work items and citations, and records the run leaves alone), abandon it with `emery change <number> --abandon` and open a new one. |
| `bad_request` | `1` | The shipped runtime does not write to the `github` store yet; the numbered change is another target's; `--example` names no change number, stands beside a source, or names a file that cannot be read beneath the project; `--milestone` stands beside a source, or the change store keeps no milestones (the `github` store), or a milestone's delivery cannot be confirmed (its commit carries no receipt of it, or does not resolve to its proposal), or completed milestones delivered every record of the change, or every record a work item names; a refinement would leave edits but no work item naming them; or, in the repository Emery keeps, Git named the initial branch `emery/<target>` (`init.defaultBranch`), so the first commit made the result branch. | Select the change's own target. If no work item would remain, open a new change with `emery change` and sources describing the edits to keep. For a delivery that cannot be confirmed, restore the result branch to a commit that reaches the milestone's recorded delivery. For a change milestones delivered whole, abandon it with the `--abandon` command the message names. For an initial branch named `emery/<target>`, rename it with the `git -C <repository> branch -m emery/<target> main` the message names, then run again. |
| `target-unmanaged` | `1` | The target's commit holds code and no `spec/`. | Name a new `[target]`. |
| `spec-incomplete` / `spec-malformed` / `spec-ambiguous` | `1` | Missing documents, broken records, a field the format lacks, a document laid out otherwise than Emery writes it, or unexpected entries in `spec/`. | Restore a complete, valid set on a branch you own, then select that commit. |
| `checkout-ahead` / `checkout-diverged` | `1` | The repository's head holds commits the result branch lacks, with `--milestone` too. | Verify the commit, then run the conditional `git update-ref` the hint names. |
| `adapter-reference` | `1` | An adapter argument is not an exact `namespace:name@version` reference, or a source given by name matches no configured `[[source]]`. | Specify the full reference (for example, `emery:typescript@1.2.0`), or the `name` of a `[[source]]` in the config file. |
| `refused` | `1` | Adapter missing from `~/.emery/adapters` under an unrouted namespace, digest mismatch, or invalid Wasm component. | Populate the store with `wkg get <reference> -o ~/.emery/adapters/` or fix the `digest` pin (see [Adapters](../adapters.md)). |
| `unsupported-version` | `1` | The adapter exports another `emery:adapter` contract version than this binary binds, or requires a newer `emery` binary. | For an adapter built for an older contract, name a release built for this binary's contract or rebuild it; otherwise upgrade `emery`. |
| `repository-required` | `1` | `[target] repository = "."` is set, but the project directory is not a Git repository. | For a new specification, omit `repository` from `[target]`. |
| `checkout-uncommitted` | `1` | `[target] repository = "."` has no commits. | Omit `repository` from `[target]` so Emery keeps a repository of its own. |
| `not_found` | `2` | The change store holds no change of that number. | List the open changes with `emery change --list`. |
| `spec-not-generated` | `2` | With `--milestone`, the target's repository is absent or has no commit. | Open the target's first change with `emery change` and its sources. |
| `revision-not-found` | `2` | A source `repository` / `revision` or target `repository` URL could not be found, or the current commit no longer descends from `authored-at`. With `--milestone`, the result branch no longer reaches the commit that delivered a completed milestone. | Verify the URL and revision. For rewritten history, abandon the request and author it again. |
| `server_error` | `3` | With `--milestone`, the `[plan]` table cuts a milestone into a specification that breaks a rule, naming the milestone and the record; a carry the run already saved stands, and nothing was opened. A source adapter emitted claims the claim gate rejected, a local I/O or change-store failure, or a new target's first commit failed, held nothing, or would have held anything but the three documents, naming the repository and each path. | Check `-v` logs; nothing was saved but a carry the `--milestone` run already made. For a first commit, nothing was committed: fix the ignore rule or remove the file each path names, then run again. |
| `bad_gateway` / `unavailable` | `4` | Upstream model backend error, Git remote failure, or adapter registry unreachable. | Check network connectivity and model credentials, then retry. |
| `change-moved` | `5` | Another run saved or abandoned the change after this run read it. Nothing was saved over it. | Read the change again with `emery change <number>`, then decide. |
| `destination-unconfirmed` | `1` | The `github` store would write to a repository this run has not confirmed, or one renamed, replaced or made visible to others since. | Check who can see the repository the message names, then run again with the `--confirm` value it gives. |
| `change-uncertain` | `3` | The `github` store cannot tell whether a write landed: this run's, or an earlier run's it settled first, of the change the message names. | Read the change with `emery change <number>`, or list them with `emery change --list`, before writing again. |
| `change-overwritten` | `5` | The write landed over another edit, close, reopen or rename made after this run read the change. | Compare the versions in the issue's edit history, then refine the change to carry over what the replaced version held. |

---

## See also

- [Configuration (`emery.toml`)](../config.md) — full `[[source]]`, `[target]`, and `[change]` configuration reference.
- [`emery show`](show.md) — review a change with `emery show change <number>`.
- [`emery build`](build.md) — build the proposal a review approved.
- [Synthesis, authority, and the technology boundary](../../explanation/synthesis-and-authority.md) — how extraction, grouping, authority ranks, and the `Lexicon` gate work.
