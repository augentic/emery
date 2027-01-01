# Emery

[CI](https://github.com/augentic/emery/actions/workflows/ci.yaml)
[License: MIT OR Apache-2.0](#license)
[Docs](https://emery.augentic.io/)

Emery proposes specifications and design decisions from intent, documentation, and existing code, then builds and verifies the proposal through a target adapter.

## Contents

- [Quickstart](#quickstart)
- [CLI overview](#cli-overview)
- [Installation](#installation)
- [Documentation](#documentation)
- [Developing Emery](#developing-emery)
- [Historical archive (v1)](#historical-archive-v1)
- [License](#license)

## Quickstart

From a project with sources and a `[target]` in `emery.toml`:

```bash
# 1. Open a numbered change to the target's specification from its sources
emery change --config

# 2. Review it; the last line is the build command for its proposal
emery show change 1

# 3. Build exactly that proposal, publishing the result to the local branch emery/<target>
emery build --change 1 --proposal <the ID the review printed>
```

The review is the approval: a build names the proposal ID the review printed, and is refused if the change or the target moved since. Once the target holds a specification, a one-sentence change names a configured `intent` source with its text, and no other source runs:

```bash
emery change -d intent="Retire CSV order export. Keep JSON export and its authorization."
```

A change is not committed, and each has its own number, so changes for one target stand side by side. For a new target, `change` first commits an empty specification and design to the repository Emery keeps for it. To refine a change, run `emery change <number>` followed by the sources that carry the new inputs, then review it again. The [tutorial](docs/tutorials/quickstart.md) shows how to add a Markdown farewell to a change and publish it. `emery show spec` reads the committed specification; it shows the farewell after `emery build` publishes it.

## CLI overview

| Command | Purpose |
| --- | --- |
| `emery change [<number>] <source>...` | Opens a numbered change to a target's system specification (`spec.json`, `design.json` and `contracts.json`) from its sources, or refines an open one: requirements, decisions and contracts matched by record and ranked by authority, only what the sources support changed. `--example <file>` adds recorded examples to an open change with no model turn. `--milestone` carries a change the `[plan]` table divides forward past each delivered milestone, then opens its next milestone as a change of its own. `--list`, a bare number, and `--abandon` list, read, and abandon changes. The target comes from the file read or the project's `emery.toml`; a source is an adapter reference or a configured `[[source]]` named; a new target omits `[target] repository`. |
| `emery build [<adapter>] --change <number> --proposal <id>` | Builds exactly the proposal a review of the change approved, in a working copy cut at its base, and verifies a clean copy of the candidate commit. On a pass, it publishes that commit to the local result branch if the branch still stands where the change was resolved, then completes the change. The checkout does not move and nothing is pushed. |
| `emery show <spec\|design\|change>` | Renders what is current for the target, or a saved change resolved against what is current into one proposal (`change <number>`), as Markdown or JSON (`--format json`). |
| `emery completions <shell>` | Prints shell auto-completion scripts for `bash`, `elvish`, `fish`, `powershell`, or `zsh`. |

In any agent that loads [Agent Plugins](https://agent-plugins.org), such as Cursor, Claude Code, or Codex, the [`plugins/emery`](plugins/emery/README.md) plugin wraps the core workflow:

- `/emery:change` runs `emery change` and offers its review command.
- `/emery:build` runs `emery build` for an approved proposal and reports what it built and the checks that verified it.

## Installation

Install the `emery` binary from source using Cargo:

```bash
cargo install --git https://github.com/augentic/emery --locked
emery --version
```

## Documentation

- **Documentation site:** [emery.augentic.io](https://emery.augentic.io/) · [in-tree book root](docs/index.md)
- **Core concepts:** [Glossary](docs/glossary.md)
- **CLI & runtime reference:** [CLI Reference](docs/reference/cli/index.md) · [CLI Output Shapes](docs/reference/cli-output-shapes.md) · [Adapters](docs/reference/adapters.md) · [Deployment Profiles](docs/reference/deployment-profiles.md)
- **Example adapters:** [examples/README.md](examples/README.md)
- **First-party adapters:** [augentic/emery-adapters](https://github.com/augentic/emery-adapters)

## Developing Emery

The repository root is a Rust workspace producing the `emery` binary. The root `Makefile` forwards every task to [mise](mise.toml), which runs the shared Augentic Rust tasks. Install `mise` before running local checks:

```bash
make test    # integration suites via cargo nextest (root scenarios boot the engine guest through omnia_test::host)
make ci      # full CI gate: fmt-check, lint (host + wasm32-wasip3), tests, doctests, docs, vet, deny
make check   # local advisories: audit, fmt (rewrites), lint, outdated, deps
```

To build `emery` against a local model backend through [omnia-genai](https://github.com/augentic/omnia-backends/tree/main/crates/genai) instead of Cursor (`GENAI_MODEL` and `GENAI_ENDPOINT`; see [src/main.rs](src/main.rs)), compile with `--features genai` into a separate target directory and copy the binary as `emery-dev`. It connects `omnia-genai` by default, and Cursor under `EMERY_MODEL=cursor`:

```bash
cargo build --release --features genai --target-dir target/genai
cp target/genai/release/emery ~/.cargo/bin/emery-dev
```

To preview the working-tree plugin skills against a locally installed `emery` binary, load the plugin directory in your agent:

```bash
cursor-agent --plugin-dir plugins/emery
# or: claude --plugin-dir plugins/emery
```

For contributor guidelines, architecture invariants, and repository governance, see [AGENTS.md](AGENTS.md), [CONTRIBUTING.md](CONTRIBUTING.md), [GOVERNANCE.md](GOVERNANCE.md), and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## Historical archive (v1)

The v1 delivery workflow (`survey`/`extract` and `plan → refine → execute → finalize`) is archived at Git tag `v1`. To check out the `v1` tree alongside this repository:

```bash
git worktree add ../emery-v1 v1
```

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option.
