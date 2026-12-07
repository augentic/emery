---
name: merge
description: >-
  Prepares and verifies a GitHub pull request for a maintainer to squash-merge
  into augentic/emery. Invoke only when the user explicitly requests merging
  or landing a named change, never just for review, preparation, passing
  checks, or skill installation.
disable-model-invocation: true
metadata:
  delta-action: land
---

# Merge workflow for `augentic/emery`

## Authorization and limits

Follow the Git restrictions in `AGENTS.md`. The maintainer's explicit request
to land named work, including an explicit `/merge` invocation for that work,
authorizes committing that work, pushing its feature branch, and opening or
updating its pull request for this session. Do not ask for the same permission
again. Stop if the maintainer's authorization or change scope is unclear.

Never run `gh pr merge`, push directly to `main` or a release branch, close
a pull request, delete a branch, or trigger a release. The maintainer performs
the squash merge on GitHub. Never publish to the filesystem remote `local`
or bypass a repository rule or failing check.

## Prepare the feature branch

1. Confirm `origin` points to `github.com/augentic/emery` and GitHub CLI is
   authenticated. Check the current repository merge settings and active rules
   for `main` with `gh api repos/augentic/emery` and
   `gh api repos/augentic/emery/rules/branches/main`. The normal contribution
   path is a feature PR targeting `main` (`CONTRIBUTING.md`). If the rules or
   destination don't match this workflow, stop rather than guess. Release
   backports and publication follow `docs/release.md` separately.
2. Inspect the branch, commits, index, worktree diff, and untracked files.
   Identify only the authorized work and check it for secrets before staging
   or publishing. Preserve unrelated edits and staged work. Use an isolated
   working copy if needed to stage or verify the change without those edits.
   Stop if the work cannot be separated safely.
3. Fetch `origin/main`. Use a dedicated feature branch, creating one before
   committing if the work is still uncommitted on `main`. Rebase the feature
   branch onto the freshly fetched `origin/main`, with `GIT_EDITOR=true`,
   without rewriting a shared branch or risking uncommitted work. Resolve
   conflicts automatically only when the intended result is clear and
   unrelated work can be preserved. Stage only resolved paths and continue
   with `GIT_EDITOR=true git rebase --continue`. If the intent is ambiguous or
   the resolution is unsafe, stop and explain the conflict.
4. Follow `CONTRIBUTING.md` and `GOVERNANCE.md`: check for prior issue
   discussion unless this is a small, well-defined bug; link the issue when
   applicable. Cover behavioral changes at the public boundary as specified in
   `AGENTS.md`. For changes under `plugins/emery/`, bump both plugin manifests
   together: minor for a new skill, patch for skill wording only, per
   `AGENTS.md` and `CONTRIBUTING.md`. Follow the documented CLI tutorial
   update requirement when a verb's output changes.
5. Stage only the requested paths. Confirm the contributor's real-name Git
   identity and DCO acceptance before adding their sign-off. Commit
   non-interactively with a concise subject, DCO trailer, and cryptographic
   signature (`GIT_EDITOR=true git commit -S -s -m "<subject>"`). Check every
   proposed commit for its sign-off and signature, including after rebasing.
   Do not fabricate attestations, sign off for someone else, or disable
   signing. Stop on a missing identity, attestation, or signing capability.

## Verify the exact change locally

- Check `make`, `mise`, Cargo, and rustup. Use stable Rust meeting
  `Cargo.toml`'s workspace minimum and the components and `wasm32-wasip3`
  target declared by `rust-toolchain.toml`, plus nightly rustfmt. Use the
  current pinned toolkit task definitions to check prerequisites; do not
  silently install tools or accept trust prompts.
- Run `make ci` from the repository root on the exact intended tree.
  `Makefile` forwards `ci` to mise; `mise.toml` imports `mise/rust.toml` at
  `augentic/toolkit` `v0.7.0`, where `[ci]` invokes `fmt-check`, `lint`,
  `test`, `test-docs`, `docs`, `vet`, and `deny`. This includes both host and
  `wasm32-wasip3` lint passes. If the wrapper cannot run, report exactly why
  and run the available checks directly from those pinned task definitions,
  preserving their flags, environment, and conditional feature passes.
  Identify every omitted or substituted check. Do not call a fallback a
  passing `make ci` or proceed to publication without the required local gate.
- For changes under `docs/`, also run `mdbook build docs`
  (`.github/workflows/docs.yaml`, `docs/book.toml`). The book build requires
  the `mdbook-linkcheck2` backend. Treat a missing backend or broken link as a
  blocker, not a skipped success.
- Make sure the tree tested is exactly the tree intended for the PR. If
  verification requires an in-scope fix, update the signed, signed-off change
  and rerun the applicable checks on the final tree. Record the base SHA used
  for local verification.

## Publish and verify the PR

1. Immediately before pushing, compare the full outgoing commit range and
   proposed PR diff against the freshly fetched `origin/main`. Stop if either
   includes work outside the named authorization, including work already on a
   reused branch. Push only the scoped feature branch to `origin`. Reuse its
   existing open PR to `main`, or create one non-interactively with a title, summary,
   applicable issue link, and checks run. Update existing PR text without
   overwriting unrelated maintainer edits. If a rebase would require
   overwriting remote history, do not force-push without specific permission
   and confirmation that no collaborator's work would be lost.
2. Record the pushed commit SHA. CI is triggered by pushes, not by opening a
   PR (`.github/workflows/ci.yaml`); wait for it to register. Use
   `gh pr checks <number> --repo augentic/emery --watch` and
   `gh pr view <number> --repo augentic/emery --json headRefOid,state,reviewDecision,mergeStateStatus,statusCheckRollup,url`
   to verify the PR still points to that SHA. Require passing
   `ci / Deny`, `ci / Format`, `ci / Vet`, `ci / Clippy`, `ci / Test`, and
   `ci / Docs` from the pinned reusable CI workflow, plus every applicable
   check required by the current rules. Scheduled audit and post-merge docs
   deployment are not PR checks (`.github/workflows/audit.yaml`,
   `.github/workflows/docs.yaml`). Never count pending, failing, missing, or
   unverifiable required checks as passing. If the head changes, verify the
   new head rather than reusing old results.
3. Require approval from at least one maintainer for the current revision
   (`CONTRIBUTING.md`, `GOVERNANCE.md`), as well as any additional applicable
   GitHub approval and signing rules. Report missing approval or any other
   blocker; don't dismiss reviews or treat a GitHub bypass as satisfying
   contribution policy.

## Manual squash-merge gate

Stop at the GitHub maintainer gate. Check the live GitHub `main` SHA and
report if it differs from the base used for local verification; do not imply
that the checks covered the new base. Give the maintainer the PR URL and number,
head SHA, base branch and tested base SHA, check results, and current review
status. Say the change has not merged if the PR is still open, even if it is
ready. If GitHub already shows the PR as merged, verify the squash commit is
on `origin/main` and report that result. Do not perform the merge yourself.
