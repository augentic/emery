---
name: change
description: Open, refine, list, read, or abandon a numbered change to a target's specification, or carry it forward and open its next milestone, by invoking `emery change` over the named sources, then relay its output and the review command. Use whenever the operator wants to start a new target or change an existing one from its sources.
---

# Change Skill

`emery change` resolves the named sources (configured `[[source]]` names or adapter references `namespace:name@version`), extracts their evidence, and saves a change request for the target the `[target]` table names. Each change has its own number in the change store, so opening one never disturbs another. It starts from what the target holds now:

- a requirement, decision or contract no claim touches stays outside the change, untouched;
- a matched record keeps its ID, and a new one is named by a placeholder (`REQ-NEW-1`) until review numbers it above every ID the target ever held;
- a `retire` claim withdraws the requirement it matches, or the decision its statement names (`ADR-NNN`).

A change is saved outside the target's repository, and nothing is committed. Sources that change nothing save nothing unless reconciliation drops conflicting edits. A failed run saves nothing and leaves every other change as it stood.

What is current for a target is the tip of its local result branch, `emery/<target>`, once the branch exists; before then it is `HEAD` for a project or managed repository and `origin/HEAD` for a clone. A checkout holding commits the tip lacks is refused before anything changes.

For a new target, omit `[target] repository`: `emery change` creates the repository Emery keeps and gives it a first commit holding an empty specification. A target holding code with no `spec/`, or a `spec/` that is incomplete, malformed, or ambiguous, is refused before any source is extracted.

## Invocation

1. **Install or refresh the CLI** — on a machine with no `emery` binary, invoking this skill is consent to install. When `emery` is already on `PATH`, confirm with the operator before reinstalling. Install the latest prebuilt release via Homebrew, or from source; an adapter whose declared minimum `emery-version` outruns the installed binary fails typed later (`unsupported-version`, exit 1) with the same reinstall command as its hint:

```bash
brew tap augentic/tap
brew install emery
# or: cargo install --git https://github.com/augentic/emery --locked
```

Then run `emery --version` and stop on failure. Then check that this Emery has the command this skill runs: `emery change --help` must succeed. When it fails, the installed Emery predates numbered changes. Say so, and offer to install from source with `cargo install --git https://github.com/augentic/emery --locked`, since Homebrew may have no release with the command. Then run the check again, and never invoke a command the installed Emery lacks.

2. **Elicit every required input and pass it as a flag** — the CLI has no interactive prompt mode. Gather conversationally:
   - the sources: each positional `<source>` is a workspace-backed source, and each `--description <source>=<text>` an inline one such as an operator directive. A source is either the `name` of a `[[source]]` the config file sets — `-d intent="Retire CSV export."` sends the text to the configured `intent` source, keeping its adapter, `digest`, and `rank`, and runs no other — or an adapter reference. Prefer the configured name for a one-line change; a name no `[[source]]` sets is refused (`adapter-reference`). An adapter is an exact package reference with a version — `emery:typescript@0.13.0`, never `emery:typescript`, `typescript`, or a path (`adapter-reference`, exit 1) — so ask for the version when the operator names none. The binary reads an adapter from its store, `~/.emery/adapters`, and fetches a release the store lacks on the first run that names it;
   - the change: none opens a new one; a leading number refines that open change, keeping its earlier edits;
   - the target: the `[target]` table of the file the run reads (`--config [<path>]`), else of the project-root `emery.toml`. A change file that names only `[[source]]` tables inherits the project's target and none of its sources. A run with no target is refused (`build-target-required`), and a run naming no source with no project-root `emery.toml` is refused (`change-source-required`).

   Positional sources and `--description` beside `--config` layer over the file: one with the name of a `[[source]]` entry takes that entry's place whole, and any other is appended. A local `path` in the file is relative to the file's directory.
3. **Invoke**:

```bash
emery change -d intent="<one-line change>"            # open a change from the configured intent source alone
# or: emery change <source>... [--description <source>=<text>]
# or: emery change --config [<path>]
# or: emery change <number> -d intent="<refinement>"  # refine an open change
# or: emery change <number> --reconcile -d intent="<conflicting edits to keep>"
# or: emery change <number> --example <file>...      # add recorded examples from files, with no model turn
# or: emery change <number> --milestone               # open its next milestone as a change of its own
# or: emery change --list                             # the target's open changes
# or: emery change <number>                           # read one saved change, whatever its state
# or: emery change <number> --abandon                 # abandon it; Git is unchanged
# add --confirm <destination> to write to a GitHub store, once the operator confirms it
```

Opening or refining a change from sources dispatches model judgment and can take a while on large workspaces.

