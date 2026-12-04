---
name: emery-specify
description: Generate a specification by invoking `emery specify` over the named sources, stage it as a candidate for `emery apply`, and relay its output. Use whenever the operator wants to generate `spec.md` / `design.md` / `plan.md` for a new target.
argument-hint: <adapter>
---

# Specify Skill

`emery specify` is the one generate verb: it resolves the named source adapters — each an exact package reference, `namespace:name@version`, read from the store `~/.emery/adapters` and fetched into it on the first run that names it — extracts, derives the requirements, synthesises, slices the specification into a build plan, and stages the three documents as one **candidate** in `.emery/storage`, which [`/emery:apply`](../apply/SKILL.md) seals as the current revision in the target's repository; `--apply` does both in one run. Nothing about the source list persists between runs — repeat the sources on every invocation, or keep them in an operator-owned `emery.toml`. Every run starts from its sources alone: nothing of the sealed revision reaches the synthesis, requirements number from `REQ-001` in source order, and a second run replaces the candidate. A run naming a `[target]` bootstraps a new target only — a repository that is absent or has no commit — and is refused before any adapter loads otherwise: a sealed revision is revised with [`/emery:amend`](../amend/SKILL.md), never by a second specify, and a new specification starts under a new `[target] name`. This skill installs or refreshes the CLI, elicits arguments, invokes the verb, re-projects the staged candidate, relays its output, and offers the seal.

## Invocation

1. **Install or refresh the CLI** — on a machine with no `emery` binary, invoking this skill is consent to install. When `emery` is already on `PATH`, confirm with the operator before reinstalling. Install the latest prebuilt release via Homebrew, or from source; an adapter whose declared minimum `emery-version` outruns the installed binary fails typed later (`unsupported-version`, exit 1) with the same reinstall command as its hint:

```bash
brew tap augentic/tap
brew install emery
# or: cargo install --git https://github.com/augentic/emery --locked
```

Then run `emery --version` and stop on failure.

2. **Elicit every required input and pass it as a flag** — the CLI has no interactive prompt mode: no source at all — and no project-root `emery.toml` to discover — fails typed (`specify-source-required`). Gather conversationally: the source adapters to extract (each positional `<adapter>` is a workspace-backed source; each `--description <adapter>=<text>` is an inline source such as an operator directive). An adapter is an exact package reference with a version — `emery:typescript@0.13.0`, never `emery:typescript`, `typescript`, or a path; one without a version or a namespace fails typed (`adapter-reference`, exit 1) before anything loads, so ask for the version when the operator names none. An operator who keeps a config file selects it with `--config [<path>]`; omit the value only for the project-relative `emery.toml`, and a run naming no sources at all discovers that file on its own. Positional adapters and `--description` beside `--config` layer over the file: one named as a `[[source]]` is — by its adapter's package name — takes that entry's place whole, and any other is appended, so pass both when the operator wants one entry swapped for another adapter or a source added for the run and the rest kept as the file has them. Local paths must stay relative to the project and must not escape it. The `[target]` table of the same file names the repository the specification lives in; a run that knows one reads the current revision from it first, for the diff and for `--apply`, and an argv-only run knows none, so it stages and cannot seal.
3. **Invoke**:

```bash
emery specify <adapter>... [--description <adapter>=<text>]
# or: emery specify --config [<path>]
# or: emery specify <adapter>... --config [<path>]   # layered over the file's sources
# or: emery specify --config [<path>] --apply        # stage and seal in one run, when the operator asks for it
```

Specify dispatches model judgment and can take a while on large workspaces. Tracing follows the plugin rule's *Tracing and output* contract (a bare run is `info`; pass `-v` when the operator asks for debug). Pass `--apply` only when the operator asked to seal without reviewing first: it seals the candidate in the `[target]` repository as `/emery:apply` would, and a refused seal leaves the candidate staged for it.

## Re-project

After every successful run, write the staged candidate's Markdown projections beside the code for review:

```bash
emery show spec --staged > spec.md
emery show design --staged > design.md
emery show plan --staged > plan.md
```

Under `--apply` the candidate is the current revision once sealed, so drop `--staged`. Track all three files in version control. Never edit them by hand: they are projections of the staged candidate, and a hand edit is overwritten by the next run (change a source and re-run instead). Never edit `spec/` in the target repository either: its three documents are the sealed revision on the target's result branch, `emery/<name>`.

## Relay

- Surface the CLI output verbatim — text names the staged candidate and the plan's shape (`  plan: 3 parts in 2 waves, widest 2`), and ends ``nothing sealed; `emery apply` seals it`` or, under `--apply`, `sealed revision <id> on emery/<name> at <commit>`; the waves themselves ride `--format json`.
- Review is `spec.md` / `design.md` / `plan.md` as re-projected, or `emery show spec --staged` / `emery show design --staged` / `emery show plan --staged` directly — never read or edit `.emery/storage` state by hand.
- Once the operator has reviewed the candidate, offer [`/emery:apply`](../apply/SKILL.md) to seal it: `emery build` reads the sealed revision alone and refuses while only the candidate stands (`spec-not-generated`, naming it).
- On non-zero exit, surface the structured error and stop — never hand-roll spec documents. A `refused` failure means the loader rejected the request (an invalid or pre-compiled artifact, a `digest` the release does not resolve to, an export signature that does not match this binary's contract, or a release under a namespace the binary routes nowhere, which the hint says to fetch with `wkg get <reference> -o ~/.emery/adapters/`); relay the hint and let the operator decide. A `target-unmanaged`, `spec-legacy`, `spec-incomplete`, `spec-malformed`, `spec-unsupported`, `spec-ambiguous`, or `spec-mismatch` failure means the target is not new — code with no pair, a sealed grammar 10 revision, or a `spec/` that is incomplete, malformed, under another grammar, holds something beside the pair, or was edited by hand: relay the hint (for a sealed revision, [`/emery:amend`](../amend/SKILL.md) changes it; for a new specification, a new `[target] name`) and let the operator decide, never editing, moving, or deleting `spec/` through this skill. A `checkout-ahead` or `checkout-diverged` failure means the target's checkout holds commits its result branch lacks: relay the hint, which names both commits and the conditional `git update-ref` the operator runs once they have verified the commit, and never run it for them. An `amendment-pending` failure means an amendment is staged, which a specify never displaces: relay the hint (`emery show amendment` reviews it, `/emery:apply` seals it, `/emery:amend` replaces it) and let the operator decide. A `build-target-required` failure under `--apply` means the run knows no `[target]`: relay the hint and ask for the table. A `repository-required` or `base-not-sealed` failure means the `[target] repository = "."` checkout is no repository or has no commit: relay the hint and let the operator decide.
