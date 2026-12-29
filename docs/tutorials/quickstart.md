# Your first change

This step-by-step tutorial walks you through setting up a new Emery project, opening a change to a specification from Markdown documentation, reviewing it, refining it with a second source, and building the proposal you approved. It is for developers using Emery for the first time.

## Contents

- [Prerequisites](#prerequisites)
- [1. Prepare the mock adapters and scratch project](#1-prepare-the-mock-adapters-and-scratch-project)
- [2. Configure `emery.toml`](#2-configure-emerytoml)
- [3. Open and review a change](#3-open-and-review-a-change)
- [4. Refine the change](#4-refine-the-change)
- [5. Build, publish, and inspect the result](#5-build-publish-and-inspect-the-result)
- [What is next](#what-is-next)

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

Next, create a clean temporary directory for the tutorial project. It does not need a Git repository:

```bash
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

Create an `emery.toml` file in the root of your scratch project. This file tells Emery which source adapters to read from and which target a change is for:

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
- `[target]` names the target `greeting` and selects `example:target@0.1.0`. It names no `repository`, so the target is **new**: Emery keeps a repository of its own for it at `.emery/vcs/repos/greeting`, which does not exist yet.

The project directory itself needs no Git repository.

---

## 3. Open and review a change

Run [`emery change`](../reference/cli/change.md) to extract claims from `docs/` and open a change to the target's system specification (`spec.json`, `design.json` and `contracts.json`):

```bash
"$emery" -v change
```

```text
opened change 1 for target greeting
  authored at <first-commit>
  1 change: add REQ-NEW-1
  review it with `emery show change 1`
```

The first line gives the change its number. For a new target, `change` creates the target's repository at `.emery/vcs/repos/greeting` and makes a first commit, holding the three documents with no records, so `emery show spec` already reads an empty specification; the second line names that commit. The third line lists each record the change adds, changes, or retires. A new target starts empty, so everything is an addition, named by a placeholder until review numbers it. The change is not committed: it sits in the local change store (`.emery/storage/`). Where GitHub writes are enabled, [keeping a change in GitHub Issues](../how-to/review-on-github.md) can give it a different number, but does not change the proposal you review or what the build implements. The shipped `emery` only reads changes kept in GitHub, so this tutorial uses the local store. Use the review command it printed:

```bash
"$emery" show change 1
```

The review resolves the change against what is current. It opens with a `# Changes` section showing each added record in full, now numbered (`REQ-001`), followed by the complete proposed specification and design. Between them, `Unproven requirements, with no recorded example: REQ-001` says that no [recorded example](../explanation/builds.md#recorded-examples) fixes what the greeting must answer, so the build's checks of it rest on its own tests or a model's reading. Check that the proposed greeting matches `docs/greeting.md`: requesting `/greeting` should return `hello`. The last line is the command that builds exactly this proposal:

```text
Build exactly this proposal with `emery build --change 1 --proposal <proposal-id>`.
```

---

## 4. Refine the change

Add a farewell. Keep the new Markdown file outside the original `docs/` directory so the two sources stay separate:

```bash
mkdir -p changes/docs
cat > changes/docs/farewell.md <<'EOF'
GET /farewell returns the static string 'bye'.
EOF
```

Point a change file at the new source. The `path` is relative to `changes/farewell.toml`, so `docs/` here means `changes/docs/`. The change file inherits the project's `greeting` target, not its sources:

```bash
cat > changes/farewell.toml <<'EOF'
[[source]]
name = "farewell"
adapter = "example:source@0.1.0"
path = "docs/"
EOF

"$emery" -v change 1 farewell --config changes/farewell.toml
"$emery" show change 1 --config changes/farewell.toml
```

Naming change 1 and the `farewell` source refines the change: the run reads only that source, and the greeting the change already adds stands, so the change now adds both. Without the number, the run would open change 2 beside it instead. Either way, a change never disturbs another. A number with no source only reads the change: `"$emery" change 1` prints it as saved.

The refined change resolves to a new proposal, so the review prints a new build command. The proposal ID the first review printed no longer builds: a build checks that the change still resolves to the ID you approved.

In a real project, a one-sentence change needs no change file. Configure an intent source once in `emery.toml` (for example, `[[source]]` with `name = "intent"` and `adapter = "emery:intent@1.0.0"`), then name it with the text: `emery change -d intent="Add a farewell."`. Only that source runs, for the project's target. See [Configure sources](../how-to/configure-sources.md#pass-an-inline-text-description-description----description).

---

## 5. Build, publish, and inspect the result

Run the build command the latest review printed. A change file with no `[target]` builds the project's target, so the build selects the same target and change store. On a pass, the receipt names the local result branch at the verified commit and says change 1 is completed. Its `unproven: REQ-001, REQ-002` line names the requirements no recorded example proved; this tutorial records none, and the list blocks nothing. Run the `git -C … diff …` command printed in your receipt to inspect exactly what changed.

```bash
"$emery" build --change 1 --proposal <proposal-id> --config changes/farewell.toml
git -C .emery/vcs/repos/greeting log -1 --oneline refs/heads/emery/greeting
"$emery" show spec
```

The current specification now includes the greeting and the farewell. Your checkout did not move. Change 1 is completed: `"$emery" change 1` still reads it, with the proposal and commit that delivered it, but it never builds again. Running the same build command again reports `already published` and builds nothing. Open a new change for the next edit.

If a build publishes but stops before it completes the change, for example because the change store was unavailable, the error names the published commit and the change stays open. Run the same build command again, with the same proposal ID. Emery finds the commit on the result branch, completes the change, and reports `already published` without building, even after later changes have been delivered over it.

## What is next

- Read [Specification lifecycle](../explanation/revision-lifecycle.md) to learn how changes, their review, and the result branch interact.
- Read the [order-export acceptance journeys](../../design/order-export/README.md#run-the-acceptance-journeys) to see two changes open side by side, a delivery price change verified against every behaviour it affects, and a build retried after publication.
- Explore [Configure local, inline, and remote Git sources](../how-to/configure-sources.md) to connect real TypeScript, Python, or Markdown sources.
