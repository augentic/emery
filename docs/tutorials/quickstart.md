# Your first proposal

This step-by-step tutorial walks you through setting up a new Emery project, proposing a specification and design from Markdown documentation, reviewing the proposal, and changing it with a second source. It is for developers using Emery for the first time.

## Contents

- [Prerequisites](#prerequisites)
- [1. Prepare the mock adapters and scratch project](#1-prepare-the-mock-adapters-and-scratch-project)
- [2. Configure `emery.toml`](#2-configure-emerytoml)
- [3. Propose and review](#3-propose-and-review)
- [4. Change the proposal](#4-change-the-proposal)
- [5. Publish and inspect the result](#5-publish-and-inspect-the-result)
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

Create an `emery.toml` file in the root of your scratch project. This file tells Emery which source adapters to read from and which target the proposal is for:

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

## 3. Propose and review

Run [`emery specify`](../reference/cli/specify.md) to extract claims from `docs/` and propose the target's system specification (`spec.json`, `design.json` and `contracts.json`):

```bash
"$emery" -v specify
```

```text
proposal <proposal-id> staged for target greeting
  base <first-commit> (emery/greeting not created yet)
  1 change: add REQ-001
  ready to build with `emery build`; review it with `emery show amendment`
```

The second line names the commit the proposal was drafted over. For a new target, `specify` creates the target's repository at `.emery/vcs/repos/greeting` and makes that first commit, holding the three documents with no records, so `emery show spec` already reads an empty specification. The third line lists each requirement or decision the proposal adds, changes, or retires, and the last names the two commands that follow. A new target starts empty, so everything is an addition. The proposal itself is not committed: it sits in the local staging area (`.emery/storage/`), in the one slot the target `greeting` has. Use the review command printed by `specify`:

```bash
"$emery" show amendment
```

The review opens with a `# Changes` section showing each added record in full, followed by the complete proposed specification and design. Check that the proposed greeting matches `docs/greeting.md`: requesting `/greeting` should return `hello`.

---

## 4. Change the proposal

Replace the greeting with a farewell. Keep the new Markdown file outside the original `docs/` directory so the two sources stay separate:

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

"$emery" -v specify --config changes/farewell.toml
"$emery" show amendment --config changes/farewell.toml
```

The new proposal replaces the first. Each target has one slot; after the target and arguments pass validation, `specify` claims that slot, so the first proposal is no longer eligible, before reading sources. It starts from the **committed** specification, not the previous proposal. Since `greeting` is still new, this proposal contains the farewell alone. To propose both behaviours, supply both sources in the same run.

`specify` printed `ready to build with emery build --config changes/farewell.toml`. A change file with no `[target]` builds the project's target, so the bare `emery build` below builds the same proposal.

In a real project, a one-sentence change needs no change file. Configure an intent source once in `emery.toml` (for example, `[[source]]` with `name = "intent"` and `adapter = "emery:intent@1.0.0"`), then name it with the text: `emery specify -d intent="Replace the greeting with a farewell."`, then `emery build`. Only that source runs, for the project's target. See [Configure sources](../how-to/configure-sources.md#pass-an-inline-text-description-description----description).

---

## 5. Publish and inspect the result

Build the reviewed farewell. On a pass, the receipt names the candidate and the local result branch at that same commit. Run the `git -C … diff …` command printed in your receipt to inspect exactly what changed.

```bash
"$emery" build
git -C .emery/vcs/repos/greeting log -1 --oneline refs/heads/emery/greeting
"$emery" show spec
```

The current specification now includes the farewell. Your checkout did not move. If you run `"$emery" build` again before staging a new proposal, it reports the already-published result without building or verifying again.

## What is next

- Read [Specification lifecycle](../explanation/revision-lifecycle.md) to learn how `.emery/storage/` and the result branch interact.
- Explore [Configure local, inline, and remote Git sources](../how-to/configure-sources.md) to connect real TypeScript, Python, or Markdown sources.
