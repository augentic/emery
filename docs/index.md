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

- **Analysis (`emery change`).** A [source adapter](glossary.md#source-adapter-and-target-adapter) surveys the source and cuts it into [seams](glossary.md#seam) before any claim is extracted. Each seam limits what one turn may read, which requirement stems it may emit, and which lines its claims may cite. A route or message the code serves is read, as an [`endpoint` claim](explanation/synthesis-and-authority.md#typed-claim-kinds), from the code that registers it, never asked of the model. Claims are reconciled by record and authority rank into a [system specification](glossary.md#system-specification), and a conflict at the top rank saves nothing.
- **Builds (`emery build`).** A [target adapter](glossary.md#source-adapter-and-target-adapter) receives the approved proposal as a typed [assignment](glossary.md#assignment): each record added, changed, retired, or kept. It can lay a skeleton in code before the model turn. Emery commits the result as a candidate, has a clean copy of that commit checked without changing it, and decides the [verdict](glossary.md#verdict) itself: every obligation needs a check that passed. Only that commit reaches the [result branch](glossary.md#result-branch). [Who decides the verdict](explanation/builds.md#who-decides-the-verdict) says what those checks do and do not show.

## How Emery works

Emery separates specification authoring from code generation:

1. **Change (`emery change`):** Runs source adapters over your inputs (such as natural-language intent, Markdown documentation, or existing TypeScript and Python code), groups related claims, matches them to the target's requirements, decisions, and contracts by record, resolves disagreements by source authority rank, and saves a numbered **change request** holding only the records it edits. Records no source touches stay byte for byte. Each change has its own number, so changes for one target stand side by side.
2. **Review (`emery show change <number>`):** Resolves the change against what is current into one complete **proposal**, shows each record it adds, changes, or retires, and prints the build command for that proposal's ID. That command is the approval. A change too large to build at once ends instead with the command that opens its next milestone as a change of its own.
3. **Read (`emery show spec`, `emery show design`):** Renders what is current for the target, read from `spec/` on its result branch `emery/<target>`.
4. **Build (`emery build --change <number> --proposal <id>`):** Builds exactly the approved proposal through a target adapter and verifies a clean copy of the candidate commit. If the checks pass and the result branch still stands where the change was resolved, Emery publishes that commit locally and completes the change. The receipt names the result and gives you a `git diff` command to inspect it without switching branches.

## Quickstart

From a project with sources and a `[target]` in `emery.toml`:

```bash
# 1. Open a change to the target's specification from its sources
emery change --config

# 2. Review it; the last line is the build command for its proposal
emery show change 1

# 3. Build that proposal, verify it, and publish the result locally
emery build --change 1 --proposal <the ID the review printed>
```

Saving a change does not make it current. A passing build publishes the verified commit to the local result branch without moving your checkout. To refine a change before building it, follow [Your first change](tutorials/quickstart.md).

## Navigating this documentation

- **[Glossary](glossary.md):** Plain-language definitions of Emery's core concepts, including the system specification, change requests, proposals, the result branch, new targets, stems, assignments, verdicts, and adapters.
- **Tutorials:** Step-by-step hands-on walkthroughs for new users:
  - **[Your first change](tutorials/quickstart.md):** Open a change from Markdown docs, review it, refine it with a second source, and build the proposal you approved.
- **How-To Guides:** Task-focused recipes for common workflows:
  - **[Configure local, inline, and remote Git sources](how-to/configure-sources.md):** Set up `path`, `description`, and `repository` sources and layer CLI flags with `--config`.
  - **[Set authority ranks and resolve source conflicts](how-to/resolve-conflicts.md):** Prioritize sources with `rank` and resolve conflicts between sources tied at the top rank.
  - **[Retire requirements and decisions](how-to/retire-requirements.md):** Withdraw obsolete requirements and decisions via `retire` claims or `scope = "whole"`.
  - **[Add recorded examples to a change](how-to/add-recorded-examples.md):** Turn a captured request into a recorded example and add it to an open change with no model turn.
  - **[Deliver a large change in milestones](how-to/deliver-in-milestones.md):** Open each milestone of a change the `[plan]` table divides, build it, and carry the larger change forward until it is its own last milestone.
  - **[Install, pin, and vendor Wasm adapters](how-to/manage-adapters.md):** Manage `~/.emery/adapters`, pin SHA-256 digests, and run offline.
  - **[Author a custom source or target adapter](how-to/author-an-adapter.md):** Build a custom Wasm adapter in Rust with `emery-sdk`.
  - **[Keep change requests in GitHub Issues](how-to/review-on-github.md):** Select the GitHub change store, confirm where it writes, and recover when an edit competes or a reply is lost.
- **Explanation:** Deep architectural guides covering how Emery works under the hood:
  - **[Specification lifecycle](explanation/revision-lifecycle.md):** How numbered changes are saved, reviewed, and approved, the three target repository modes, what decides what is current through the result branch `emery/<target>`, what a target must hold before `emery change` authors a change for it, and how record IDs stay stable.
  - **[Synthesis, authority, and the technology boundary](explanation/synthesis-and-authority.md):** How source adapters extract claims, how authority ranks settle agreement and divergence and refuse a conflict, and how the `Lexicon` gate keeps specifications technology-neutral.
  - **[Building and verifying a proposal](explanation/builds.md):** How an approved proposal becomes an assignment, is built in a working copy at its base, and is verified read-only, with the verdict decided from the checks.
  - **[Security, sandboxing, and gates](explanation/security-and-sandbox.md):** W^X separation between `.` and `~/.emery/adapters`, kernel worker sandboxing, worker grants, and the `spec-rewritten` and `secret-detected` gates.
- **[Reference](reference/index.md):** Detailed lookup documentation for the shipped system:
  - **[Configuration (`emery.toml`)](reference/config.md):** Complete schema and CLI layering rules for `[[source]]`, `[target]`, and `[change]`.
  - **[CLI Reference](reference/cli/index.md):** Flags, configuration tables, and behaviour for [`emery change`](reference/cli/change.md), [`emery build`](reference/cli/build.md), and [`emery show`](reference/cli/show.md).
  - **[CLI Output Shapes](reference/cli-output-shapes.md):** JSON output schemas, exit codes, and recovery error codes for every command.
  - **[Adapters](reference/adapters.md):** Package reference syntax (`namespace:name@version`), local adapter storage (`~/.emery/adapters`), and registry resolution.
  - **[Deployment Profiles](reference/deployment-profiles.md):** Runtime sandboxing, worker grants, storage mounts, and environment variables.
- **Repository guides:** For the mock example adapters and fixture config, see [`examples/README.md`](../examples/README.md). For contributor workflows and workspace invariants, see [`CONTRIBUTING.md`](../CONTRIBUTING.md) and [`AGENTS.md`](../AGENTS.md).

## Historical archive (v1)

The v1 delivery engine (`plan → refine → execute → finalize`) is archived at Git tag `v1`. Retrieve it with:

```bash
git worktree add ../emery-v1 v1
```
