# Your first proposal

This step-by-step tutorial walks you through setting up a new Emery project, proposing a specification and design from Markdown documentation, reviewing the proposal, and changing it with a second source. It is for developers using Emery for the first time.

## Contents

- [Prerequisites](#prerequisites)
- [1. Prepare the mock adapters and scratch project](#1-prepare-the-mock-adapters-and-scratch-project)
- [2. Configure `emery.toml`](#2-configure-emerytoml)
- [3. Propose and review](#3-propose-and-review)
- [4. Change the proposal](#4-change-the-proposal)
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

Run [`emery specify`](../reference/cli/specify.md) to extract claims from `docs/` and propose the target's `spec.json` and `design.json`:

```bash
"$emery" -v specify
```

```text
proposal <proposal-id> staged for target greeting
  base: none, a new target
  `emery show amendment` reviews it
```

Nothing is committed and no repository is created. The proposal sits in the local staging area (`.emery/storage/`), in the one slot the target `greeting` has. Review both documents with [`emery show amendment`](../reference/cli/show.md):

```bash
"$emery" show amendment
"$emery" --format json show amendment
```

You will see `REQ-001` (`greeting.behaviour`) with its statement and its acceptance scenario, and a design with no decisions, since the documentation states none. The JSON adds `citations`: the source claim behind each record.

---

## 4. Change the proposal

A change is a run with more sources. Put the change in a file of its own; it names no target, so it inherits the project's `greeting` and none of the project's sources:

```bash
mkdir -p changes
cat > changes/farewell.toml <<'EOF'
[[source]]
name = "intent"
adapter = "example:source@0.1.0"
description = "GET /farewell returns the static string 'bye'."
EOF

"$emery" -v specify --config changes/farewell.toml
"$emery" show amendment --config changes/farewell.toml
```

The new proposal replaces the first: each target holds one, and a run clears the target's earlier proposal before it reads any source, whatever its outcome. A proposal changes what the target holds, not an earlier proposal, so while `greeting` is still new this one holds the farewell alone. Once a target holds a specification, a run like this keeps every requirement no claim touches byte for byte, keeps the ID of every requirement it changes, and gives anything new an ID the target never held. If the sources disagree with no winner, the run names each disagreement and stages nothing (`proposal-unresolved`).

---

## What is next

- A proposal is not built yet: [`emery build`](../reference/cli/build.md) builds a target's grammar 10 revision, and building a reviewed proposal is the next step of [RFC 0001](https://github.com/augentic/emery/blob/main/design/0001-amendment-first-builds.md).
- Read [Revision lifecycle](../explanation/revision-lifecycle.md) to learn how `.emery/storage/` and the result branch interact.
- Explore [Configure local, inline, and remote Git sources](../how-to/configure-sources.md) to connect real TypeScript, Python, or Markdown sources.
