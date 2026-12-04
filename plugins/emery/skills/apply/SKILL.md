---
name: emery-apply
description: Seal the staged candidate or amendment as the current revision by invoking `emery apply`, and relay the commit, result branch, and parent it set in the target's repository. Use whenever the operator has reviewed what `emery specify` or `emery amend` staged and wants it sealed for `emery build`.
argument-hint: [--config <path>]
---

# Apply Skill

`emery apply` is the one seal verb: it takes whatever stands in `.emery/storage` — the candidate `emery specify` staged, or the amendment [`/emery:amend`](../amend/SKILL.md) staged — and seals its three documents as `spec/spec.json`, `spec/design.json`, and `spec/plan.json` in the repository the `[target]` table names, one commit `Revision <id>`, and moves the target's one result branch, `emery/<name>`, onto it, clearing the slot. A candidate bootstraps a new target, a repository that is absent or has no commit, so it seals with no parent; an amendment seals over the commit its base was read at, the base revision its `Parent:` and the counts and parts it changed as trailers. Either seals only while the target stands as it did when the item was staged. The repository is the one `emery build` lands in: a clone of the `[target] repository` URL kept under `.emery/vcs/repos/<name>`, the project's own when the key is `"."`, or, with none named, a repository the engine creates at that path on the first seal, whose root commit is the revision's. From then on `emery build` and a bare `emery show` read the revision from the tip of that branch, and the next `emery amend` reads it as the base. Nothing is pushed, and no checkout is written: the branch stands in the clone, the project's repository, or the created repository for the operator to read or push. This skill installs or refreshes the CLI, elicits the target, invokes the verb, re-projects the sealed revision, and relays what it sealed; it commits nothing itself.

## Invocation

1. **Install or refresh the CLI** — on a machine with no `emery` binary, invoking this skill is consent to install. When `emery` is already on `PATH`, confirm with the operator before reinstalling:

```bash
brew tap augentic/tap
brew install emery
# or: cargo install --git https://github.com/augentic/emery --locked
```

Then run `emery --version` and stop on failure. A seal also needs `git` 2.5 or newer on `PATH`.

2. **Check what is staged and the target** — a seal needs a staged candidate or amendment, so run `/emery:specify` or `/emery:amend` first when nothing stands (`nothing-staged`, exit 2, otherwise), and a `[target]` table in `--config [<path>]` or the project-root `emery.toml` (`build-target-required`, exit 1, otherwise): its `repository` says where the specification lives, and `--repository <url|.>` stands in for that key alone. Under `repository = "."` the project checkout must be a repository (`repository-required`), and a candidate bootstraps it only when it has no commit, which the engine cannot seal over (`base-not-sealed`); a checkout of code is `target-unmanaged`, so a candidate needs a new target in practice. Offer `emery show spec --staged` / `emery show design --staged` / `emery show plan --staged` when the operator has not reviewed a candidate yet, and `emery show amendment` for an amendment. A candidate over a target that is not new is refused (`target-unmanaged`, `spec-legacy`, or a `spec-*` code naming what `spec/` holds): the way on is `/emery:amend` for a sealed revision, or a new `[target] name`.
3. **Invoke**, in JSON mode, so the relay can read what was sealed:

```bash
emery --format json apply
# or: emery --format json apply --config [<path>]
# or: emery --format json apply --repository .      # into the project checkout, in place of the file's repository
```

Apply puts no model turn: it writes three files and one commit. Tracing follows the plugin rule's *Tracing and output* contract.

## Re-project

After a successful seal, re-project the current revision beside the code, since the candidate or amendment the earlier projections rendered is now the revision:

```bash
emery show spec > spec.md
emery show design > design.md
emery show plan > plan.md
```

Never edit `spec/` in the target repository: its three documents are the sealed revision on the result branch, and a hand edit fails every later verb closed (`spec-mismatch`).

## Relay

A successful run's envelope carries `revision`, `parent` (the revision it amends, omitted for a candidate), `commit`, `branch` (`emery/<name>`, the result branch now at that commit), `repository` (`.` for the project checkout, else `./.emery/vcs/repos/<name>`), `kind` (`revision` for a candidate, `amendment` for an amendment), `amendment` (the amendment's id, for that kind), and `diff` against the revision it amends. Relay it, and offer the ways to take it:

- Surface the CLI output verbatim — `sealed revision <id> on emery/<name> at <commit>`, `amends <parent>` beneath it for an amendment, the repository when the seal landed outside the checkout, and the diff line — then the commands that read it, run in `repository` (`git -C .emery/vcs/repos/<name> …` when it is not the checkout): `git show --stat emery/<name>` for the commit, `git log -1 --format=%B emery/<name>` for its message — `Parent:` and `Base:`, and for an amendment the `Added:`, `Changed:`, `Retired:`, and `Parts:` trailers — and `git merge emery/<name>` to take it onto the operator's branch. Say that a checkout that then commits beyond the branch is refused (`checkout-ahead`) until the operator moves the branch onto that commit.
- Offer `/emery:build` next: it reads the sealed revision from the same repository and builds its plan over the `Revision` commit; a revision sealed from an amendment is built whole, every slice again over the earlier build, since nothing is resumed across revisions. A revision sealed with a requirement marked `[conflict]` is one to resolve with the next `/emery:amend` rather than build; say so when the amendment's `conflicts:` line named one.
- When the seal landed in a clone, offer to push the result branch to its origin, and push only when the operator asks, never forced: `git -C .emery/vcs/repos/<name> push origin emery/<name>`. When it landed in a repository the engine created, the branch is that repository's whole history: offer `git -C .emery/vcs/repos/<name> remote add origin <url>` and a push when the operator has somewhere for it to go, and leave the directory alone otherwise, since deleting it discards the revision and every build over it.
- Never commit, amend, rebase, or rewrite anything through this skill: the `Revision` commit is the engine's, its message carrying the revision, its parent, and the base it was sealed over.
- On non-zero exit, surface the structured error and stop; every refusal leaves the candidate or the amendment staged. A `nothing-staged` failure means nothing stands: run `/emery:specify` or `/emery:amend` first. A `build-target-required` failure means no `[target]` was found: relay the hint and ask for the table. A `proposal-stale` failure means the target moved since the item was staged — another seal landed, the result branch moved, or the item was staged for another target: relay the hint (re-run `/emery:amend`, or `/emery:specify` for a new target, then apply) and let the operator decide; the stale item stays staged until then. A `checkout-ahead` or `checkout-diverged` failure means the target's checkout holds commits its result branch lacks: relay the hint, which names both commits and the conditional `git update-ref` the operator runs once they have verified the commit, and never run it for them. A `target-unmanaged`, `spec-legacy`, or other `spec-*` failure means the target is not new or its `spec/` does not read: relay the hint and let the operator decide, never moving, editing, or deleting `spec/` through this skill. A `repository-required` or `base-not-sealed` failure means the `"."` checkout is no repository or has no commit: relay the hint and let the operator decide. A `revision-not-found` failure means the `[target] repository` names no repository or has no default branch, or `.emery/vcs/repos/<name>` already holds a repository the engine created: relay the hint and let the operator decide, never removing the directory through this skill. A `secret-detected` failure means a document carries a credential: relay the paths and let the operator change the source and re-run `/emery:specify`. A `spec-outdated` failure means the candidate was staged under another grammar: re-run `/emery:specify`.
