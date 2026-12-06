# Emery

[CI](https://github.com/augentic/emery/actions/workflows/ci.yaml)
[License: MIT OR Apache-2.0](#license)
[Docs](https://emery.augentic.io/)

Emery proposes specifications and design decisions from intent, documentation, and existing code. Its build command works separately on targets with a committed grammar 10 plan.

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
# 1. Propose the target's spec.json and design.json from its sources
emery specify --config

# 2. Review the proposal
emery show amendment
```

Nothing is committed. To replace the proposal, run `emery specify` with the new inputs and use the review command it prints. The [tutorial](docs/tutorials/quickstart.md) shows a change file that inherits the project target without replaying its sources. `emery show spec` reads the committed specification, not this proposal; `emery build` does not consume it.

## CLI overview

| Command | Purpose |
| --- | --- |
| `emery specify <adapter>...` | Proposes a target's next `spec.json` and `design.json` from its sources: requirements and decisions matched by record and ranked by authority, only what the sources support changed, both documents staged for the target. The target comes from the file read or the project's `emery.toml`; a new target omits `[target] repository`. |
| `emery build [<adapter>]` | Cuts a grammar 10 revision's plan parts into budget-sized slices (`--budget`), builds them in dependency waves inside isolated Git worktrees, verifies each integrated wave, and advances the result branch `emery/<target>`. |
| `emery show <spec\|design\|plan\|schedule\|amendment>` | Renders what is current for the target, the build schedule (`schedule`), or the proposal staged for it (`amendment`) as Markdown or JSON (`--format json`). |
| `emery completions <shell>` | Prints shell auto-completion scripts for `bash`, `elvish`, `fish`, `powershell`, or `zsh`. |

In Cursor, the [`plugins/emery`](plugins/emery/README.md) plugin wraps the core workflow:

- `/emery:specify` runs `emery specify` and offers its review command.
- `/emery:build` runs `emery build` and reports the result branch `emery/<target>` it moved.

In Delta, the optional [`emery-delta` companion](docs/how-to/review-in-delta.md) records a staged amendment in an existing thread. It runs the local `emery show amendment`; it does not route prompts or start builds.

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

To build `emery` against a local model backend through [omnia-genai](https://github.com/augentic/omnia-backends/tree/main/crates/genai) instead of Cursor (`GENAI_MODEL` and `GENAI_ENDPOINT`; see [src/main.rs](src/main.rs)), compile with `--features genai` into a separate target directory and copy the binary as `emery-dev`:

```bash
cargo build --release --features genai --target-dir target/genai
cp target/genai/release/emery ~/.cargo/bin/emery-dev
```

To preview the working-tree Cursor plugin skills against a locally installed `emery` binary:

```bash
cursor-agent --plugin-dir plugins/emery
```

For contributor guidelines, architecture invariants, and repository governance, see [AGENTS.md](AGENTS.md), [CONTRIBUTING.md](CONTRIBUTING.md), [GOVERNANCE.md](GOVERNANCE.md), and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## Historical archive (v1)

The v1 delivery workflow (`survey`/`extract` and `plan → refine → execute → finalize`) is archived at Git tag `v1`. To check out the `v1` tree alongside this repository:

```bash
git worktree add ../emery-v1 v1
```

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option.