Pass example files the operator supplies with `emery change <number> --example <file>`, never beside a source, then review the change again. Each file is a JSON array of entries, each giving `requirement` (a `REQ-NNN` or the change's `REQ-NEW-1`), `name`, `description` and an `emery-example/1` `example` object. A file at fault is refused with `proposal-unresolved`, naming each entry: relay it.

Run `emery change <number> --milestone` to open the next milestone of a change the project's `[plan]` table divides. When a review ends with that command in place of a build command, offer it. The milestone it opens is a new numbered change, reviewed and approved on its own: relay its review command, and never build the larger change in its place while the plan divides it. A run that finds a milestone already open saves nothing and names it: offer its review. Once a milestone is built, the same command first carries the larger change forward past it, then opens the next milestone; a review of the larger change is refused until it does, naming that command: offer it. When what is left is no longer divided, the run opens nothing and names the larger change's own review: it is its own last milestone, built under its own number, so relay that review. A change every record of which a milestone delivered is refused, naming `--abandon`: relay it.

Never add `--reconcile` automatically. When another delivery changed a record the request edits, confirm which conflicting edits the operator wants to keep. Check `emery change --help` lists `--reconcile`. Restate only those edits with sources and the same change number. Omitted conflicts are dropped, even when the sources change nothing else. Relay the dropped IDs and both lists of additions for comparison. The next review lists only later Git additions. Obtain fresh approval after review. Make unrelated edits with an ordinary refinement. Reconciliation needs a store with conditional updates (`change-reconcile-unsupported`); the shipped GitHub store is read-only.

## Relay

- Surface the CLI output verbatim. It names the change's number, the target, the commit it was authored at (a new target's is the first commit `emery change` made), and each record it adds, changes, or retires by ID or placeholder (`3 changes: retire REQ-001, change REQ-002, add REQ-NEW-1`), or says the sources change nothing and nothing was saved.
- Offer the review command it prints (`review it with …`), preserving its `--config` argument so the review selects the same target. `emery show change <number>` resolves the change against what is current, shows each record whole, old and new, numbers its additions, and ends with the exact `emery build --change <number> --proposal <id>` command, or, for a change the `[plan]` table divides, with the `emery change <number> --milestone` command. Relay that command unchanged, its `--config` included. Showing the review is not approval: only the operator approves it, and a build then names the proposal ID it printed, and nothing else builds.
- `emery show spec` and `emery show design` print what is current for the target. Nothing printed is a source: to change a saved change, refine it with `/emery:change <number>` and a source, then review it again. Never read or edit `.emery/storage` state by hand, and never edit `spec/` in the target repository.
- On non-zero exit, surface the structured error and stop — never hand-roll spec documents:
  - `proposal-unresolved` lists everything the sources leave open: each conflict between sources tied at the top rank, with their statements and ranks; each claim that could revise or withdraw two records; and each scenario no source evidences an outcome for. Relay the list and the hint — correct a source, or change a source's `rank` — and let the operator decide. Nothing is saved.
  - `retire-unmatched` names a withdrawal of a requirement, decision or contract the target does not hold: relay it.
  - `change-moved` means another writer saved or abandoned the change after this run read it, and this run saved nothing over it: read the change again before deciding.
  - `change-closed` means the change is completed or abandoned and cannot be refined: offer to open a new one.
  - `destination-unconfirmed` means the project's GitHub store would write to a repository the operator has not confirmed: relay the repository and who can see it as the message names them, and ask the operator. Only after they confirm, run again with the `--confirm` value the message gives. Never pass `--confirm` on your own judgement.
  - `change-uncertain` means the GitHub store cannot tell whether the write landed: read the change, or list the target's changes, and show the operator before any retry. `change-overwritten` means the write landed over someone else's edit: relay who and when, and let the operator decide what to carry over.
  - `target-unmanaged`, `spec-incomplete`, `spec-malformed`, or `spec-ambiguous` means the target cannot be changed as it stands: relay the hint and let the operator decide, never editing, moving, or deleting `spec/` through this skill.
  - `checkout-ahead` or `checkout-diverged` means the target's checkout holds commits its result branch lacks: relay the hint, which names both commits and the conditional `git update-ref` the operator runs once they have verified the commit, and never run it for them.
  - `refused` means the loader rejected the adapter; relay the hint and let the operator decide. `unavailable` means the registry fetch for a release the store lacks failed: relay it and ask the operator to check connectivity and the exact version.
  - `build-target-required`, `change-source-required`, `adapter-reference`, `repository-required`, `checkout-uncommitted`, or `revision-not-found`: relay the hint and ask for what it names.

## Tracing and output

- One tracing level governs a run: the runtime, the engine, and every adapter. A bare run is `info`, showing progress at slow steps on stderr. Each `-v` raises the level one step (debug, then trace) and each `-q` lowers it (warn, error, off). The flags override a process `RUST_LOG`; a bare run keeps one that is set.
- When the operator asks for debug, pass `-v` to every `emery` subprocess this skill runs. A subprocess that must stay silent passes `-qqq`.
- The CLI result, text or JSON, is on stdout; failures and tracing are on stderr. Relay the result or structured error once, verbatim, and never repeat tracing lines in the closing response.
