# Building and verifying a proposal

This page explains how `emery build` turns the proposal [`emery specify`](../reference/cli/specify.md) staged for a target into code, and how that code is verified without the verifier changing what it judges. It is for developers and adapter authors who want to know what a target adapter is asked to do and why the engine, not the adapter, decides whether a build passed.

## Contents

- [From proposal to assignment](#from-proposal-to-assignment)
  - [Operations carry the old record](#operations-carry-the-old-record)
  - [Kept records on first use](#kept-records-on-first-use)
- [One tree, two turns](#one-tree-two-turns)
  - [Where the build runs](#where-the-build-runs)
  - [Why the verification cannot change the tree](#why-the-verification-cannot-change-the-tree)
- [Who decides the verdict](#who-decides-the-verdict)
- [What a build does not do yet](#what-a-build-does-not-do-yet)
- [See also](#see-also)

---

## From proposal to assignment

A proposal is a whole grammar 11 pair, staged beside the commit it was drafted over. Its change list — each requirement and decision it adds, changes, or retires, by ID — is derived against the pair at that commit, and is the same list [`emery show amendment`](../reference/cli/show.md) reviews.

A build hands the target adapter that list as an **assignment**. The work is the operations. The proposed specification and design come whole beside them, but only as reference: an adapter never has to infer what to do by comparing two specifications, and never parses Markdown to find a requirement's scenarios.

A build refuses a proposal drafted over anything other than what is current (`proposal-stale`). The change list is only meaningful against the pair it was derived from.

### Operations carry the old record

An operation names a record by ID. A change or a retirement also carries the record as the base held it. The record as the proposal holds it is in the proposed pair, under the same ID, so every fact crosses the contract once.

The old record matters most for a retirement. A retired requirement is absent from the proposed specification. Its old route, statement, and scenarios are the only place an adapter can learn what to remove — for example, the CSV route of an export the proposal withdraws. A verification judges a retirement by those same old scenarios.

### Kept records on first use

The first build of a target that already holds a pair has never been verified against it. On that build, every record the change list leaves alone is **kept**: the build is told to keep it standing, and the verification judges it too. Once a result exists, a build keeps nothing, and only what the proposal touches is judged.

---

## One tree, two turns

A build puts two tasks to the adapter in one tree: `build(assignment)`, then `verify(assignment)`.

### Where the build runs

Each run claims a tree of its own under `.emery/vcs/worktrees/`, named `<target>.<n>` for the lowest `n` nothing stands at. The claim is one directory creation, so two runs never share a tree, and a tree an earlier or a concurrent run holds is never removed to make room. A run removes only the tree it claimed.

The build runs in a working copy of the target's repository, cut there at the commit the proposal was drafted over. The checkout and the result branch are never touched.

A new target has no commit to cut a working copy at. Its build runs in a throwaway repository claimed the same way, which the adapter first initialises with its layout. The target's own repository is not created. Only a repository Emery keeps starts a new target; a project checkout with no commit is refused (`base-not-sealed`), as `emery specify` refuses it.

What the build changed is read as Git's pending changes against the commit the tree was cut at. So after every task the engine checks that the tree still stands on that commit, or on none for a throwaway repository. An adapter whose shell made or moved commits there is refused before its changes are read against another commit.

Before anything is verified, what the build changed is held to two gates: nothing under `spec/`, which only the engine writes (`spec-rewritten`), and no credential (`secret-detected`).

### Why the verification cannot change the tree

A verifier that can repair what it judges can make any tree pass. So the verification turn carries no tool that writes the tree, and the engine checks the tree itself rather than trusting the turn:

- Before the verification, the engine records each path the build changed, what Git reports of it, and what stands there: a file or a symbolic link, and a digest of its bytes.
- Afterwards, any difference at one of those paths — its bytes, a file swapped for a link, the path back as the base held it — or a newly changed file the base tracks refuses the verdict, whatever it said (`verify-failed`).
- A new file the checks wrote — build output, coverage reports — is their own output. It is never read, and is discarded with the tree.
- A file Git ignores is no part of what a commit would carry, so neither the build's nor the verification's ignored files are compared.

A needed repair is the build's to make. A verification that finds one reports the check as failed.

Two gaps remain, both needing the model backend or the version-control capability:

- A file edited and restored within the same verification turn is not detected. Closing it needs a read-only shell, recorded as hardening for publication.
- A file's mode is not read: the engine runs as a WebAssembly guest, whose filesystem shows no permission bits. A mode change to a file the base tracks is caught, since Git reports it as a change. A mode change to a file the build added or changed, with its bytes left alone, is not.

---

## Who decides the verdict

A verdict is one result per check: the record it judges, the 1-based scenario for a requirement check, the command, how it ended (`passed`, `failed`, or `skipped`), and the tail of its output. It carries no pass or fail of its own.

The engine decides it. A verdict passes only when no check failed or was skipped, and every record the assignment needs judged has a check:

- each scenario of a requirement the proposal adds or changes;
- each requirement it retires, as a whole;
- each decision it adds or changes;
- each kept requirement. A kept decision is kept standing, but needs no check of its own.

A missing result is a failure, never a correction sent back to the model. Asking the model for a result it did not report would push it to invent one. The SDK sends a correction only for a malformed result, such as a check naming a record outside the assignment or a scenario the record does not hold.

The check results are still the adapter's own report. Results Emery observes itself — each command the backend ran, with its exit status — are required before a verified build is published, and come from the model backend.

---

## What a build does not do yet

A passing build commits nothing and moves no branch. Its tree is removed; a failing build leaves its tree for inspection. Committing the verified result as a private candidate, and publishing it onto the result branch, are the follow-up issues #423 and #424.

---

## See also

- [`emery build`](../reference/cli/build.md) — the command's options, output, and error codes.
- [Revision lifecycle](revision-lifecycle.md) — what is current for a target, and how a proposal is staged.
- [Security, sandboxing, and gates](security-and-sandbox.md) — worker grants, the kernel sandbox, `spec-rewritten`, and `secret-detected`.
- [Author a custom adapter](../how-to/author-an-adapter.md) — writing the build and verify prompts.
