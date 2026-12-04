# Evolving a specification with `emery amend`

This tutorial walks you through updating an existing sealed specification using `emery amend`, reviewing the staged amendment diff, sealing the new revision onto the target's result branch, and rebuilding your project. It continues directly from the scratch project created in [Your first specification and build](quickstart.md).

## Contents

- [Why `emery amend` instead of `emery specify`?](#why-emery-amend-instead-of-emery-specify)
- [1. Modify an existing source document](#1-modify-an-existing-source-document)
- [2. Stage and review the amendment](#2-stage-and-review-the-amendment)
- [3. Seal the amendment and rebuild](#3-seal-the-amendment-and-rebuild)
- [4. Add a new requirement and technology decision](#4-add-a-new-requirement-and-technology-decision)
- [5. Trigger and resolve a source conflict](#5-trigger-and-resolve-a-source-conflict)
- [6. Why `emery specify` refuses a sealed target](#6-why-emery-specify-refuses-a-sealed-target)
- [Next steps](#next-steps)

---

## Why `emery amend` instead of `emery specify`?

Once a specification is sealed and built, requirements (`REQ-001`) and plan parts (`PART-001`) are referenced across commits, tests, and code. Running `emery specify` again would synthesize a brand-new specification from scratch and renumber requirements from `REQ-001`.

[`emery amend`](../reference/cli/amend.md) instead treats your inputs as an incremental **change** against the currently sealed revision:

- Existing requirements that match a change claim keep their `REQ-NNN` ID and become `changed`.
- Untouched requirements are copied byte-for-byte as `unchanged`.
- Brand-new behaviours receive new `REQ-NNN` IDs starting above the current specification's highest ID.
- Only affected requirements, design sections, and plan parts are redrafted.

---

## 1. Modify an existing source document

In your scratch project from the previous tutorial (where the first revision and its build stand on `emery/greeting`), update `docs/greeting.md` so the greeting returns `'hello, world'` instead of `'hello'`:

```bash
cat > docs/greeting.md <<'EOF'
# Greeting

GET /greeting returns the static string 'hello, world'.

Acceptance:

- The response body is exactly `hello, world`.
EOF
```

---

## 2. Stage and review the amendment

Run `emery amend` (which automatically discovers `emery.toml` in the project root):

```bash
"$emery" -v amend
```

```text
staged amendment <amendment-id>
  base <first-revision-id> at <base-commit>
  0 added, 1 changed, 0 retired, 0 conflict, 0 unchanged
  stems: greeting
  nothing sealed; `emery show amendment` reviews it
```

Inspect the staged amendment with [`emery show amendment`](../reference/cli/show.md#reviewing-a-staged-amendment-emery-show-amendment):

```bash
"$emery" show amendment
```

Under `## Changed`, you will see `REQ-001` (`greeting.behaviour`) showing both `Before:` (the previous `'hello'` statement) and `After:` (the updated `'hello, world'` statement), along with its redrafted acceptance scenario. Because the requirement kept its stem (`greeting`) and no technology decision changed, the design and part structure needed no extra model turns.

---

## 3. Seal the amendment and rebuild

Seal the staged amendment into the repository with [`emery apply`](../reference/cli/apply.md#sealing-an-amendment):

```bash
"$emery" apply
```

```text
sealed revision <second-revision-id> on emery/greeting at <commit-sha>
  amends <first-revision-id>
  repository ./.emery/vcs/repos/greeting
  diff vs <first-revision-id>: spec +0 -0 ~1, design +0 -0 ~0, plan +0 -0 ~0
```

Notice the `amends <first-revision-id>` line. The result branch moved from the first build's head onto the new commit. Inspect its message:

```bash
git -C .emery/vcs/repos/greeting log -1 --format=%B emery/greeting
```

The commit carries `Parent: <first-revision-id>`, `Base:`, and the summary trailers `Added: 0`, `Changed: 1`, `Retired: 0`.

Now build the amended revision, which moves the same branch on again:

```bash
"$emery" -v build
```

---

## 4. Add a new requirement and technology decision

You can also pass an inline `--description` on the command line alongside `--config` to layer an ad-hoc change over your `emery.toml` sources.

> [!IMPORTANT]
> Always include `--config` when passing `--description` or `<adapter>` to `emery amend` so Emery still reads `[target]` and `[[source]]` from `emery.toml`.

Let's add a `GET /farewell` endpoint and specify that its phrasebook is stored in PostgreSQL, sealing in the same run with `--apply`:

```bash
"$emery" -v amend --config \
  --description "example:source@0.1.0=GET /farewell returns the static string 'bye'. Keep the farewell's phrasebook in PostgreSQL." \
  --apply
```

Emery extracts both the `docs` directory (which restates `greeting.behaviour`, leaving `REQ-001` `unchanged`) and the inline description (which adds `farewell.behaviour` as `REQ-002` and emits a `decision` claim for PostgreSQL):

```text
staged amendment <amendment-id>
  base <second-revision-id> at <base-commit>
  1 added, 0 changed, 0 retired, 0 conflict, 1 unchanged
  stems: farewell
  design: overview, apis
  parts: farewell (new)
  sealed revision <third-revision-id> on emery/greeting at <commit-sha>
    amends <second-revision-id>
```

Inspect the updated specification, design, build plan, and build schedule:

```bash
# REQ-002 appears alongside REQ-001, and names no database technology
"$emery" show spec

# PostgreSQL appears in ## APIs and integrations inside the design
"$emery" show design

# PART-002 (farewell) is added alongside PART-001 (greeting)
"$emery" show plan
"$emery" show schedule
```

Build the updated plan:

```bash
"$emery" -v build
```

---

## 5. Trigger and resolve a source conflict

When two sources at the same authority rank make contradicting statements about the same requirement, neither outranks the other and Emery records a `[conflict]`.

Pass an inline `--description` using `example:source@0.1.0` that contradicts `docs/greeting.md` (`'howdy'` vs. `'hello, world'`):

```bash
"$emery" -v amend --config \
  --description "example:source@0.1.0=GET /greeting returns the static string 'howdy'."
"$emery" show amendment
```

Under `## Conflict`, `REQ-001` is marked `[conflict]` with both competing statements noted and `Note: Operator reconciliation required.`. You can still seal a conflicted amendment so the disagreement is recorded in Git:

```bash
"$emery" apply
"$emery" show spec
```

To resolve the conflict, make the sources agree—either edit `docs/greeting.md` to match or drop the contradicting inline description—and run `emery amend` again:

```bash
"$emery" -v amend
"$emery" show amendment
"$emery" apply
"$emery" show spec
"$emery" -v build

# Inspect the five revisions sealed along the one result branch
git -C .emery/vcs/repos/greeting log --oneline --first-parent emery/greeting
git -C .emery/vcs/repos/greeting for-each-ref refs/heads/emery/
```

---

## 6. Why `emery specify` refuses a sealed target

`emery specify` drafts only into a **new** target: one whose repository is absent or has no commit. `greeting` now holds a sealed revision, so `emery specify` refuses before loading any adapters, and nothing of your amendment history is touched:

```bash
"$emery" specify
# error[spec-legacy]: ... holds grammar 10 documents ...
```

A sealed revision changes only through `emery amend`. To draft a specification from scratch, name a new target instead: change `name` under `[target]` in `emery.toml` (for example, to `greeting-v2`) and run `emery specify` again. The old target and its result branch stay as they are.

```bash
sed -i.bak 's/^name = "greeting"$/name = "greeting-v2"/' emery.toml
"$emery" -v specify --apply
git -C .emery/vcs/repos/greeting-v2 log -1 --format=%B emery/greeting-v2   # a root commit, no Parent: trailer
"$emery" show spec

# Clean up the scratch project
cd - && rm -rf "$project"
```

---

## Next steps

- [Set authority ranks and resolve source conflicts](../how-to/resolve-conflicts.md) — learn how to handle `[conflict]` requirements when sources disagree.
- [Retire requirements explicitly or by scope](../how-to/retire-requirements.md) — learn how to remove obsolete requirements during an amendment.
- [Merge specifications across Git branches](../how-to/merge-branches.md) — learn how two developers amending a specification on separate branches merge their work.
