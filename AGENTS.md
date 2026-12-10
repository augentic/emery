# Emery — Agent Instructions

A Rust workspace producing the `emery` binary:

- `emery specify <adapter>...` proposes a target's next grammar 11 pair (`spec.json` and `design.json`, RFC 0001) from source adapters: claims are matched to the current pair's requirements and decisions by record ID under authority rank, only what the sources support changes, and both documents are staged whole for that target. Every run resolves a target, from the file it read or the project's `emery.toml`; a new target is an absent or empty Emery-managed repository (omit `[target] repository`).
- `emery build [<adapter>]` builds the proposal staged for the target through one target adapter, commits what it left with the proposed pair as a private candidate, then verifies a clean copy of that commit without changing it. The adapter is assigned the proposal's change list (each record added, changed, or retired, the old record beside each change and retirement), the records a first build still judges (`keep`), and the proposed pair as reference. The build runs in a working copy cut at the proposal's base, or a throwaway repository for a new target; the engine decides the verdict from one result per check. Nothing publishes the candidate or moves a target branch yet (#424).
- `emery show <spec|design|plan|amendment>` prints a Markdown projection of what is current for the target, or the proposal staged for the target.
- `emery completions <shell>` generates shell completions.

`plugins/emery/` is the Cursor plugin wrapping `specify` and `build` as skills. First-party adapters live in [`augentic/emery-adapters`](https://github.com/augentic/emery-adapters). The v1 implementation is archived at tag `v1`.

## Git

Never `git commit`, `git push`, open or close a pull request, or delete a branch — in this repository or in any sibling checkout — unless the maintainer lifts this for the session, explicitly and for named work. Leave every change uncommitted in the working tree; the maintainer reviews and commits. No plan or to-do list carries a commit, push, or PR step, and an instruction to complete every step does not override this.

## Issues

Use [`/draft`](.agents/skills/draft/SKILL.md) and the [Emery glossary](https://github.com/augentic/emery/blob/main/docs/glossary.md). Name any shared conflict files the change touches in Scope: `wit/emery.wit`, `Cargo.lock` and `RELEASES.md`.

- Plan breaking, cross-repository, security and multi-area changes with the maintainer, whether labelled or not. No label is required to request a local plan.
- Follow the [Augentic security policy](https://github.com/augentic/.github/blob/main/SECURITY.md). Report suspected vulnerabilities privately; do not put advisory details in an issue.
- If evidence changes the agreed fix or an acceptance criterion, stop and ask the maintainer. If the decision must wait, record the blocker on the issue (in the private advisory for an embargoed finding). For incidental drift that changes neither, note it in the handoff and continue.

## Vocabulary

- **source adapter** — a WebAssembly component exporting the WIT `source-adapter` world (`metadata` + `extract`): a `SourceInput` in, an `Evidence` document of typed claims out. See [wit/emery.wit](wit/emery.wit).
- **target adapter** — a component exporting the `target-adapter` world (`metadata` + `run`): given the tree and a task (`init`, `build(assignment)`, or `verify(assignment)`), it answers the outcome of that kind (`initialised`, `built(report)`, or `verified(verdict)`). A verification may not change the tree it judges.
- **engine** — this product: the engine guest and the crates behind it.
- **host interface** — what the engine guest or an adapter guest reaches through `omnia_sdk` on the host: `keyvalue`, `blobstore`, `vcs`, `plugins`, and `model` for turns. The engine's own working-copy reads and writes go through `emery_engine::files` beneath a lend with no symbolic link.
- **contract** — a typed agreement: WIT, CLI grammar, JSON envelope.
- **plugin** — the adapter noun in omnia's loader vocabulary. Not the Cursor plugin under `plugins/emery/`.
- **pair** — a target's grammar 11 specification: `spec.json` (requirements, `REQ-NNN`) and `design.json` (decisions, `ADR-NNN`) under `spec/`.
- **proposal** — the pair `specify` stages for one target in the engine's storage (`staged.<target>`), both documents whole, bound to the base commit and result branch it read. A run claims the target's slot before extraction under the target's next run number (`staged-run.<target>`), and finishes only by a conditional write over its own claim, so only the latest run to claim the target can stage, and a run that fails, stops, finds nothing to change, or is overtaken by a later one leaves nothing ready; `show amendment` reviews it and `build` builds it. Its change list (`pair/change.rs`: each record added, changed, or retired, by ID) is derived against the pair at its base commit, never stored, and an empty list stages nothing.
- **assignment** — what a build and its verification are held to (`emery_adapter::target::Assignment`): the proposal's change list as operations, the old record beside each change and retirement, the `keep` records a target's first build keeps standing (each kept requirement judged too), and the proposed pair whole as reference.
- **verdict** — one `Check` per check a verification ran or skipped, each naming the record (and scenario) it judges. It carries no pass of its own: `Verdict::unmet` decides it.
- **revision** — a grammar 10 bundle (`Spec`, `Design`, `Plan`), which `show` reads and no verb writes or builds.

When authoritative inputs are incomplete, preserve the gap as `[unknown]` rather than guessing.

## Map

| Path | Role |
| --- | --- |
| `crates/prose` | Embedded prompt corpora (`prose!`) and `check`, which holds a corpus to its tree and to the prompts code puts |
| `crates/adapter` | The `emery:adapter` WIT contract types for both axes (`source`, `target`): the claim, report, and verdict gates, the rule that decides a verdict (`Verdict::unmet`), the path rule `beneath`, the no-follow filesystem helpers, the `Route` / `Trigger` grammar, and the bound-data block a record ends with (`bound`, one reader and writer); on `wasm32`, free fns `source::{metadata, extract}` and `target::{metadata, run}` over the generated bindings (native stubs are `unreachable!`) |
| `crates/lexicon` | `Lexicon`, the technology names specification text is held against, and the `words` splitter |
| `crates/sdk` | The guest-only adapter SDK: provider- and lifetime-free `Context` and `target::Task` (`InitContext`, `BuildContext`, `VerifyContext`, each build and verify carrying the `Assignment`), `SourceAdapter` / `export_source!`, `TargetAdapter` / `export_target!` (owned `Metadata`, `Grant`, and `Scaffold`), the gated extraction and survey turns (`docs: &[Doc]`), the code survey model, the build turn with its `write_files` / `edit_files` tools, and the verify turn, which carries no write tool. It re-exports what an adapter needs, so an adapter depends on it and its parser alone. Nothing in production depends on it |
| `crates/engine` | Transport-neutral `specify` / `build` / `show` calling host interfaces directly; the grammar 11 `Pair` (`pair.rs`: a specification and a design of decisions, RFC 0001), which `specify` proposes (`specify/reconcile.rs` matches claims to records, `specify/decisions.rs` revises and withdraws decisions, `specify/spec.rs` drafts scenarios) and `show spec` and `show design` read; the typed grammar 10 `Revision` (`Spec`, `Design`, `Plan`) `show` reads, with its Markdown projections; what is current for a target (`current.rs`: its result branch, and the `Base` its commit holds); the build of a proposal and its read-only verification (`build.rs`), the roadmap review's pin and recheck of a staged proposal (`roadmap.rs`), its GitHub destination held to the operator's confirmation and the one gate through which the engine writes to GitHub (`roadmap/destination.rs`, over `github.rs`) and its saved work breakdown (`roadmap/breakdown.rs` drafts and checks it, `roadmap/refine.rs` refines it from the operator's feedback, `roadmap/saved.rs` keeps each revision and the lineage's head), its publication of a saved revision as new issues and in-place title and body updates of the issues that still stand as it last applied them (`roadmap/publish.rs`, journaled in `roadmap/projection.rs` before each write so a resumed run never creates an issue twice), its read-only trace of the issues a saved revision affects, with the operator's confirmation to carry an issue across a reused record ID (`roadmap/trace.rs`), the per-target proposal store (`store.rs`) over `keyvalue` and `blobstore` with the eligibility rule `build` and the review share, briefs (`brief.rs`), version control (`vcs.rs`) over `vcs::Workspace`, working-copy I/O (`files.rs`), and the secret gate (`secrets.rs`). No clap, toml, terminal text, or exit codes |
| `crates/cli` | The clap grammar (`--config`, `--repository`), the `emery.toml` carriers (`[[source]]`, `[target]`) and their layering with argv, the text renderers, and the hint table keyed by recovery code. `router()` registers every verb on `Handlers::command`; `run(argv)` drives omnia's command façade. `App` remains for `completions::<App>` beside the router |
| `crates/precompile` | `emery-precompile`, which `build.rs` runs under `--release` to precompile the engine guest for `wasm32-wasip3` |
| `crates/test-programs` | Guest drivers and scripted adapter components the root and SDK suites invoke through `omnia_test::host` |
| `src/` | `lib.rs` is the `wasm32-wasip3` engine guest (`command::export!(emery_cli::router)`; empty natively). `main.rs` is the one runtime binary (`omnia::runtime!`) and its compiled-in policy: the mount `.`, keyvalue `buckets` on the storage filesystem, the package store `~/.emery/adapters`, guest and `plugins.grants`, `env.inherit` for `EMERY_*` and model variables, the registry route `emery = "augentic.io"`, and the model backend (Cursor, or under the never-released `genai` feature the one `EMERY_MODEL` names, `omnia-genai` by default) |
| `build.rs` | Builds the `wasm32-wasip3` engine guest, the scripted adapters under `crates/test-programs`, and the two mocks under `examples/`. A check-only invocation (clippy, rust-analyzer, or `EMERY_SKIP_GUEST` set) builds nothing |
| `examples/` | The mock source and target adapters and the `emery.toml` the live journey runs |
| `tests/` | Root scenario suites over `tests/support/`'s `Provider` façade (`omnia_test::host::Deployment`, scripted adapters, `ScriptedModel`, `VcsScript`), `runtime.rs` under the real runtime, the opt-in RFC 0001 `journey.rs`, and fixtures under `tests/{build,runtime}/` |
| `wit/` | The WIT package |
| `docs/` | The Diataxis documentation book (mdBook, deployed to emery.augentic.io): `glossary.md`, `tutorials/`, `how-to/`, `explanation/`, and `reference/` with `reference/config.md`, one page per verb under `reference/cli/`, and `cli-output-shapes.md` for the JSON envelopes and recovery codes. `release.md` is the release runbook |
| `plugins/emery/` | The Cursor plugin: `skills/{specify,build}/SKILL.md` and `rules/emery.mdc`, which `tests/plugin.rs` holds to the clap surface. Its `plugin.json` version moves with the root `.cursor-plugin/marketplace.json`, a minor bump for a new skill and a patch bump when only skill wording changes |

Dependency direction, leaf to root: `prose`, `adapter`, `lexicon` → `sdk`; `prose`, `adapter`, `lexicon` → `engine` → `cli` → root. Never `engine → cli`; nothing in production depends on `sdk`.

## Invariants

- **Errors.** Failures are `omnia_sdk::Error`, built with `Error::bad_request` and siblings or the `bad_request!` family, with accessors `kind()`, `code()`, `description()`, `status()`, and `exit_code()`. Explicit recovery codes only for `specify-source-required`, `build-target-required`, `adapter-reference`, `unsupported-version`, `spec-not-generated`, `nothing-staged`, `proposal-unresolved`, `proposal-stale`, `proposal-superseded` (`ErrorKind::Conflict`, exit `5`), `retire-unmatched`, `checkout-ahead`, `checkout-diverged`, `target-unmanaged`, `spec-legacy`, `spec-incomplete`, `spec-malformed`, `spec-unsupported`, `spec-ambiguous`, `spec-mismatch`, `repository-required`, `base-not-sealed`, `revision-not-found`, `verify-failed`, `secret-detected`, `spec-rewritten`, `destination-unconfirmed`, `publish-uncertain`, `projection-missing` and `issue-conflict` (each `ErrorKind::Conflict`, exit `5`), and loader `conflict` (`ErrorKind::Conflict`, exit `5`). Each code's hint lives in `crates/cli`, and the codes a verb raises are documented in `docs/reference/cli-output-shapes.md`. `anyhow::Context` carries the unclassified tail to `server_error`. Production code never panics: a guest panic is a trap with no envelope. Exit codes are omnia's map (`bad_request` 1, `not_found` 2, `server_error` 3, `bad_gateway` 4, `conflict` 5; clap usage errors 64, with no envelope).
- **The model never authors a document.** Synthesis is typed `Question`s put as briefs (`brief.rs`) and verified against engine facts. The stored revision is the truth. Markdown is a `Display` projection, and nothing parses it back.
- **Code decides what code can.** A requirement's trigger (a route or a message) is derived by the survey at the registration and bound by the engine, never asked of the model. The `Trigger` variant is closed: a case is added only for a surface kind a recogniser reads at a registration and a target reads. Ids, stems, inter-part edges (`depends-on` derived from owned and used design types), and plan placement where a rule decides are code's too.
- **Specification is behaviour by role; the design holds the technology.** One `Lexicon` gates every turn that authors specification text, each hit a finding to correct rather than a refusal. Technology reaches a pair's design as decisions, from `decision` claims; a grammar 10 design also read `call` and `excerpt` claims from code.
- **Proposals keep what they don't touch.** A requirement or decision no claim touches stays byte for byte the base's. A claim is matched to a record by its ID, never to the first record sharing a subject; a withdrawal that could match two records is unresolved. The base ranks below every source of the run, including one at `u32::MAX`. New requirement and decision IDs are allocated per kind above the highest that kind held in `spec/` anywhere in the history reachable from the base commit, so a retired ID is never reused. Conflicts, ambiguous matches, and unevidenced scenarios refuse the whole run (`proposal-unresolved`) and stage nothing.
- **Bound data is the engine's.** `binding: true` on a requirement or decision makes its `backing` mandatory. Resolve rank first; compare winning facts by content, not by source label or model grouping. Of agreeing references, state the first the target base holds. Keep the data apart from the statement until the record is written, then append one versioned block (`emery_adapter::bound`, read and written there alone; `specify/facts.rs`, `pair/bound.rs`). A reference requires the identical file in the target base; check the clean candidate against the same digest before verification. A repository file the repository's attributes could convert at checkout is refused until the version-control capability reads committed bytes. Missing or conflicting data, and a malformed block, refuse the proposal (`proposal-unresolved`).
- **Revision shape.** A revision-shape change moves the grammar stamp (`revision::EMERY`), re-ids every revision, and changes the JSON fixtures under `tests/build/` and `tests/runtime/`. A projection change touches only the `.md` fixtures. A prompt change (`crates/engine/prose/`) touches none.
- **W^X.** What a run can write it never loads code from. The one mount is the invocation directory `.`, writable by the engine guest and by every adapter, since omnia 0.39 cannot grant it narrower (#483); an adapter is trusted as the package and digest the project names. The package store `~/.emery/adapters` is no mount. No guest holds a host path, a credential, or a git process. The runtime inherits only the `EMERY_*`, model, and `RUST_LOG` variables it names; the model's worker is confined to its lent tree plus the target adapter's `metadata().grants`, and nothing else in the environment widens it.
- **Adapter references** are exact `namespace:name@version` and nothing else (`adapter-reference`). A load goes through the `omnia:plugins/loader` capability: the store first, else the registry the deployment routes the namespace to, held to any configured `digest`. A project file chooses the package and the bytes, never the registry. Adapters are raw wasm only, and a handle is held to its axis before dispatch.
- **Build** reads what is current and the proposal staged over it (`nothing-staged`; `proposal-stale` when the proposal was drafted over another commit or result-branch standing). It builds in a tree it claims for itself beneath `.emery/vcs/worktrees/` (`<target>.<n>`, the lowest free `n`; another run's tree is never removed or reused): a working copy of the target's repository cut at the proposal's base, or, for a new target, a throwaway repository the adapter initialises. Only a repository the engine keeps starts a new target (`Current::start`, shared with `specify`). The checkout's working tree is never written, no ref of the target's repository moves, and nothing is pushed. After every adapter task the tree must stand on the commit it was cut at, or on none for a throwaway repository. A build never writes `spec/` (`spec-rewritten`), and what it wrote passes the secret gate (`secret-detected`). The staged pair is held to the secret gate before any adapter loads. The engine then writes it under `spec/`, holds it to the gate again, and commits everything pending as the candidate, `Build proposal <id>`: a child of the base whose objects land in the target's repository with no branch naming it, or a new target's first commit in its throwaway repository. Every verification attempt gets a fresh working copy of the same candidate. Both documents in that copy must match the staged bytes before the adapter runs. Any change to a tracked path refuses the verdict, and the engine decides the verdict from the checks (`verify-failed`). A failed verdict ends the run; a rerun builds a fresh candidate from the base, never a repair on top of a failed one (#480). The result branch does not move until #424. A successful build removes its trees; a post-commit error names the candidate, its repository and any working copy left for inspection.
- **State** is written only through the storage and version-control capabilities. Never hand-edit `.emery/storage` or `spec/`. `spec.md`, `design.md`, and `plan.md` beside code are `emery show` output, never sources.
- **Current.** Each target has one result branch, `emery/<target>`, a local branch in its repository. Once it exists its tip is current; before it does, the commit the repository stands at is. A checkout holding commits the tip lacks is refused (`checkout-ahead`, `checkout-diverged`) until the operator moves the branch. What that commit holds is read from its `spec/` alone: no cache, revision label, trailer, or earlier seal decides it. A proposal is bound to the base and result branch it read.
- **Adoption.** `specify` bootstraps an absent or empty engine-managed repository with additions alone (omit `[target] repository`), and proposes over a grammar 11 pair. A run that resolves no target (`build-target-required`), an empty project checkout (`base-not-sealed`), code with no pair (`target-unmanaged`), grammar 10 documents (`spec-legacy`), and an incomplete, malformed, unsupported, or ambiguous `spec/` are refused before any adapter loads or any proposal is cleared.
- Deleted verbs and flags are deleted from the grammar, not aliased.
- When you remove a symbol: `rg <Symbol> -- AGENTS.md README.md docs/` and fix every hit in the same change.

## Code style

clippy (`make lint`) and nightly rustfmt (`make fmt`) are the style gate; beyond them and the rules below, match the surrounding code.

- Suppress a lint with `#[expect(lint, reason = "…")]` at the smallest scope, never `#[allow]`. The one exception is a `#![allow]` with its `reason` around generated bindings.
- `<module>.rs` plus `<module>/<child>.rs`; `mod.rs` only under `tests/support/`.
- Visibility is an item's reach and nothing wider. An item is private unless another module reads it, and then `pub`, which a private module bounds. `pub(crate)` only where `pub` would export the item from the crate; `clippy::redundant_pub_crate` refuses it elsewhere. Never `pub(super)` or `pub(in …)`.
- A fn over a type is that type's method where the type's module declares it, or where it is a plain lookup or predicate on the type. A constructor is an associated fn. A policy `const` sits beside the type whose method reads it. Values several fns thread through every call become one struct. A fn stays free when it is pure over primitives and iterators, or when it is one module's rule applied to another module's type.

Comments follow the conventions `std`, `serde`, and `tokio` converge on: docs state the observable contract, never the body's mechanics.

- `///` goes on the public API only, the items a user of the crate can reach, never on an `impl` block or a trait-impl method. A clap field's `///` is its `--help` text. A doc opens with one summary sentence of about fifteen words, then a blank line, then short sentences and lists. `# Examples` holds compiled doctests for non-obvious usage only; `# Errors` names each class the caller matches on, linked; `# Panics` the rest. Every item mentioned is an intra-doc link. No mechanics, history, or migration notes. A `//!` says what a module is for, in the same shape.
- A private item takes a `//` only for what a senior developer would not see from its name and signature: a constraint, a why, an invariant.
- Inside a body, a `//` is a lowercase section header above a blank-line-separated block, naming what the block achieves. The one in-body explanation is `// HACK: …`.
- A test fn takes `//`, never `///`, and only for rationale its name and assertions do not show.
- No commented-out code.
- Short plain sentences, one idea each. Three or more things are a list. Each fact has one home across `//!`, `///`, and `//`.

## Testing

- Tests drive the public boundary over strict scripted doubles, scripting exactly the exchanges a run consumes. Never private internals, the operator's filesystem, a network, or a live model. A test fn names the scenario (`gen_spec`, `no_sources`), never the outcome.
- Every CLI-reachable behaviour lives in root `tests/`, driving `tests/support::Provider::cli` over a precompiled engine guest and scripted adapter components (`crates/test-programs`) through `omnia_test::host`, asserting the exit code, the envelope, scripted storage, and the recorded version-control calls. JSON failures on stderr may follow log lines; parse with `support::envelope_bytes`.
- The SDK's integration suites use the same component rung: `crates/test-programs` drivers (`sdk_extract`, `sdk_survey`, `sdk_build`, `sdk_verify`) over `crates/sdk/tests/support`.
- The adapter boundary (store, fetch, pin, loader refusals, real components) and the repository boundary (commits, result branches, clones, dirty checkouts) are asserted in `tests/runtime.rs` under the real runtime, with a hermetic git as the oracle.
- Crate suites survive only for independent library contracts (`sdk`, `prose`); unit tests only for CLI-unreachable branches.

## Pull request checks

During implementation, run `make ci` before handing off as ready. During `/merge`, report those results with the tested revision; do not require a second local suite for submission or repair. A blocked implementation stays blocked. The following checks must pass on the actual PR head: `ci / Format`, `ci / Clippy`, `ci / Test`, `ci / Docs`, `ci / Deny` and `ci / Vet`.

CodeQL and automated reviews (Claude Code Review, Cursor Bugbot and Codex) are informational. Read their findings even when the check is neutral. Wait for reviews in progress and address actionable findings before reporting green. Green checks do not replace maintainer approval.

## Commands

Run the standard checks from the repository root through `make` ([`Makefile`](Makefile) → mise). The tasks come from [`augentic/toolkit`](https://github.com/augentic/toolkit), pinned in [`mise.toml`](mise.toml) to the tag `.github/workflows/` uses; bump both together.

```bash
make ci # full local suite during implementation
make check # local advisories: audit, fmt, lint, outdated, deps
make test # cargo nextest run --locked --workspace --all-features
make lint # clippy natively and per feature, then the wasm32-wasip3 guest pass
make fmt # cargo +nightly fmt --all
make vet-regen # regenerate cargo-vet inputs, then vet
make cov # coverage summary
make sweep # drop target/ artifacts untouched for a week
```

Run the opt-in [RFC 0001 acceptance journey](design/order-export/README.md) with `cargo test --locked --test journey -- --nocapture`. It fails at the first unmet expectation; #425 makes it a required check.

If `make ci` cannot run, say exactly why and which checks ran instead. `mdbook build docs` builds the CLI reference and checks its links. The live journey over the mock adapters is in [`docs/tutorials/`](docs/tutorials/) (indexed in [examples/README.md](examples/README.md)); update it when a verb's output changes. Preview the skills with `cursor-agent --plugin-dir plugins/emery` over a `cargo install --path . --locked` binary.
