---
name: specify
description: Propose a target's next specification and design by invoking `emery specify` over the named sources, stage the proposal for review, and relay its output. Use whenever the operator wants to start a new target or change an existing one from its sources.
---

# Specify Skill

`emery specify` resolves the named sources (configured `[[source]]` names or adapter references `namespace:name@version`), extracts their evidence, and proposes the next `spec.json` and `design.json` for the target the `[target]` table names. It starts from what the target holds now:

- a requirement or decision no claim touches is carried through byte for byte;
- a matched requirement keeps its ID, and a new one takes an ID the target never held;
- a `retire` claim withdraws the requirement it matches, or the decision its statement names (`ADR-NNN`).

Both documents are staged whole for the target in `.emery/storage`, outside its repository, replacing the target's earlier proposal. The proposal itself is not committed.

What is current for a target is the tip of its local result branch, `emery/<target>`, once the branch exists; before then it is `HEAD` for a project or managed repository and `origin/HEAD` for a clone. A checkout holding commits the tip lacks is refused before anything changes.

For a new target, omit `[target] repository`: `emery specify` creates the repository Emery keeps and gives it a first commit holding an empty pair. A target holding grammar 10 documents, code with no `spec/` pair, or a `spec/` that is incomplete, malformed, or ambiguous is refused before any source is extracted.

## Invocation

1. **Install or refresh the CLI** — on a machine with no `emery` binary, invoking this skill is consent to install. When `emery` is already on `PATH`, confirm with the operator before reinstalling. Install the latest prebuilt release via Homebrew, or from source; an adapter whose declared minimum `emery-version` outruns the installed binary fails typed later (`unsupported-version`, exit 1) with the same reinstall command as its hint:

```bash
brew tap augentic/tap
brew install emery
# or: cargo install --git https://github.com/augentic/emery --locked
```

Then run `emery --version` and stop on failure.

2. **Elicit every required input and pass it as a flag** — the CLI has no interactive prompt mode. Gather conversationally:
   - the sources: each positional `<source>` is a workspace-backed source, and each `--description <source>=<text>` an inline one such as an operator directive. A source is either the `name` of a `[[source]]` the config file sets — `-d intent="Retire CSV export."` sends the text to the configured `intent` source, keeping its adapter, `digest`, and `rank`, and runs no other — or an adapter reference. Prefer the configured name for a one-line change; a name no `[[source]]` sets is refused (`adapter-reference`). An adapter is an exact package reference with a version — `emery:typescript@0.13.0`, never `emery:typescript`, `typescript`, or a path (`adapter-reference`, exit 1) — so ask for the version when the operator names none. The binary reads an adapter from its store, `~/.emery/adapters`, and fetches a release the store lacks on the first run that names it;
   - the target: the `[target]` table of the file the run reads (`--config [<path>]`), else of the project-root `emery.toml`. A change file that names only `[[source]]` tables inherits the project's target and none of its sources. A run with no target is refused (`build-target-required`), and a run naming no source with no project-root `emery.toml` is refused (`specify-source-required`).

   Positional sources and `--description` beside `--config` layer over the file: one with the name of a `[[source]]` entry takes that entry's place whole, and any other is appended. A local `path` in the file is relative to the file's directory.
3. **Invoke**:

```bash
emery specify -d intent="<one-line change>"            # the configured intent source alone
# or: emery specify <source>... [--description <source>=<text>]
# or: emery specify --config [<path>]
# or: emery specify <source>... --config [<path>]   # layered over the file's sources
```

Specify dispatches model judgment and can take a while on large workspaces.

## Relay

- Surface the CLI output verbatim. It names the target, the base commit (a new target's is the first commit `specify` made), each requirement or decision the proposal adds, changes, or retires by ID (`3 changes: retire REQ-001, change REQ-002, change ADR-001`), and the proposal ID, or says the sources change nothing (`0 changes`) and nothing is staged. `emery show amendment` shows each listed record whole, old and new.
- Offer the build and review commands printed by `emery specify` (`ready to build with …; review it with …`); preserve their `--config` argument so `emery build` and `emery show amendment` select the same target's proposal. Review is optional, not an approval step. `emery show spec` and `emery show design` print what is current for the target. Nothing printed is a source: to change the proposal, change a source and run `/emery:specify` again. Never read or edit `.emery/storage` state by hand, and never edit `spec/` in the target repository.
- On non-zero exit, surface the structured error and stop — never hand-roll spec documents:
  - `proposal-unresolved` lists everything the sources leave open: each conflict between sources tied at the top rank, with their statements and ranks; each claim that could revise or withdraw two records; and each scenario no source evidences an outcome for. Relay the list and the hint — correct a source, or change a source's `rank` — and let the operator decide. Nothing is staged, the earlier proposal included.
  - `retire-unmatched` names a withdrawal of a requirement or decision the target does not hold: relay it.
  - `target-unmanaged`, `spec-legacy`, `spec-incomplete`, `spec-malformed`, `spec-unsupported`, `spec-ambiguous`, or `spec-mismatch` means the target cannot be proposed for as it stands: relay the hint and let the operator decide, never editing, moving, or deleting `spec/` through this skill.
  - `checkout-ahead` or `checkout-diverged` means the target's checkout holds commits its result branch lacks: relay the hint, which names both commits and the conditional `git update-ref` the operator runs once they have verified the commit, and never run it for them.
  - `proposal-superseded` means a later `emery specify` for the same target claimed it before this run finished, and this run staged nothing: offer `emery show amendment` once the later run finishes.
  - `refused` means the loader rejected the adapter; relay the hint and let the operator decide. `unavailable` means the registry fetch for a release the store lacks failed: relay it and ask the operator to check connectivity and the exact version.
  - `build-target-required`, `specify-source-required`, `adapter-reference`, `repository-required`, `base-not-sealed`, or `revision-not-found`: relay the hint and ask for what it names.

## Tracing and output

- One tracing level governs a run: the runtime, the engine, and every adapter. A bare run is `info`, showing progress at slow steps on stderr. Each `-v` raises the level one step (debug, then trace) and each `-q` lowers it (warn, error, off). The flags override a process `RUST_LOG`; a bare run keeps one that is set.
- When the operator asks for debug, pass `-v` to every `emery` subprocess this skill runs. A subprocess that must stay silent passes `-qqq`.
- The CLI result, text or JSON, is on stdout; failures and tracing are on stderr. Relay the result or structured error once, verbatim, and never repeat tracing lines in the closing response.
