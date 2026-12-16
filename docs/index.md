# Emery

Emery is a specification synthesis and build engine for software teams. This book explains how to propose a specification and design from your sources, review each proposal, change it one record at a time, and build through WebAssembly (Wasm) adapters.

## Contents

- [Why Emery](#why-emery)
- [How Emery works](#how-emery-works)
- [Quickstart](#quickstart)
- [Navigating this documentation](#navigating-this-documentation)
- [Historical archive (v1)](#historical-archive-v1)

## Why Emery

A general-purpose coding agent can inspect a repository, summarise its behaviour, and write application code on its own, as an agent with a shell can scan a target for vulnerabilities. Left undirected, it samples files, fills its context with what it reads, drifts between sessions, and grades its own work.

Like [ARTEX](https://github.com/BaaRai/ARTEX) in security testing, Emery puts code around the language model on both sides of delivery, so that each model turn is small and what it answers is checked:

- **Analysis (`emery specify`).** A [source adapter](glossary.md#source-adapter-and-target-adapter) surveys the source and cuts it into [seams](glossary.md#seam) before any claim is extracted. Each seam limits what one turn may read, which requirement stems it may emit, and which lines its claims may cite. A [trigger](glossary.md#trigger) is read from the code that registers it, never asked of the model. Claims are reconciled by record and authority rank into a [pair](glossary.md#pair), and a conflict at the top rank stages nothing.
- **Builds (`emery build`).** A [target adapter](glossary.md#source-adapter-and-target-adapter) receives the proposal as a typed [assignment](glossary.md#assignment): each record added, changed, retired, or kept. It can lay a skeleton in code before the model turn. Emery commits the result as a candidate, has a clean copy of that commit checked without changing it, and decides the [verdict](glossary.md#verdict) itself: every obligation needs a check that passed. Only that commit reaches the [result branch](glossary.md#result-branch). [Who decides the verdict](explanation/builds.md#who-decides-the-verdict) says what those checks do and do not show.

## How Emery works

Emery separates specification authoring from code generation:

1. **Specify (`emery specify`):** Runs source adapters over your inputs (such as natural-language intent, Markdown documentation, or existing TypeScript and Python code), groups related claims, matches them to the target's requirements and decisions by record, resolves disagreements by source authority rank, and stages a **proposal** of the target's next behavioural specification (`spec.json`) and design decisions (`design.json`). Records no source touches stay byte for byte.
2. **Review (`emery show amendment`):** Reads the proposal staged for the selected target.
3. **Read (`emery show spec`, `emery show design`):** Renders what is current for the target, read from `spec/` on its result branch `emery/<target>`.
4. **Build (`emery build`):** Builds the reviewed proposal through a target adapter and verifies a clean copy of the candidate commit. If the checks pass and the result branch still stands as proposed, Emery publishes that commit locally. The receipt names the result and gives you a `git diff` command to inspect it without switching branches.

## Quickstart

From a project with sources and a `[target]` in `emery.toml`:

```bash
# 1. Propose the target's spec.json and design.json from its sources
emery specify --config

# 2. Review the proposal
emery show amendment

# 3. Build, verify, and publish the result locally
emery build
```

Staging does not make the proposal current. A passing build publishes the verified commit to the local result branch without moving your checkout. To replace a proposal before building it, follow [Your first proposal](tutorials/quickstart.md).

## Navigating this documentation

- **[Glossary](glossary.md):** Plain-language definitions of Emery's core concepts, including the system specification, proposals, the result branch, new targets, stems, assignments, verdicts, and adapters.
- **Tutorials:** Step-by-step hands-on walkthroughs for new users:
  - **[Your first proposal](tutorials/quickstart.md):** Propose a specification from Markdown docs, review it, and change it with a second source.
- **How-To Guides:** Task-focused recipes for common workflows:
  - **[Configure local, inline, and remote Git sources](how-to/configure-sources.md):** Set up `path`, `description`, and `repository` sources and layer CLI flags with `--config`.
  - **[Set authority ranks and resolve source conflicts](how-to/resolve-conflicts.md):** Prioritize sources with `rank` and resolve conflicts between sources tied at the top rank.
  - **[Retire requirements and decisions](how-to/retire-requirements.md):** Withdraw obsolete requirements and decisions via `retire` claims or `scope = "whole"`.
  - **[Install, pin, and vendor Wasm adapters](how-to/manage-adapters.md):** Manage `~/.emery/adapters`, pin SHA-256 digests, and run offline.
  - **[Author a custom source or target adapter](how-to/author-an-adapter.md):** Build a custom Wasm adapter in Rust with `emery-sdk`.
- **Explanation:** Deep architectural guides covering how Emery works under the hood:
  - **[Specification lifecycle](explanation/revision-lifecycle.md):** How `.emery/storage` holds one proposal per target, the three target repository modes, what decides what is current through the result branch `emery/<target>`, what a target must hold before `emery specify` proposes for it, and how record IDs stay stable.
  - **[Synthesis, authority, and the technology boundary](explanation/synthesis-and-authority.md):** How source adapters extract claims, how authority ranks settle agreement and divergence and refuse a conflict, and how the `Lexicon` gate keeps specifications technology-neutral.
  - **[Building and verifying a proposal](explanation/builds.md):** How a staged proposal becomes an assignment, is built in a working copy at its base, and is verified read-only, with the verdict decided from the checks.
  - **[Security, sandboxing, and gates](explanation/security-and-sandbox.md):** W^X separation between `.` and `~/.emery/adapters`, kernel worker sandboxing, worker grants, and the `spec-rewritten` and `secret-detected` gates.
- **[Reference](reference/index.md):** Detailed lookup documentation for the shipped system:
  - **[Configuration (`emery.toml`)](reference/config.md):** Complete schema and CLI layering rules for `[[source]]` and `[target]`.
  - **[CLI Reference](reference/cli/index.md):** Flags, configuration tables, and behaviour for [`emery specify`](reference/cli/specify.md), [`emery build`](reference/cli/build.md), and [`emery show`](reference/cli/show.md).
  - **[CLI Output Shapes](reference/cli-output-shapes.md):** JSON output schemas, exit codes, and recovery error codes for every command.
  - **[Adapters](reference/adapters.md):** Package reference syntax (`namespace:name@version`), local adapter storage (`~/.emery/adapters`), and registry resolution.
  - **[Deployment Profiles](reference/deployment-profiles.md):** Runtime sandboxing, worker grants, storage mounts, and environment variables.
- **Repository guides:** For the mock example adapters and fixture config, see [`examples/README.md`](../examples/README.md). For contributor workflows and workspace invariants, see [`CONTRIBUTING.md`](../CONTRIBUTING.md) and [`AGENTS.md`](../AGENTS.md).

## Historical archive (v1)

The v1 delivery engine (`plan → refine → execute → finalize`) is archived at Git tag `v1`. Retrieve it with:

```bash
git worktree add ../emery-v1 v1
```
