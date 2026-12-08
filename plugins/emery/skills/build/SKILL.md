---
name: emery-build
description: Build the proposal `/emery:specify` staged for a target by invoking `emery build` through a target adapter, then relay the checks that verified it. Use whenever the operator wants a reviewed proposal built.
argument-hint: [<adapter>]
---

# Build Skill

`emery build` builds the proposal staged for the target with one target adapter (`namespace:name@version`), commits the result with the proposed pair as a private candidate, then verifies a clean copy of that commit without changing it. The adapter is assigned what the proposal adds, changes, and retires — the old record beside each change and retirement — and, on a target's first build over an existing pair, the records it leaves alone, which are kept, each kept requirement judged too. The build runs in a working copy cut at the commit the proposal was drafted over, or a throwaway repository for a new target. Emery decides the verdict from one result per check. The candidate is a commit no branch names; the result branch `emery/<name>` does not move, and nothing is pushed: publishing the verified candidate comes later. A failed verification ends the run, and running `build` again builds a fresh candidate.

## Invocation

1. **Install or refresh the CLI** — on a machine with no `emery` binary, invoking this skill is consent to install. When `emery` is already on `PATH`, confirm with the operator before reinstalling. Install the latest prebuilt release via Homebrew, or from source; an adapter whose declared minimum `emery-version` the binary predates is refused (`unsupported-version`), and the hint prints the literal reinstall command.

```bash
brew tap augentic/tap
brew install emery
# or: cargo install --git https://github.com/augentic/emery --locked
```

Then run `emery --version` and stop on failure. A build also needs `git` 2.5 or newer on `PATH`.

2. **Elicit the target adapter and pass it as a flag** — the CLI has no interactive prompt mode: no adapter at all — and no project-root `emery.toml` carrying a `[target]` table — fails typed (`build-target-required`, exit 1). Gather conversationally: the one target adapter to build through, an exact package reference with a version — `acme:rust@1.4.0`, never `acme:rust`, `rust`, or a path; one without a version or a namespace fails typed (`adapter-reference`, exit 1) before anything loads, so ask for the version when the operator names none. An operator who keeps a config file selects it with `--config [<path>]`; omit the value only for the project-relative `emery.toml`, and a run naming no adapter discovers that file on its own. A positional adapter beside `--config` layers over the file: it takes the place of the `[target] adapter`, dropping the file's `digest`, under the file's `name` and `repository`. The repository the target lives in is the `[target] repository`, or `--repository <url|.>` in its place (a URL, read from a clone of its default branch; `"."`, the project's own repository; neither, the repository Emery keeps under the target's name). A build builds the proposal staged for that same target, so name the target the way `/emery:specify` did.
3. **Check the proposal and the base** — a build refuses with `nothing-staged` when no proposal is staged for the target, and with `proposal-stale` when the proposal was drafted over another commit than what is current. Offer `emery show amendment` first when the operator has not reviewed it. Pending changes in a project checkout outside `.emery/` and `.git/` are refused (`base-not-sealed`): report them, never commit or stash them on the operator's behalf. For `checkout-ahead` or `checkout-diverged`, relay the reported repository and commit IDs; only the operator verifies and selects a commit.
4. **Invoke**, in JSON mode, so the relay can read what was built and verified:

```bash
emery --format json build <adapter>
# or: emery --format json build --config [<path>]
# or: emery --format json build <adapter> --config [<path>]   # the adapter in place of the file's
# or: emery --format json build <adapter> --repository .      # the target lives in the project checkout
```

A build puts one build turn and one verify turn, and can take a while on a large proposal.

## Relay

A successful run's envelope carries `proposal`, `target`, `repository`, `branch`, `base` (absent for a new target), `result` (where the result branch stands, unmoved; absent before it exists), `changes`, `keep` (first build only), `initialised` (new target only), `covered`, `uncovered`, `written`, and `checks`.

- Surface the CLI output verbatim — the proposal built, its base, its changes, any records kept, what the build covered and wrote, and how many checks passed.
- Say plainly that nothing was committed and the result branch did not move. Never commit, copy, or apply the built tree through this skill; a passing build removes it.
- Relay `uncovered` records to the operator; never implement them by hand.
- On non-zero exit, surface the structured error and stop, relaying the hint. A `verify-failed` failure names each check that failed or was skipped and each record no check judged, or each path the verification changed in the tree it judged; the tree stays under `.emery/vcs/worktrees/`, at the path the message names, for inspection. Relay the list and let the operator decide; never fix the tree by hand, and never remove it through this skill. A `secret-detected` failure lists each path the build wrote that carries a credential and what it carries: relay the paths and the hint, never opening, quoting, or deleting the file's content. A `spec-rewritten` failure names paths under `spec/` the build touched: relay them; the tree stays for inspection. A `proposal-stale` failure means the proposal was drafted over another commit or result-branch standing than what is current: relay the hint, which says to run `/emery:specify` again. A `nothing-staged` failure means there is nothing to build: offer `/emery:specify`. A `spec-legacy` failure means the target holds grammar 10 documents, which are never built: relay the hint, which names a new target. A `target-unmanaged` failure means the target holds code and no pair. A `checkout-ahead` or `checkout-diverged` failure means the target's checkout holds commits its result branch lacks: relay the hint, which names both commits and the conditional `git update-ref`, and never move the branch for the operator. A `base-not-sealed` failure lists the pending paths: relay them and let the operator commit or stash them. A `repository-required` failure means the project is no repository: relay the hint. A `bad_request` whose message says the model backend's time budget was exhausted means one turn timed out on both tries: relay the hint. A `refused` failure means the loader rejected the release (an invalid or pre-compiled artifact, a `digest` the release does not resolve to, an export signature that does not match this binary's contract, or a release under a namespace the binary routes nowhere, which the hint says to fetch with `wkg get <reference> -o ~/.emery/adapters/`); relay the hint and let the operator decide.
