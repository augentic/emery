---
name: build
description: Build exactly the proposal a reviewer approved for a numbered change by invoking `emery build --change <number> --proposal <id>` through a target adapter, then relay the checks that verified it. Use whenever the operator wants a reviewed change built.
---

# Build Skill

`emery build` resolves the numbered change against what is current and builds it only when it resolves to the proposal ID the reviewer approved. It builds with one target adapter (`namespace:name@version`), commits the result with the proposed specification, and verifies a clean copy. On a pass it publishes that exact commit to the local result branch only if the branch still stands where the change was resolved, then completes the change. The checkout does not move and nothing is pushed. A failed verdict is repaired once in the same run: the adapter builds again from the base with the failed checks, and Emery verifies that second candidate. A second failure ends the run and leaves the change open; running the same build again builds from the base. A completed or abandoned change is never built again.

## Invocation

1. **Install or refresh the CLI** — on a machine with no `emery` binary, invoking this skill is consent to install. When `emery` is already on `PATH`, confirm with the operator before reinstalling. Install the latest prebuilt release via Homebrew, or from source; an adapter whose declared minimum `emery-version` the binary predates is refused (`unsupported-version`), and the hint prints the literal reinstall command.

```bash
brew tap augentic/tap
brew install emery
# or: cargo install --git https://github.com/augentic/emery --locked
```

Then run `emery --version` and stop on failure. A build also needs `git` 2.5 or newer on `PATH`.

2. **Elicit the target adapter and pass it as a flag** — the CLI has no interactive prompt mode: no adapter at all — and no project-root `emery.toml` carrying a `[target]` table — fails typed (`build-target-required`, exit 1). Gather conversationally: the one target adapter to build through, an exact package reference with a version — `acme:rust@1.4.0`, never `acme:rust`, `rust`, or a path; one without a version or a namespace fails typed (`adapter-reference`, exit 1) before anything loads, so ask for the version when the operator names none. An operator who keeps a config file selects it with `--config [<path>]`; omit the value only for the project-relative `emery.toml`, and a run naming no adapter discovers that file on its own. A positional adapter beside `--config` layers over the file: it takes the place of the `[target] adapter`, dropping the file's `digest`, under the file's `name` and `repository`. The repository the target lives in is the `[target] repository`, or `--repository <url|.>` in its place (a URL, read from a clone of its default branch; `"."`, the project's own repository; neither, the repository Emery keeps under the target's name). A build builds a change of that same target, so name the target the way `/emery:change` did: run the build command `emery show change` printed, whose `--config` is the change file it read; a change file with no `[target]` builds the project's target.
3. **Require the approval and check the base** — a build names the change (`--change <number>`) and the proposal ID a reviewer approved (`--proposal <id>`), as the last line of `emery show change <number>` printed them. Never invent, shorten, or reuse a proposal ID from another review. When the operator has not reviewed the change, offer `emery show change <number>` first; the build is theirs to approve. A build refuses with `proposal-stale` when the change or what is current moved since that review, so the change now resolves to another proposal: offer a fresh review, and build only the proposal it prints once the operator approves it. Pending changes in a project checkout outside `.emery/` and `.git/` are refused (`base-not-sealed`): report them, never commit or stash them on the operator's behalf. For `checkout-ahead` or `checkout-diverged`, relay the reported repository and commit IDs; only the operator verifies and selects a commit.
4. **Invoke**, in JSON mode, so the relay can read what was built and verified:

```bash
emery --format json build --change <number> --proposal <id>
# or: emery --format json build --change <number> --proposal <id> --config [<path>]
# or: emery --format json build <adapter> --change <number> --proposal <id> --config [<path>]   # the adapter in place of the file's
# or: emery --format json build <adapter> --change <number> --proposal <id> --repository .      # the target lives in the project checkout
```

A build puts one build turn and one verify turn, and can take a while on a large proposal.

## Relay

A successful receipt carries `change`, `proposal`, `target`, `repository`, `branch`, `base` and `result`, the verified commit now on the result branch, and reports the work and checks. The change is completed once the receipt is written.

- Surface the CLI output verbatim — the proposal built, its base, its changes, any records kept, what the build covered and wrote, and how many checks passed.
- Give the operator `git -C <repository> diff <base> <result>` with the receipt's values. The result is local; never check it out, move another branch, or push for the operator.
- Relay `uncovered` records to the operator; never implement them by hand.
- On non-zero exit, surface the structured error and stop, relaying the hint. A `verify-failed` failure comes after the run's one repair attempt, or from a refusal that is never repaired. It names each check of the last verdict that failed or was skipped and each record no check judged, with the last candidate and the one it repaired, or each path the verification changed in the tree it judged; the tree stays under `.emery/vcs/worktrees/`, at the path the message names, for inspection. Relay the list and let the operator decide; never fix the tree by hand, and never remove it through this skill. A `secret-detected` failure lists each path the build wrote that carries a credential and what it carries: relay the paths and the hint, never opening, quoting, or deleting the file's content. A `spec-rewritten` failure names paths under `spec/` the build touched: relay them; the tree stays for inspection. A `proposal-stale` failure means the change no longer resolves to the approved proposal, or the result branch moved before publication: relay the hint, which says to review the change again, and never retry with an ID the operator has not approved. A `change-closed` failure means the change is completed or abandoned: offer `/emery:change` to open a new one. A `change-moved` failure after publication means the result branch moved but another writer edited or abandoned the change first, so it was not completed: relay both facts. A `not_found` failure naming the change means the store holds no change of that number: offer `emery change --list`. A `target-unmanaged` failure means the target holds code and no specification. A `checkout-ahead` or `checkout-diverged` failure means the target's checkout holds commits its result branch lacks: relay the hint, which names both commits and the conditional `git update-ref`, and never move the branch for the operator. A `base-not-sealed` failure lists the pending paths: relay them and let the operator commit or stash them. A `repository-required` failure means the project is no repository: relay the hint. A `bad_request` whose message says the model backend's time budget was exhausted means one turn timed out on both tries: relay the hint. A `refused` failure means the loader rejected the release (an invalid or pre-compiled artifact, a `digest` the release does not resolve to, an export signature that does not match this binary's contract, or a release under a namespace the binary routes nowhere, which the hint says to fetch with `wkg get <reference> -o ~/.emery/adapters/`); relay the hint and let the operator decide. An `unavailable` failure means the registry fetch for a release the store lacks failed: relay it and ask the operator to check connectivity and the exact version. A `revision-not-found` failure means the `[target] repository` names no repository or has no default branch: relay the hint and ask for what it names. A `spec-incomplete`, `spec-malformed`, or `spec-ambiguous` failure means the target's `spec/` cannot be read as it stands: relay the hint and let the operator decide, never editing, restoring, or committing `spec/` through this skill.

## Tracing and output

- One tracing level governs a run: the runtime, the engine, and every adapter. A bare run is `info`, showing progress at slow steps on stderr. Each `-v` raises the level one step (debug, then trace) and each `-q` lowers it (warn, error, off). The flags override a process `RUST_LOG`; a bare run keeps one that is set.
- When the operator asks for debug, pass `-v` to every `emery` subprocess this skill runs. A subprocess that must stay silent passes `-qqq`.
- The JSON receipt is on stdout; failures and tracing are on stderr. Relay the receipt or structured error once, verbatim, and never repeat tracing lines in the closing response.
