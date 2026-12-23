# `emery-sdk`

`emery-sdk` is the Rust guest SDK for building WebAssembly (Wasm) source and target adapters for [Emery](https://github.com/augentic/emery). It provides the adapter traits, model turn runners, workspace traversal helpers, and WebAssembly Interface Types (WIT) component exports so an adapter crate needs no `wit-bindgen` setup or `build.rs`.

## Contents

- [Source adapters (`SourceAdapter`)](#source-adapters-sourceadapter)
  - [The survey pipeline](#the-survey-pipeline)
- [Target adapters (`target::TargetAdapter`)](#target-adapters-targettargetadapter)
  - [Tasks and outcomes](#tasks-and-outcomes)
  - [Scaffolding and guarded markers (`Scaffold`)](#scaffolding-and-guarded-markers-scaffold)
  - [Worker grants (`Metadata` and `Grant`)](#worker-grants-metadata-and-grant)
  - [Running the toolchain (`Command` and `Exit`)](#running-the-toolchain-command-and-exit)
- [Prompt corpus verification (`prose!` and `check`)](#prompt-corpus-verification-prose-and-check)
- [Links](#links)

---

## Source adapters (`SourceAdapter`)

A source adapter reads one kind of source—an operator brief, a documentation tree, or a codebase—and returns validated `Evidence` claims for Emery to synthesize into a specification.

Implement `SourceAdapter` on a unit struct, embed your prompt files with `prose!`, and export the WebAssembly component with `export_source!`:

```rust
mod survey;

use emery_sdk::{Context, Doc, Error, Evidence, Metadata, SourceAdapter, SourceKind};

const KIND: SourceKind = SourceKind::Documentation;

pub struct Adapter;

impl SourceAdapter for Adapter {
    fn metadata() -> Metadata {
        Metadata { kind: KIND }
    }

    async fn extract(ctx: &Context) -> Result<Evidence, Error> {
        let seams = survey::survey(&ctx.input)?;
        emery_sdk::extract(ctx, PROSE, &seams).await
    }
}

pub static PROSE: &[Doc] = emery_sdk::prose!["../prose/extract.md"];

#[cfg(target_arch = "wasm32")]
emery_sdk::export_source!(Adapter);
```

### The survey pipeline

Before calling `emery_sdk::extract`, an adapter runs a **survey** to divide its input into one or more extraction **seams** (`Seam`). Each `Seam` scopes one gated model turn under `extract.md`:

- **`text`:** Brief instructions or structural facts leading the turn.
- **`files`:** Workspace files to inline (up to `INLINE_BYTES`) or list, and the set of files where claim `path` anchors may land.
- **`stems`:** Allowed leading segments for `requirement`, `criterion`, and `retire` claim IDs.
- **`anchors`:** Allowed file and line spans (`<path>#L<start>-L<end>`) for `requirement` claims.
- **`lexicon`:** Technology names (`Lexicon`) that `requirement`, `criterion`, and `retire` claims are barred from naming directly.

Adapters choose between three survey patterns depending on their source format:

1. **Whole-input or file-list seams:** Small inputs or single-file sources return `Seam::whole()` or divide files discovered via `workspace::list(root, keep)` into `Seam::files(..)`.
2. **Model-assisted surface survey (`survey::surfaces`):** For multi-file documentation trees without a syntax parser, the adapter outlines the files and calls `survey::surfaces(ctx, docs, facts, check)` under `survey.md`. The model identifies each surface (`name`, `anchor`, `stem`) and `unreached` files, and the SDK validates every anchor and stem against the workspace before the adapter cuts the seams.
3. **Parsed code pipeline (`survey::seams`):** For programming languages, the adapter parses files into `survey::code::Module` records using `Parsed::read(root, dialect, listing, parse)` and settles a `survey::code::Tree` with a language-specific `Recogniser` and `Dialect`. Calling `survey::seams(ctx, docs, &tree)` runs the `survey.md` turn, derives routes, message triggers, call closures, and test scenarios from the syntax tree, and cuts seams by stem. Call `survey.extract(ctx, docs).await` on the returned survey to mine those seams. In addition to the `extract` checks, a `requirement` citing lines wholly inside a surveyed endpoint's registration goes back for correction unless at least one endpoint containing those lines shares its stem. `Survey::extract` uses `Survey::join` to replace the model's `type` and `endpoint` claims with the survey's observations. It keeps `contract` claims for required definitions that `extract` checked against the source.

Pure string and path helpers (`kebab`, `words`, `unique`, `push_unique`, and `survey::{Lines, resolve, route, tests}`) are provided so deterministic derivation stays in Rust code rather than model prompts.

---

## Target adapters (`target::TargetAdapter`)

A target adapter initializes a new target's layout, implements each proposal's assignment as code, and verifies a clean copy of the candidate commit the engine made of it without changing it.

Implement `target::TargetAdapter` on a unit struct, embed `build.md` and `verify.md` in `PROSE`, and export the component with `export_target!`:

```rust
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write as _};
use std::path::Path;

use emery_sdk::target::{Decided, Grant, Metadata, Outcome, TargetAdapter, Task};
use emery_sdk::{Doc, Error, server_error};

pub struct Adapter;

impl TargetAdapter for Adapter {
    fn metadata() -> Metadata {
        Metadata {
            grants: vec![
                Grant::new()
                    .egress(["index.crates.io", "static.crates.io"])
                    .read(["~/.rustup", "~/.cargo/bin"])
                    .env([("RUSTUP_HOME", "~/.rustup")]),
            ],
        }
    }

    async fn run(task: Task) -> Result<Outcome, Error> {
        match task {
            Task::Init(ctx) => {
                let manifest = Path::new(&ctx.workspace).join("Cargo.toml");
                match OpenOptions::new().write(true).create_new(true).open(manifest) {
                    Ok(mut file) => file
                        .write_all(b"[workspace]\nmembers = [\"crates/*\"]\n")
                        .map_err(|err| server_error!("scaffolding `Cargo.toml`: {err}"))?,
                    Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
                    Err(err) => return Err(server_error!("scaffolding `Cargo.toml`: {err}")),
                }
                Ok(Outcome::Initialised)
            }
            Task::Build(ctx) => emery_sdk::target::build(&ctx, PROSE, |_| Ok(Vec::new()))
                .await
                .map(Outcome::Built),
            // code decides nothing here, so a model reads every ordinary check
            Task::Verify(ctx) => {
                emery_sdk::target::verify(&ctx, PROSE, Decided::new(), |_| Ok(Vec::new()))
                    .await
                    .map(Outcome::Verified)
            }
        }
    }
}

pub static PROSE: &[Doc] = emery_sdk::prose!["../prose/build.md", "../prose/verify.md"];

#[cfg(target_arch = "wasm32")]
emery_sdk::export_target!(Adapter);
```

### Tasks and outcomes

`TargetAdapter::run` receives an owned `target::Task` and must return the matching `Outcome` variant:

- **`Task::Init(InitContext)` → `Outcome::Initialised`:** Runs once before a new target's first build. The adapter scaffolds missing seed files deterministically in Rust (using `create_new` so existing files are preserved) with no model turn.
- **`Task::Build(BuildContext)` → `Outcome::Built(Report)`:** Runs one gated model turn via `target::build(&ctx, PROSE, check)` under `build.md`. The model receives the `Assignment` — each requirement, decision, or contract the proposal adds, changes, or retires, with the old record for a change or a retirement, the records the build keeps (on a first build every untouched record, on any build each requirement an edited contract applies to, and every decision where a contract is added, changed, or retired), and the proposed specification as reference — and writes code using the `write_files` and `edit_files` tools, never under `spec/`. Both the SDK report gate and the adapter's `check` closure validate the candidate `Report` and workspace before the turn finishes. A report is never a verdict. On a repair, after a verdict that did not pass, the workspace holds what the failed build wrote, and `ctx.failures` holds why the verdict did not pass: each check that did not pass and each record no check judged (`Failure`), with the contract a missing check had to name, which the brief lists under `## Failed verification`. The engine builds at most twice per run.
- **`Task::Verify(VerifyContext)` → `Outcome::Verified(Verdict)`:** Runs `target::verify(&ctx, PROSE, decided, check)` over a clean copy of the candidate commit — the build's changes and the proposed specification — without changing it. `decided` (`Decided`) is what the adapter's code decided first: a `Judgement` per ordinary obligation, from a rule or a command it ran through `ctx.run`, and what each replay of `ctx.replays()` observed (`spec::Observed`) or why it could not run. The SDK compares each observation with its recorded example (`Example::mismatches`), marks every such check `code` (`Provenance`), and puts one gated turn under `verify.md` only for the ordinary obligations code left, lent the copy with the shell and the reference tools alone; with none left, it puts no turn. The model answers a `Judgement` per check, marked `model`; it never answers a replay, and a reading that judges a record code decided, or anything the brief does not list, a retired decision included, is sent back. Where a contract is added or changed, the brief asks for a check naming it on each scenario judged against it, with expectations from the definition rather than the code, and an `unsupported` check of a definition the adapter cannot test. `check` then reads the whole verdict once, and any finding it answers refuses the call rather than reaching the model. The engine refuses a verdict over a tree the verification changed, and decides it with `Verdict::unmet`: a check that did not pass (bar an `unsupported` contract that names what it cannot check and its consumers' named checks prove), a replay a model decided, or a record the assignment needs judged that no check judges, fails it.

### Scaffolding and guarded markers (`Scaffold`)

Before calling `target::build`, an adapter can generate skeleton files from the typed `Assignment` and attach an owned `Scaffold` via `ctx.with_scaffold(scaffold)`:

- **`brief` and `passages` (`String`):** Markdown instructions and reference snippets rendered into the build turn's prompt.
- **`files` (`Vec<Guarded>`):** Protects scaffolded files from accidental deletion or truncation. Each `Guarded` file specifies `keeps` (substrings that any whole-file `write_files` call must preserve) and `markers` (`Marker { key, block }` stubs that `edit_files` can replace by naming `key` alone in `find`).

### Worker grants (`Metadata` and `Grant`)

`TargetAdapter::metadata()` returns an owned `target::Metadata`:

- **`grants` (`Vec<Grant>`):** Toolchain permissions attached to the isolated worker sandbox during `build` and `verify` turns (built with `Grant::new().egress(..).read(..).env(..)`):
  - `egress` (`Vec<String>`): Allowed outbound hostnames (`"index.crates.io"`, `"*.example.com"`).
  - `read` (`Vec<String>`): Read-only directories under the operator's home directory (`"~/.rustup"`, `"~/.nvm/versions/node"`).
  - `env` (`Vec<(String, String)>`): Environment variables (`("RUSTUP_HOME", "~/.rustup")`).

### Running the toolchain (`Command` and `Exit`)

`BuildContext::run` and `VerifyContext::run` run one `Command` (a program, its arguments, and a timeout, ten minutes by default and at most an hour) through the host's `emery:toolchain` runner, with no model turn. The host runs it in the root of the tree lent to the call, inside the kernel sandbox a model's worker runs in, under the union of the context's `grants`. The returned `Exit` holds the exit code and up to the last 64 KiB of the first 16 MiB captured from each stream. `truncated` indicates that either stream was cut. An init has no `run`, and the host refuses a program from any call but a build or a verification. A refusal is the call's error, never a check's result. It is a `bad_request` whose code names it: `denied`, `invalid`, `timed-out`, `unavailable` or `other`.

---

## Prompt corpus verification (`prose!` and `check`)

Adapters embed their Markdown prompts at compile time with `emery_sdk::prose!` and validate their link graph in native tests with `emery_sdk::check`:

- Source adapters pass `&["extract.md"]` (plus `"survey.md"` when using `survey::surfaces` or `survey::seams`) and `emery_sdk::RUNTIME` (which provides the shared `claims.md` and `reconciliation.md` references).
- Target adapters pass `&["build.md", "verify.md"]` and `&[]`.

---

## Links

- **API documentation:** [docs.rs/emery-sdk](https://docs.rs/emery-sdk) (built for `wasm32-wasip3` so the `export` modules are included)
- **Adapter authoring guide:** [`docs/how-to/author-an-adapter.md`](../../docs/how-to/author-an-adapter.md)
- **First-party adapters:** [augentic/emery-adapters](https://github.com/augentic/emery-adapters)

Licensed under MIT or Apache-2.0, at your option.
