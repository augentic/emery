# Author a custom source or target adapter

This guide shows how to write, compile, and install a custom WebAssembly (Wasm) source adapter or target adapter in Rust using `emery-sdk`.

## Contents

- [Crate setup (`Cargo.toml`)](#crate-setup-cargotoml)
- [Author a source adapter (`SourceAdapter`)](#author-a-source-adapter-sourceadapter)
  - [1. Write the extraction prompt (`prose/extract.md`)](#1-write-the-extraction-prompt-proseextractmd)
  - [2. Implement `SourceAdapter` in `src/lib.rs`](#2-implement-sourceadapter-in-srclibrs)
- [Author a target adapter (`TargetAdapter`)](#author-a-target-adapter-targetadapter)
  - [1. Write `prose/build.md` and `prose/verify.md`](#1-write-prosebuildmd-and-proseverifymd)
  - [2. Implement `TargetAdapter` in `src/lib.rs`](#2-implement-targetadapter-in-srclibrs)
  - [3. Run a program of your toolchain](#3-run-a-program-of-your-toolchain)
  - [4. Decide checks in code and replay examples](#4-decide-checks-in-code-and-replay-examples)
- [Model-turn tools](#model-turn-tools)
- [Test your adapter corpus and logic](#test-your-adapter-corpus-and-logic)
- [Build and install into `~/.emery/adapters`](#build-and-install-into-emeryadapters)
- [See also](#see-also)

---

## Crate setup (`Cargo.toml`)

Every Emery adapter is a Rust library crate compiled to `wasm32-wasip3` with `crate-type = ["cdylib", "rlib"]` (`cdylib` produces the `.wasm` component; `rlib` lets native unit tests and `emery_sdk::check` run on the host):

```toml
[package]
name = "acme-runbook"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
emery-sdk = { git = "https://github.com/augentic/emery.git" }
```

An adapter crate needs no `wit-bindgen` setup or `build.rs`—`emery-sdk` re-exports the contract types, prompt embedding macro (`prose!`), and guest export macros (`export_source!` and `export_target!`).

The component exports the `emery:adapter` contract version of the `emery-sdk` it is built against. Emery refuses an adapter built for another version before any call (`unsupported-version`), so rebuild against the `emery-sdk` of the Emery you run whenever that version moves. [Which changes raise the version](https://github.com/augentic/emery/blob/main/wit/README.md#versions).

---

## Author a source adapter (`SourceAdapter`)

A source adapter inspects a workspace directory or inline string and divides it into one or more extraction **seams** (`Seam`). Use `Survey::extract` for a parsed code survey or `emery_sdk::extract` for ordinary seams. Both run a gated model turn per seam.

### 1. Write the extraction prompt (`prose/extract.md`)

Create `prose/extract.md` in your crate root. This prompt instructs the model how to extract claims from your source format and must link `claims.md` (which the SDK serves automatically at runtime) and include a valid `## Worked example` JSON fence:

````markdown
# Runbook Extraction

Extract behavioural requirements and technology decisions from operational runbooks.
Follow the claim schema and technology rules in [claims.md](claims.md).

## Worked example

```json
{
  "claims": [
    {
      "kind": "requirement",
      "id": "alerts.escalate-unacknowledged",
      "path": "runbooks/oncall.md#L10-L18",
      "statement": "When an incident remains unacknowledged for 15 minutes, the service escalates the alert to the secondary rotation."
    }
  ]
}
```
````

Keep what your source observes apart from what it requires:

- **Observed:** a route or message the source's code serves is an `endpoint` claim. A code adapter's survey (`emery_sdk::survey::seams`) reads these claims from registrations. Call `survey.extract(ctx, docs).await` to mine the seams and replace the model's endpoint claims with the survey's. A requirement citing lines wholly inside a surveyed endpoint's registration goes back for correction unless at least one endpoint containing those lines shares its stem. An `endpoint` is evidence for analysis and binds nothing.
- **Required:** use a `contract` claim for a definition the source says a replacement must honour, such as a response schema or a tariff table. Give it an `id` and list the distinct requirement claim IDs it covers in `requirements` (`[]` for a system-wide definition). Copy the definition into `content`, preserving whitespace; a `\r\n` line ending may be copied as `\n`. For a workspace, cite the UTF-8 file and lines in `path`. If `emery_sdk::extract` cannot verify the text against those lines or the inline value, it asks the model to correct the claim.

`emery change` turns each `contract` claim into a contract the build must honour, so ask for one only where your source states the definition is required. Each covered ID must name a requirement claim of the run or a requirement's subject; one that names none refuses the run (`proposal-unresolved`).

### 2. Implement `SourceAdapter` in `src/lib.rs`

Implement `emery_sdk::SourceAdapter` on `pub struct Adapter;`, embed your prompt corpus with `emery_sdk::prose!`, and export the component under `#[cfg(target_arch = "wasm32")]`:

```rust
use emery_sdk::{
    Context, Doc, Error, Evidence, Metadata, Seam, SourceAdapter, SourceContent, SourceInput,
    SourceKind, bad_request,
};

pub struct Adapter;

impl SourceAdapter for Adapter {
    fn metadata() -> Metadata {
        // Sets default authority rank (Intent = 1, Documentation = 2, Behaviour = 3)
        Metadata {
            kind: SourceKind::Documentation,
        }
    }

    async fn extract(ctx: &Context) -> Result<Evidence, Error> {
        let seams = survey(&ctx.input)?;
        emery_sdk::extract(ctx, PROSE, &seams).await
    }
}

pub static PROSE: &[Doc] = emery_sdk::prose!["../prose/extract.md"];

fn survey(input: &SourceInput) -> Result<Vec<Seam>, Error> {
    if let SourceContent::Value(value) = &input.content
        && value.trim().is_empty()
    {
        return Err(bad_request!("the inline runbook description is empty"));
    }
    Ok(vec![Seam::whole()])
}

#[cfg(target_arch = "wasm32")]
emery_sdk::export_source!(Adapter);
```

See [`examples/source/lib.rs`](../../examples/source/lib.rs) in the `emery` repository for a complete runnable example.

---

## Author a target adapter (`TargetAdapter`)

A target adapter handles three tasks for `emery build`:

- **`Task::Init(InitContext)`:** Before a new target's first build, deterministically scaffolds missing project layout files with `create_new` (no model turn) and returns `Outcome::Initialised`.
- **`Task::Build(BuildContext)`:** Optionally scaffolds files from the typed `Assignment` (`ctx.with_scaffold(..)`), runs one gated turn via `emery_sdk::target::build` under `prose/build.md`, and returns `Outcome::Built(Report)`. The assignment carries each requirement, decision, or contract the proposal adds, changes, or retires — the old record beside each change and retirement — the records the build keeps (on any build every untouched requirement, on a first build every untouched record, and every decision where a definition is added, changed, or retired), and the proposed specification whole. On a repair, after a verdict that did not pass, the tree holds what the failed build wrote and `ctx.failures` holds why that verdict did not pass, which `emery_sdk::target::build` lists in the brief.
- **`Task::Verify(VerifyContext)`:** Verifies a clean copy of the candidate commit the engine made of the build through `emery_sdk::target::verify`, and returns `Outcome::Verified(Verdict)`: one check per check, each naming the record — and, for a requirement, the scenario's `SCN-NNN` and the `contracts` it shows honoured — it judges, and who decided it (`provenance`). Your code decides what it can first and hands it over as a `Decided`: a `Judgement` per ordinary obligation, from a rule or a command it ran, and what each [recorded example](../reference/adapters.md#recorded-examples)'s replay observed. The SDK compares each replay with its example, and puts one turn under `prose/verify.md`, with no write tool, for what your code left; with nothing left, it puts none. The model is sent a correction only for a malformed result, or one that answers a record your code decided. The `check` closure reads the whole verdict once, beside the tree, and any finding it answers refuses the call without reaching the model. The engine refuses a verdict over a tree the verification changed, and decides whether it passes: every check passed, every replay is your code's, and every record `Assignment::judged` lists has a check, one naming the contract where it is listed against one. A contract you cannot test directly takes an `unsupported` check naming what it cannot check; a blank output fails it, and it stands only on passing checks of the scenarios listed against it. See [who decides the verdict](../explanation/builds.md#who-decides-the-verdict).

### 1. Write `prose/build.md` and `prose/verify.md`

Every target adapter embeds `prose/build.md` (with a `## Worked example` JSON fence parsing as `Report`) and `prose/verify.md`, the prompt of the model's reading of whatever your code leaves undecided. Its answer holds `checks`, each a `Judgement`: no `provenance`, which the SDK records, and no `example`, since a model never answers a replay. Ask it for exactly the checks the brief lists. A check of anything else, a record the assignment holds included, such as a decision it retires, is sent back for correction, and a prompt that keeps asking for one ends the verification `bad_request` once the rounds are spent. A prompt written for the earlier verify turn that asks for checks of retired decisions or definitions, or for one check per obligation whatever the brief lists, must drop them. See [`examples/target/prose/`](../../examples/target/prose/build.md) for minimal templates.

### 2. Implement `TargetAdapter` in `src/lib.rs`

```rust
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::Path;

use emery_sdk::target::{Decided, InitContext, Metadata, Outcome, TargetAdapter, Task};
use emery_sdk::{Doc, Error, server_error};

pub struct Adapter;

impl TargetAdapter for Adapter {
    fn metadata() -> Metadata {
        Metadata {
            // Optional worker sandbox grants via Grant::new().egress(..).read(..).env(..)
            grants: Vec::new(),
        }
    }

    async fn run(task: Task) -> Result<Outcome, Error> {
        match task {
            Task::Init(ctx) => init(&ctx).map(|()| Outcome::Initialised),
            Task::Build(ctx) => emery_sdk::target::build(&ctx, PROSE, |_| Ok(Vec::new()))
                .await
                .map(Outcome::Built),
            // code decides nothing here: every ordinary check is the model's reading,
            // and every replay is skipped as unobserved, failing the verdict; see step 4
            Task::Verify(ctx) => {
                emery_sdk::target::verify(&ctx, PROSE, Decided::new(), |_| Ok(Vec::new()))
                    .await
                    .map(Outcome::Verified)
            }
        }
    }
}

pub static PROSE: &[Doc] = emery_sdk::prose!["../prose/build.md", "../prose/verify.md"];

fn init(ctx: &InitContext) -> Result<(), Error> {
    let root = Path::new(&ctx.workspace);
    let readme = root.join("README.md");
    if let Some(parent) = readme.parent() {
        fs::create_dir_all(parent).map_err(|e| server_error!("creating dir: {e}"))?;
    }
    match OpenOptions::new().write(true).create_new(true).open(&readme) {
        Ok(mut f) => f
            .write_all(b"# Generated Project\n")
            .map_err(|e| server_error!("writing README.md: {e}"))?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(server_error!("opening README.md: {e}")),
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
emery_sdk::export_target!(Adapter);
```

See [`examples/target/lib.rs`](../../examples/target/lib.rs) for the complete mock target adapter.

### 3. Run a program of your toolchain

A build or a verification can run a program itself, with no model turn. `BuildContext::run` and `VerifyContext::run` hand a `Command` to the host, which runs it in the root of the tree lent to the call. The returned `Exit` holds the exit code and up to the last 64 KiB of each captured stream. Check `truncated` before relying on the output: the sandbox discards anything beyond the first 16 MiB of each stream. This build runs the tests once its turn has written the tree, and refuses a tree they fail:

```rust
use std::time::Duration;

use emery_sdk::target::{BuildContext, Command, Report};
use emery_sdk::{Doc, Error, bad_request};

async fn build(ctx: &BuildContext, prose: &[Doc]) -> Result<Report, Error> {
    let report = emery_sdk::target::build(ctx, prose, |_| Ok(Vec::new())).await?;
    let tests = Command::new("cargo").args(["test", "--workspace"]).timeout(Duration::from_secs(900));
    let exit = ctx.run(&tests).await?;
    if !exit.success() {
        return Err(bad_request!("`cargo test` failed after the build:\n{}", exit.stderr));
    }
    Ok(report)
}
```

The program runs in the kernel sandbox a model's worker runs in, under the same grants: the union of your `metadata().grants`. It reaches nothing else of the machine or of the operator's environment. An init has no `run`, and the host refuses a program from any call but a build or a verification. A refusal, a timeout (ten minutes by default, at most an hour), or a host without the kernel sandbox comes back as a `bad_request`. Propagate it with `?` to stop the task rather than retry it as an upstream failure. See [what an adapter's program may reach](../reference/deployment-profiles.md#what-an-adapters-program-may-reach).

### 4. Decide checks in code and replay examples

A verification decides in code whatever it can, so a model reads only the rest. This one replays each recorded example through a harness the layout ships, `replay.mjs`. The harness gets the example's state and stimulus alone, never what must follow: it starts the candidate from the `given` records, sends the `when` request or message, and prints what followed as JSON. Every ordinary obligation is left to the model's reading:

```rust
use std::time::Duration;

use emery_sdk::serde_json::{self, json};
use emery_sdk::spec::Observed;
use emery_sdk::target::{Command, Decided, Verdict, VerifyContext};
use emery_sdk::{Doc, Error};

async fn verify(ctx: &VerifyContext, prose: &[Doc]) -> Result<Verdict, Error> {
    let mut decided = Decided::new();
    for replay in ctx.replays() {
        let id = &replay.contract.id;
        // this harness serves no upstream reply, so an example recording one cannot be replayed
        if !replay.example.given.http.is_empty() {
            decided = decided.skipped(id, "node replay.mjs", "the harness serves no upstream replies");
            continue;
        }
        let stimulus = json!({"given": replay.example.given, "when": replay.example.when});
        let harness = Command::new("node")
            .args(["replay.mjs", &stimulus.to_string()])
            .timeout(Duration::from_secs(120));
        // a refusal to run the harness is the call's error, never a check's result
        let exit = ctx.run(&harness).await?;
        let unobserved = if !exit.success() {
            Some(format!("the harness exited {:?}: {}", exit.code, exit.stderr.trim()))
        } else if exit.truncated {
            Some("the harness's output was cut, so no observation is whole".to_owned())
        } else {
            None
        };
        decided = match (unobserved, serde_json::from_str::<Observed>(&exit.stdout)) {
            (Some(reason), _) => decided.skipped(id, "node replay.mjs", reason),
            (None, Ok(observed)) => decided.observed(id, "node replay.mjs", observed),
            (None, Err(err)) => {
                decided.skipped(id, "node replay.mjs", format!("the harness printed no observation: {err}"))
            }
        };
    }
    emery_sdk::target::verify(ctx, prose, decided, |_| Ok(Vec::new())).await
}
```

- The SDK compares each observation with its example (`Example::mismatches`) and records the replay `passed`, or `failed` naming each mismatch. A replay you cannot run is `skipped` with its reason. One you leave out is `skipped` too, and fails the verdict.
- An example can record the upstream replies its service receives (`given.http`). The SDK does not serve them: answer the service's outgoing requests with those replies alone, as the [format](../reference/adapters.md#recorded-examples) states, or skip the replay as this harness does. Never let such a replay reach the network or run with the replies ignored.
- `Decided::check` takes a `Judgement` for an ordinary obligation your code can decide, from a rule or a command, and the model never answers what it judges. Decide one only where the result shows the obligation itself held. A test runner's exit status alone does not: a name filter that matches no test still exits `0`, and a test the build wrote can read its expectation back from the code. Leave such a scenario to the model's reading.
- A decided check or replay breaking the verdict gate, such as one naming no command, or an observation of an example the assignment needs no replay of, is your adapter's defect, refused before any turn.

---

## Model-turn tools

During model turns, the engine or adapter guest declares tools to the host's `omnia:model` interface. The host streams each `ToolCall` on the session's `calls` channel, and the guest answers with a `ToolResult` carrying the matching correlation ID:

- **Reference tools (`list_docs` and `read_doc`):** Available on extraction, survey, build, and verify turns. Served by the adapter guest from its embedded `PROSE` table (plus `claims.md` and `reconciliation.md` on source turns). Root system prompts (`extract.md`, `survey.md`, `build.md`, `verify.md`) are excluded from `list_docs`.
- **Workspace write tools (`write_files` and `edit_files`):** Available on `Task::Build` turns only, operating strictly beneath the lent tree (`.emery/vcs/worktrees/<target>.<n>`) through no-follow path validation (`beneath` and `standing`). See [Security, sandboxing, and gates](../explanation/security-and-sandbox.md#4-safe-file-operations-and-symlink-protection).

---

## Test your adapter corpus and logic

Use `emery_sdk::check` in a native test to verify that every file in `prose/` is listed in `PROSE`, every relative link resolves, and every document is reachable from your root prompts:

```rust
#[test]
fn prose_corpus() {
    let tree = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("prose");
    emery_sdk::check(
        acme_runbook::PROSE,
        &tree,
        &["extract.md"],
        emery_sdk::RUNTIME,
    );
}
```

---

## Build and install into `~/.emery/adapters`

Compile the component for `wasm32-wasip3` and copy the resulting `.wasm` file into `~/.emery/adapters/` using the `<namespace>_<name>@<version>.wasm` filename convention:

```bash
cargo build --target wasm32-wasip3 --release

mkdir -p ~/.emery/adapters
cp target/wasm32-wasip3/release/acme_runbook.wasm \
  ~/.emery/adapters/acme_runbook@0.1.0.wasm
```

You can now reference `adapter = "acme:runbook@0.1.0"` in `emery.toml` or on the command line.

When testing a live run, increase verbosity to inspect adapter turns and gate corrections on `stderr`:

- Bare run (`info`): logs `attempts` and timing (`opening_ms`, `tool_ms`, `model_ms`, `check_ms`) on each `completion` line.
- `-v` (`debug`, or `RUST_LOG=emery_sdk=debug`): logs each claim or report gate finding (such as a `path` outside a seam's anchors or an off-stem ID).
- `-vv` (`trace`, or `RUST_LOG="omnia_core=off,emery_sdk=trace"`): logs the full correction prompt sent back to the model and the accepted `Evidence` JSON.

---

## See also

- [`crates/sdk/README.md`](../../crates/sdk/README.md) — `emery-sdk` API overview.
- [`wit/README.md`](../../wit/README.md) — the `emery:adapter` WIT contract.
- [Install, pin, and vendor Wasm adapters](manage-adapters.md) — managing `~/.emery/adapters` and `digest` pins.
