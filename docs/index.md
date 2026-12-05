# Emery

Emery is a specification synthesis and build engine for software teams. This book explains how to propose a specification and design from your sources, review each proposal, change it one record at a time, and build through WebAssembly (Wasm) adapters.

## Contents

- [How Emery works](#how-emery-works)
- [Quickstart in 5 commands](#quickstart-in-5-commands)
- [Navigating this documentation](#navigating-this-documentation)
- [Historical archive (v1)](#historical-archive-v1)

## How Emery works

Emery separates specification authoring from code generation:

1. **Specify (`emery specify`):** Runs source adapters over your inputs (such as natural-language intent, Markdown documentation, or existing TypeScript and Python code), groups related claims, matches them to the target's requirements and decisions by record, resolves disagreements by source authority rank, and stages a **proposal** of the target's next behavioural specification (`spec.json`) and design decisions (`design.json`). Records no source touches stay byte for byte.
2. **Review (`emery show amendment`):** Renders the proposal staged for the target, with the source claims behind each record it touches.
3. **Read (`emery show spec`, `emery show design`):** Renders what is current for the target, read from `spec/` on its result branch `emery/<target>`.
4. **Build (`emery build`):** Executes a grammar 10 revision's build plan in dependency waves using a target adapter. Each slice builds in an isolated temporary Git worktree, merges into an integration worktree, and passes workspace-wide verification before advancing the result branch. Building a reviewed proposal is the next step of [RFC 0001](../design/0001-amendment-first-builds.md).

## Quickstart in 5 commands

```bash
# 1. Propose the target's spec.json and design.json from its sources
emery specify --config

# 2. Review the proposal
emery show amendment

# 3. Propose a change from a change file, which inherits the project's target
emery specify --config changes/cancel-order.toml

# 4. Read what is current for the target
emery show spec

# 5. Build a grammar 10 revision's plan wave by wave through the target adapter
emery build
```

## Navigating this documentation

- **[Glossary](glossary.md):** Plain-language definitions of Emery's core concepts, including pairs, revisions, proposals, the result branch, new targets, stems, floors, triggers, slices, waves, and adapters.
- **Tutorials:** Step-by-step hands-on walkthroughs for new users:
  - **[Your first proposal](tutorials/quickstart.md):** Propose a specification from Markdown docs, review it, and change it with a second source.
- **How-To Guides:** Task-focused recipes for common workflows:
  - **[Configure local, inline, and remote Git sources](how-to/configure-sources.md):** Set up `path`, `description`, and `repository` sources and layer CLI flags with `--config`.
  - **[Set authority ranks and resolve source conflicts](how-to/resolve-conflicts.md):** Prioritize sources with `rank` and resolve conflicts between sources tied at the top rank.
  - **[Retire requirements and decisions](how-to/retire-requirements.md):** Withdraw obsolete requirements and decisions via `retire` claims or `scope = "whole"`.
  - **[Install, pin, and vendor Wasm adapters](how-to/manage-adapters.md):** Manage `~/.emery/adapters`, pin SHA-256 digests, and run offline.
  - **[Author a custom source or target adapter](how-to/author-an-adapter.md):** Build a custom Wasm adapter in Rust with `emery-sdk`.
- **Explanation:** Deep architectural guides covering how Emery works under the hood:
  - **[Revision lifecycle](explanation/revision-lifecycle.md):** How `.emery/storage` holds one proposal per target, the three target repository modes, what decides what is current through the result branch `emery/<target>`, what a target must hold before `emery specify` proposes for it, and how record IDs stay stable.
  - **[Synthesis, authority, and the technology boundary](explanation/synthesis-and-authority.md):** How source adapters extract claims, how authority ranks settle agreement and divergence and refuse a conflict, and how the `Lexicon` gate keeps specifications technology-neutral.
  - **[Wave-based builds and verification](explanation/wave-builds.md):** How requirements are sliced by stem and trigger floor, built in parallel Git worktrees, merged, verified, and resumed.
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
