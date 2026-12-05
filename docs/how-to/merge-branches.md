# Merge specifications across Git branches

This guide shows how to resolve Git merge conflicts in `spec/` when two developers or clones independently seal amendments against the same base revision of one target.

## Contents

- [Why `spec/` conflicts when lines diverge](#why-spec-conflicts-when-lines-diverge)
- [Step-by-step resolution workflow](#step-by-step-resolution-workflow)
  - [1. Merge both lines on a branch you own](#1-merge-both-lines-on-a-branch-you-own)
  - [2. Keep one line's `spec/` directory whole](#2-keep-one-lines-spec-directory-whole)
  - [3. Select the merge commit](#3-select-the-merge-commit)
  - [4. Re-run the other line's `emery amend`](#4-re-run-the-other-lines-emery-amend)
- [Why hand-merging `spec/*.json` fails (`spec-mismatch`)](#why-hand-merging-specjson-fails-spec-mismatch)
- [Runnable example with the mock adapters](#runnable-example-with-the-mock-adapters)
- [See also](#see-also)

---

## Why `spec/` conflicts when lines diverge

Every target has one result branch, `emery/<target>`, in each repository that holds it. Suppose two operators each hold a copy of the target `shop`, both at the same sealed revision, and each runs `emery amend --apply`:

- Operator A adds `REQ-010` (`orders.cancel`), and A's `emery/shop` moves onto A's seal.
- Operator B adds `REQ-010` (`health.ping`), and B's `emery/shop` moves onto B's seal.

Because each seal writes `spec/spec.json` whole and content-addresses the documents together, merging the two lines produces a Git conflict in `spec/spec.json` (and potentially `spec/design.json` and `spec/plan.json`).

Emery never merges or adopts the other line for you. A checkout that holds both lines is refused `checkout-diverged` until you select one commit as the result.

**Never hand-edit or line-merge `spec/*.json`.** Instead, keep one line's `spec/` directory whole, select that merge commit, then re-run the other line's `emery amend` on top of it.

---

## Step-by-step resolution workflow

### 1. Merge both lines on a branch you own

On a branch of your own (never `emery/<target>` itself), merge the other operator's line into yours:

```bash
git switch -c integrate emery/shop
git merge <their-line>
# Auto-merging spec/spec.json
# CONFLICT (content): Merge conflict in spec/spec.json
```

All non-`spec/` files (such as your updated documentation or source code from both lines) merge normally in Git.

### 2. Keep one line's `spec/` directory whole

Check out all three files under `spec/` from one line as a single unit, and commit the merge:

```bash
# Keep your own spec/{spec,design,plan}.json whole:
git checkout emery/shop -- spec/

# Complete the Git merge commit:
git commit --no-edit
```

The merge commit now holds the source files from both lines, and `spec/` holds the valid, internally consistent revision `<rev-a>`.

### 3. Select the merge commit

Your checkout is now ahead of `emery/shop`, so every verb but `show` refuses `checkout-ahead`. Review what the merge changed under `spec/`, then move the result branch onto it, only if the branch still stands where you read it:

```bash
git diff emery/shop integrate -- spec/       # nothing: spec/ is <rev-a> whole
git update-ref refs/heads/emery/shop integrate <rev-a-commit>
```

### 4. Re-run the other line's `emery amend`

Now re-run the other line's `emery amend` (and `emery apply`) against the selected commit:

```bash
# Re-apply Branch B's change on top of the kept revision <rev-a>:
emery amend --config <branch-b-sources> --apply

# Verify that both lines' changes are now present under <rev-a> as parent:
emery show spec
```

The new revision `<combined-rev>` cleanly incorporates Branch B's changes on top of `<rev-a>`, assigns non-colliding `REQ-NNN` and `PART-NNN` IDs, records `Parent: <rev-a>`, and moves `emery/shop` onto it.

---

## Why hand-merging `spec/*.json` fails (`spec-mismatch`)

Emery verifies cross-document integrity (`Revision::findings`) every time it reads `spec/` at the commit that is current:

- Every requirement in `spec.json` must be placed in exactly one part in `plan.json`, and `plan.json` may not reference any requirement ID absent from `spec.json`.
- Every `data` type key in `design.json` must be owned by exactly one part in `plan.json`.

If you commit conflict markers inside `spec/*.json`, hand-edit a JSON file, or take `spec.json` from one line alongside `design.json` and `plan.json` from the other, and select that commit, `emery show`, `emery amend`, `emery apply`, and `emery build` will all refuse with `spec-mismatch`:

```text
error[spec-mismatch]: `spec/` at commit `<commit>` holds documents that read as no revision ...
  hint: on a branch you own, restore the whole directory from a known-good revision (`git restore --source=<good-commit> --staged --worktree -- spec/`), commit the repair, and select that commit
```

Checking out one line's `spec/` whole (`git checkout <branch> -- spec/`) and re-running the other line's `emery amend` guarantees that requirement IDs, data type ownership, and content digests remain valid.

---

## Runnable example with the mock adapters

Using the `$project` directory from [Evolving a specification with `emery amend`](../tutorials/amending-a-spec.md), you can reproduce two diverging lines with a copy of the project, since the target's repository lives under `.emery/vcs/repos/greeting`:

```bash
# Copy the project to simulate a second operator holding the same target
cp -R "$project" "$project-b"
repo="$project/.emery/vcs/repos/greeting"

# Each operator amends the current revision with a different inline description and seals it
"$emery" -v amend --config \
  --description "example:source@0.1.0=GET /farewell returns the static string 'so long'." \
  --apply
(
  cd "$project-b" \
    && "$emery" -v amend --config \
      --description "example:source@0.1.0=GET /ping returns the static string 'pong'." \
      --apply
)

# Merge both lines in a clone of your own, keeping your side's three documents whole
git clone --quiet --branch emery/greeting "$repo" "$project-integrate"
cd "$project-integrate"
git fetch --quiet "$project-b/.emery/vcs/repos/greeting" emery/greeting
git switch --quiet -c integrate
git merge FETCH_HEAD                            # CONFLICT (content): spec/spec.json
git checkout emery/greeting -- spec/
git commit --quiet --no-edit
git push --quiet origin integrate
cd "$project"

# Select the merge commit, only if the result branch has not moved since
git -C "$repo" update-ref refs/heads/emery/greeting integrate "$(git -C "$repo" rev-parse emery/greeting)"
"$emery" show spec                              # Holds farewell ('so long'), no ping yet

# Re-run the second line's amendment on top of the selected revision
"$emery" -v amend --config \
  --description "example:source@0.1.0=GET /ping returns the static string 'pong'." \
  --apply
"$emery" show spec                              # Both farewell and ping, with Parent: <farewell-rev>
rm -rf "$project-b" "$project-integrate"
```

---

## See also

- [Revision lifecycle](../explanation/revision-lifecycle.md#the-result-branch) — how the result branch decides what is current, and how you select a commit of your own.
- [Evolving a specification with `emery amend`](../tutorials/amending-a-spec.md) — step-by-step amendment tutorial.
