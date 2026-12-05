# `emery apply`

This page is the CLI reference for `emery apply`, which commits the currently staged candidate revision or amendment into your target Git repository under `spec/`, moves the target's result branch `emery/<target>` onto it, and clears the staging area. It is for developers and operators sealing reviewed specifications.

## Contents

- [Synopsis](#synopsis)
- [Description](#description)
  - [Sealing a candidate](#sealing-a-candidate)
  - [Sealing an amendment](#sealing-an-amendment)
  - [`spec/` is the engine's](#spec-is-the-engines)
  - [Refusals](#refusals)
- [Options](#options)
- [JSON output](#json-output)
- [Text output](#text-output)
- [See also](#see-also)

---

## Synopsis

```bash
emery apply                          # uses [target] from project-root emery.toml
emery apply --config [<path>]        # uses [target] from the specified config file
emery apply --repository <url|.>     # overrides [target] repository
```

---

## Description

`emery apply` takes the candidate revision staged by [`emery specify`](specify.md) or the amendment staged by [`emery amend`](amend.md) and **seals** it as the current revision in the target Git repository configured under `[target]` in [`emery.toml`](../config.md).

When sealing, Emery:

1. Resolves the target repository (`"."` for the project repository, a clone of a Git URL at `.emery/vcs/repos/<name>`, or an engine-created repository at `.emery/vcs/repos/<name>` when `repository` is omitted).
2. Resolves what is current for the target, as [`emery specify`](specify.md#a-target-is-new-or-refused) does, and refuses a checkout holding commits the result branch lacks (`checkout-ahead`, `checkout-diverged`). Under `--apply` on `specify` or `amend`, this is read again at the seal, after drafting, rather than taken from the run's first read.
3. Checks the item's binding: the same target, commit, and result branch (`proposal-stale` otherwise). If `specify` named no target, `apply` validates a new managed destination and records it in the staged item **before** making the first Git write.
4. Creates a temporary Git worktree at `.emery/vcs/revision` starting from the base commit, or, for a repository the engine creates, creates it and seals in its checkout, only while it still has no commit (`proposal-stale` otherwise).
5. Writes `spec/spec.json`, `spec/design.json`, and `spec/plan.json` and scans them with the [secret gate](../../explanation/security-and-sandbox.md#the-secret-gate-secret-detected).
6. Commits the three files with a structured `Revision <id>` message, moves the local branch `emery/<target>` to that commit, removes the temporary worktree, and clears the staging area.

Sealing never modifies your checked-out working tree or moves your active branch.

A seal interrupted part way can be run again on the bound target. Identical documents alone do not let an unbound candidate adopt an existing target:

- If the result branch's tip already holds the staged revision byte for byte, `emery apply` seals nothing, leaves the branch where it stands, and clears the staging area.
- With no result branch, a head holding the revision is adopted only where it is a candidate's root commit in a repository the engine created, left by a seal that stopped before moving the branch. `emery apply` points the branch at it and clears the staging area. Any other head is a target that is not new.

For a conceptual walkthrough of target repository modes, commit trailers, and revision resolution, see [Revision lifecycle](../../explanation/revision-lifecycle.md#how-emery-apply-seals-a-revision).

### Sealing a candidate

A candidate staged by `emery specify` bootstraps only an absent or empty Emery-managed repository. Omit `repository` to seal it as the root commit, with no `Parent:` trailer. Other destinations are refused as described under [`emery specify`](specify.md#a-target-is-new-or-refused); the candidate stays staged.

### Sealing an amendment

An amendment staged by `emery amend` carries its amended `spec`, `design`, and `plan` (each with `parent` set to `base.revision`) alongside the exact `base` (`{ revision, commit }`) it was prepared against:

- **Base verification (`proposal-stale`):** Before writing anything, Emery verifies that the target is still current at `base.revision` on `base.commit`, with its result branch where it stood when the amendment was staged. If another revision was sealed or the branch moved in the meantime, `emery apply` fails with `proposal-stale` (exit `1`) and leaves the amendment staged so you can re-run `emery amend`.
- **Commit trailers:** The sealed commit is created on top of `base.commit` with `Revision:`, `Parent:`, and `Base:` trailers, followed by summary trailers:
  - `Added: <count>`
  - `Changed: <count>`
  - `Retired: <count>`
  - `Parts: PART-002 orders changed, PART-004 export removed` *(omitted when no parts changed)*
- **Conflicts allowed:** Requirements in `[conflict]` do not block `emery apply`; they are sealed into `spec/spec.json` with `[conflict]` status and competing statements recorded as notes so you can reconcile them in a subsequent amendment.

### `spec/` is the engine's

The root-level `spec/` directory in the target repository is reserved exclusively for Emery's documents (nested directories like `src/spec/` are untouched). `emery apply` refuses to seal if:

- **`spec/` holds files and no specification (`spec-ambiguous`):** move your files elsewhere on a branch you own.
- **Grammar 10 documents were edited or merged by hand (`spec-mismatch`):** after a `git merge` of two lines that each sealed a revision, the three JSON files fail to parse or fail cross-document consistency (`Revision::findings`, such as a part referencing a missing requirement ID or data type). Keep one line's three files whole (`git checkout <branch> -- spec/`), commit, select that commit, and re-run the other line's `emery amend`.

### Refusals

If `emery apply` fails, the documents stay staged. Refusing a destination before the seal starts leaves an untargeted draft unbound. Once sealing starts, the binding persists so a retry can finish on the same target.

| Error code | Exit | Cause | Recovery |
| --- | --- | --- | --- |
| `nothing-staged` | `2` | Nothing is currently staged in `.emery/storage/`. | Run `emery specify` or `emery amend` first, or pass `--apply` to either command. |
| `build-target-required` | `1` | No `[target]` table found in `--config` or the project-root `emery.toml`. | Add a `[target]` table to `emery.toml` or pass `--config <path>`. |
| `proposal-stale` | `1` | The item was staged for another target, or the target's commit or result branch moved since, or the amendment's base is no longer current at its commit. | Re-run `emery amend` against the current revision, or `emery specify` for a new target, then `emery apply`. |
| `checkout-ahead` / `checkout-diverged` | `1` | The repository's head holds commits the result branch lacks. | Verify the commit, then run the conditional `git update-ref` the hint names. |
| `target-unmanaged` / `spec-legacy` | `1` | A candidate cannot replace existing code or a grammar 10 revision. | Seal the candidate in a new managed target. To change the old revision, select its target again and run `emery amend` after the slot clears. |
| `spec-incomplete` / `spec-malformed` / `spec-unsupported` / `spec-ambiguous` / `spec-mismatch` | `1` | The target's `spec/` does not read as what a seal can land over. | Fix what the message names on a branch you own, then select that commit. |
| `spec-outdated` | `1` | The staged item uses another `emery` grammar stamp. | Stage it again with `emery specify`. |
| `secret-detected` | `1` | One of the staged specification documents contains a credential pattern. | Remove the secret from your source input, re-run `specify` or `amend`, and `apply` again. |
| `repository-required` | `1` | `[target] repository = "."` is set, but the project directory is not a Git repository. | For a new specification, omit `repository` from `[target]`. For an amendment, select the target it was drafted against. |
| `base-not-sealed` | `1` | `[target] repository = "."` is set, but the repository has no commits yet, which the engine cannot seal over. | Name a target with no `repository`, so Emery creates its own. |
| `revision-not-found` | `2` | The `[target] repository` URL does not exist, has no default branch, or conflicts with an engine-created repository of the same `name`. | Check the URL and its default branch. For a new specification use a fresh target name and omit `repository`; Emery does not seed empty remotes. |
| `bad_gateway` | `4` | The remote `[target] repository` could not be reached. | Check network and Git credentials and retry. |

This is the CLI command invoked by the [`/emery:apply`](../../../plugins/emery/skills/apply/SKILL.md) Cursor skill.

---

## Options

| Option | Short | Description |
| --- | --- | --- |
| `--repository <url\|.>` | — | Target Git repository where the revision is sealed (`"."` for the project repository, or a Git URL cloned under `.emery/vcs/repos/<name>`). Overrides `[target] repository` in `emery.toml`. |
| `--config [<path>]` | `-c` | Path to configuration file containing `[target]` (defaults to `emery.toml` when `<path>` is omitted; discovered automatically when `--config` is not passed). |
| `--format <text\|json>` | — | Output format (`text` or `json`; env `EMERY_FORMAT`). |

---

## JSON output

When `--format json` is passed, `emery apply` writes a single JSON object to `stdout` (see [CLI output shapes](../cli-output-shapes.md#emery-apply) for a full example):

| Field | Type | When present | Description |
| --- | --- | --- | --- |
| `revision` | `string` | Always | SHA-256 ID of the newly sealed revision. |
| `parent` | `string` | When sealing an amendment | SHA-256 ID of the revision the amendment amends. |
| `commit` | `string` | Always | Git commit SHA where `spec/{spec,design,plan}.json` were sealed. |
| `branch` | `string` | Always | The target's result branch, `emery/<target>`, now at `commit`. |
| `repository` | `string` | Always | Target repository path (`"."` or `"./.emery/vcs/repos/<name>"`). |
| `kind` | `"revision"` \| `"amendment"` | Always | Whether a `specify` candidate (`"revision"`) or an `amend` change (`"amendment"`) was sealed. |
| `amendment` | `string` | When `kind == "amendment"` | SHA-256 ID of the staged amendment that was sealed. |
| `diff` | `object` | When sealing an amendment | Diff against the revision it amends (`spec.retired` holds withdrawn requirements). |

---

## Text output

```text
sealed revision 9f8e7d6c… on emery/shop at 4e5f6a7b
  amends 1a2b3c4d…
  repository ./.emery/vcs/repos/shop
  diff vs 1a2b3c4d: spec +0 -0 ~1 retired 1, design +0 -0 ~0, plan +0 -0 ~1
```

- `  amends <parent>` is printed only when `kind` is `"amendment"`.
- `  repository <path>` is printed only when `repository` is not `"."`.

---

## See also

- [`emery specify`](specify.md) — stage a candidate revision from scratch.
- [`emery amend`](amend.md) — stage an incremental amendment against the current revision.
- [`emery show`](show.md) — inspect the sealed revision in Markdown or JSON.
- [`emery build`](build.md) — build the sealed revision's plan wave by wave.
- [Revision lifecycle](../../explanation/revision-lifecycle.md) — how staging, sealing, and the result branch work.
