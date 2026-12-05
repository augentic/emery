# Your first specification and build

This step-by-step tutorial walks you through setting up a new Emery project, extracting a specification from Markdown documentation, sealing that specification into Git, and building it with a target adapter. It is for developers using Emery for the first time.

## Contents

- [Prerequisites](#prerequisites)
- [1. Prepare the mock adapters and scratch project](#1-prepare-the-mock-adapters-and-scratch-project)
- [2. Configure `emery.toml`](#2-configure-emerytoml)
- [3. Generate and review a candidate specification](#3-generate-and-review-a-candidate-specification)
- [4. Seal the specification into Git (`emery apply`)](#4-seal-the-specification-into-git-emery-apply)
- [5. Build the plan (`emery build`)](#5-build-the-plan-emery-build)
- [6. Merge the verified build onto your branch](#6-merge-the-verified-build-onto-your-branch)
- [Next steps](#next-steps)

---

## Prerequisites

Before starting, make sure you have the following installed:

- **`emery` binary** (either installed on your `PATH` or built from this repository with `cargo build --release`).
- **[`cursor-sdk-bridge`](https://github.com/cursor/sdk-bridge)** on your `PATH` (see [Installing `cursor-sdk-bridge`](#installing-cursor-sdk-bridge) below).
- **`CURSOR_API_KEY`** exported in your shell environment (or loaded from a `.env` file).
- **`git` 2.5 or newer** on your `PATH` (`GIT_BINARY` names another).

### Installing `cursor-sdk-bridge`

```bash
curl -fsSL -o /tmp/cursor-sdk-bridge.tar.gz \
  https://github.com/cursor/sdk-bridge/releases/latest/download/cursor-sdk-bridge-standalone-darwin-arm64.tar.gz \
  && tar -xzf /tmp/cursor-sdk-bridge.tar.gz -C /tmp \
  && install /tmp/bin/cursor-sdk-bridge ~/.local/bin/cursor-sdk-bridge

cursor-sdk-bridge --help
```

See the [Cursor SDK Bridge documentation](https://cursor.com/docs/sdk/bridge) for other platforms.

---

## 1. Prepare the mock adapters and scratch project

To make this tutorial self-contained without downloading external packages, we will build the repository's two minimal example adapters (`example:source@0.1.0` and `example:target@0.1.0`) and copy them into the local adapter store (`~/.emery/adapters`).

From the root of the `emery` repository, run:

```bash
# Build the emery binary and the two WebAssembly example adapters
cargo build --release
cargo build --examples --target wasm32-wasip3 --release

# Copy the built .wasm components into the local adapter store
mkdir -p ~/.emery/adapters
cp target/wasm32-wasip3/release/examples/source.wasm ~/.emery/adapters/example_source@0.1.0.wasm
cp target/wasm32-wasip3/release/examples/target.wasm ~/.emery/adapters/example_target@0.1.0.wasm
```

Next, create a clean temporary directory for our tutorial project and initialize it as a Git repository:

```bash
export CURSOR_API_KEY=<your-cursor-api-key>
emery=$PWD/target/release/emery

project=$(mktemp -d)
cd "$project"
```

Create a single Markdown documentation file at `docs/greeting.md` (or copy [`examples/docs`](../../examples/docs/greeting.md) and [`examples/emery.toml`](../../examples/emery.toml) directly from the repository with `cp -R examples/docs examples/emery.toml "$project"` before `cd "$project"`):

```bash
mkdir -p docs
cat > docs/greeting.md <<'EOF'
# Greeting

GET /greeting returns the static string 'hello'.

Acceptance:

- The response body is exactly `hello`.
EOF
```

---

## 2. Configure `emery.toml`

Create an `emery.toml` file in the root of your scratch project. This file tells Emery which source adapters to read from and which target to seal and build into:

```bash
cat > emery.toml <<'EOF'
[[source]]
name = "docs"
adapter = "example:source@0.1.0"
path = "docs/"

[target]
name = "greeting"
adapter = "example:target@0.1.0"
EOF
```

Here:

- `[[source]]` names the source `"docs"` and points `example:source@0.1.0` at `docs/`.
- `[target]` names the target `greeting` and selects `example:target@0.1.0`. It names no `repository`, so Emery creates one of its own at `.emery/vcs/repos/greeting` on the first seal. The target is **new**: `emery specify` drafts only into a target whose repository is absent or has no commit.

The project directory itself needs no Git repository.

---

## 3. Generate and review a candidate specification

Run [`emery specify`](../reference/cli/specify.md) to extract claims from `docs/` and synthesize a specification (`spec`), architectural design (`design`), and build plan (`plan`):

```bash
"$emery" -v specify
```

Emery prints the content-addressed ID of the staged candidate revision:

```text
staged candidate <revision-id>
  plan: 1 part in 1 wave, widest 1
  nothing sealed; `emery apply` seals it
```

At this stage, nothing has been committed to Git. The candidate sits in the local staging area (`.emery/storage/`). Review the staged Markdown projections using [`emery show --staged`](../reference/cli/show.md):

```bash
"$emery" show spec --staged
"$emery" show design --staged
"$emery" show plan --staged
```

In `show spec --staged`, you will see `REQ-001` (`greeting.behaviour`) with `Status: agreed`, `Sources: docs (docs/greeting.md#L1-L7)`, the requirement statement, and its acceptance scenario.

---

## 4. Seal the specification into Git (`emery apply`)

Once you are satisfied with the staged candidate, seal it into the target repository with [`emery apply`](../reference/cli/apply.md):

```bash
"$emery" apply
```

```text
sealed revision <revision-id> on emery/greeting at <commit-sha>
  repository ./.emery/vcs/repos/greeting
```

What just happened:

1. Emery created the repository `.emery/vcs/repos/greeting` and committed `spec/spec.json`, `spec/design.json`, and `spec/plan.json` as its root commit.
2. Emery pointed the target's **result branch**, `emery/greeting`, at that commit. The branch is named for the target, not the revision, and is the one thing that says what is current.
3. Emery cleared the local staging area in `.emery/storage/`.

Now bare `emery show` reads directly from the tip of the result branch:

```bash
"$emery" show spec
"$emery" show schedule
git -C .emery/vcs/repos/greeting show --stat emery/greeting
```

---

## 5. Build the plan (`emery build`)

Now run [`emery build`](../reference/cli/build.md) to execute the sealed build plan through `example:target@0.1.0`:

```bash
"$emery" -v build
```

```text
built revision <revision-id>
  plan: 1 part in 1 wave; budget 2 (adapter): 1 slice in 1 wave, widest 1
  base <base-sha>
  initialised <init-sha>, 1 file
  wave 1: 1 slice verified at <head-sha>
    SLICE-001 greeting: covered 1/1, written 2 files, merged <head-sha>
  result branch emery/greeting at <head-sha>
```

During the build:

1. **Initialization (`Task::Init`):** The target adapter scaffolded `build/README.md` in an integration worktree (`.emery/vcs/integration`), and Emery committed it as `Initialise`.
2. **Slice build (`Task::Build`):** Emery created an isolated temporary Git worktree at `.emery/vcs/worktrees/SLICE-001`, where the adapter built `build/greeting/index.md` and `build/greeting/REQ-001.md` and merged them into the integration worktree.
3. **Verification (`Task::Verify`):** The adapter verified the integrated tree and advanced the result branch `emery/greeting` to the verified commit.

If you run `"$emery" build` a second time right away, Emery sees that `SLICE-001` is already merged on `emery/greeting` and finishes immediately without repeating any work.

---

## 6. Take the verified build

`emery build` commits onto `emery/greeting` without touching any working tree, so you inspect the commits first and then take them where you want them:

```bash
repo=.emery/vcs/repos/greeting

# Inspect the commits created by apply and build
git -C "$repo" log --oneline --first-parent emery/greeting
git -C "$repo" show --stat emery/greeting

# Take spec/ and build/ into a checkout of your own
git clone --quiet --branch emery/greeting "$repo" greeting
ls greeting/spec/ greeting/build/greeting/
```

Leave `.emery/vcs/repos/greeting` in place: it holds the result branch, and deleting it discards the revision and the build. Deleting `.emery/storage/` changes nothing about what is current.

---

## Next steps

- **Keep this scratch project open** and continue directly to the next tutorial: [Evolving a specification with `emery amend`](amending-a-spec.md).
- Read [Revision lifecycle](../explanation/revision-lifecycle.md) to learn how `.emery/storage/` and the result branch interact.
- Explore [Configure local, inline, and remote Git sources](../how-to/configure-sources.md) to connect real TypeScript, Python, or Markdown sources.
