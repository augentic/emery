//! Implements Emery's command-line interface.
//!
//! [`router`] registers every verb on omnia's command façade, and [`run`]
//! returns a buffered response, leaving process I/O and exit handling to the
//! caller. The crate installs no subscriber of its own; tracing follows the
//! `RUST_LOG` the runtime sets from its verbosity flags, which the grammar
//! declares (`-v`, `-q`) and never reads.

mod config;

use std::borrow::Cow;
use std::cell::Cell;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

use anyhow::Context as _;
use clap::{Parser, Subcommand};
pub use config::change_store;
use emery_engine::build::{BuildInput, BuildOutput, STAGED_LEAK, build};
use emery_engine::change::{CHANGE_REQUEST, Id};
use emery_engine::is_retryable;
use emery_engine::show::{Artifact, PROPOSAL_BASE, ShowOutput, review, show};
use emery_engine::specify::{SpecifyInput, SpecifyOutput, specify};
use omnia_sdk::command::{Format, Render, Response, Shell, Verbosity, completions};
use omnia_sdk::{Error, Handlers, Router};
use serde::Serialize;

const NAME: &str = "emery";
const ABOUT: &str = "Deterministic primitives for spec-driven development";

thread_local! {
    static INVOKED: Cell<Option<Invoked>> = const { Cell::new(None) };
}

/// Builds the command [`Router`] with every verb registered.
pub fn router() -> Router {
    Handlers::new()
        .command("specify", specify_command)
        .command("build", build_command)
        .command("show", show_command)
        .command("completions", completions_command)
        .into_router()
        .name(NAME)
        .about(ABOUT)
        .version(env!("CARGO_PKG_VERSION"))
        .env_prefix("EMERY")
        .hints(hint)
}

/// Executes the command described by `argv`.
///
/// The returned [`Response`] contains the exit status and buffered standard
/// output and error. Help, version, and usage responses are produced without
/// invoking an engine operation.
pub async fn run<I, T>(argv: I) -> Response
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    INVOKED.set(None);
    router().run(prepare_argv(argv)).await
}

fn prepare_argv<I, T>(input: I) -> Vec<OsString>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let mut args: Vec<OsString> = input.into_iter().map(Into::into).collect();
    let has_format = args.iter().any(|arg| {
        let lossy = arg.to_string_lossy();
        lossy == "--format" || lossy.starts_with("--format=")
    });
    if !has_format
        && let Ok(format) = std::env::var("EMERY_FORMAT")
        && !format.is_empty()
    {
        let insert = args.len().min(1);
        args.insert(insert, OsString::from("--format"));
        args.insert(insert + 1, OsString::from(format));
    }
    args
}

fn hint(error: &Error) -> Option<Cow<'static, str>> {
    INVOKED.get().and_then(|verb| verb.hint(error)).map(Cow::Borrowed)
}

async fn specify_command(args: SpecifyArgs) -> Result<ProposalReport, Error> {
    INVOKED.set(Some(Invoked::Specify));
    let config = args.config.clone();
    let output = specify(SpecifyInput::try_from(args)?).await?;
    Ok(ProposalReport { output, config })
}

async fn build_command(args: BuildArgs) -> Result<BuildOutput, Error> {
    INVOKED.set(Some(Invoked::Build));
    build(BuildInput::try_from(args)?).await
}

async fn show_command(args: ShowArgs) -> Result<ShowOutput, Error> {
    INVOKED.set(Some(Invoked::Show));
    let config = args.config.as_deref();
    let artifact = match args.view {
        View::Spec => Artifact::Spec,
        View::Design => Artifact::Design,
        View::Amendment => Artifact::Amendment,
        View::Change { number } => return review(config::change(number, config)?).await,
    };
    show(config::show(artifact, config)?).await
}

async fn completions_command(args: CompletionsArgs) -> Result<CompletionScript, Error> {
    INVOKED.set(Some(Invoked::Completions));
    let script = String::from_utf8(completions::<App>(args.shell, NAME).stdout)
        .context("decoding generated shell completion script")?;
    Ok(CompletionScript(script))
}

#[derive(Serialize)]
#[serde(transparent)]
struct CompletionScript(String);

impl Render for CompletionScript {
    fn render(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        out.write_str(&self.0)
    }
}

#[derive(Serialize)]
#[serde(transparent)]
struct ProposalReport {
    output: SpecifyOutput,
    #[serde(skip)]
    config: Option<PathBuf>,
}

impl Render for ProposalReport {
    fn render(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        let Some(path) = self.config.as_ref().filter(|p| p.as_os_str() != config::CONFIG_FILE)
        else {
            return self.output.render(out);
        };
        let path = path.to_string_lossy();
        let separator = if path.starts_with('-') { "=" } else { " " };
        let quoted = shlex::try_quote(&path).map_err(|_nul| fmt::Error)?;
        let config = format!("--config{separator}{quoted}");
        self.output.render_with_commands(
            out,
            &format!("emery build {config}"),
            &format!("emery show amendment {config}"),
        )
    }
}

// `bin_name` pins usage text to `emery`: Omnia forwards the engine guest's
// own id as argv[0], and clap only reads argv[0] when `bin_name` is unset.
#[derive(Debug, Parser)]
#[command(
    name = NAME,
    bin_name = NAME,
    version = env!("CARGO_PKG_VERSION"),
    about = ABOUT,
    disable_help_subcommand = true,
    subcommand_required = true,
    arg_required_else_help = true
)]
struct App {
    #[command(subcommand)]
    verb: Verb,
    /// Select the output format.
    #[arg(long, env = "EMERY_FORMAT", default_value = "text", global = true)]
    format: Format,
    // Declared so help and completions list them and `-v` beside `-q` is
    // refused; the runtime reads them from argv before the guest runs.
    #[command(flatten)]
    #[expect(dead_code, reason = "the runtime acts on the flags; the grammar only declares them")]
    verbosity: Verbosity,
}

const COMPLETIONS_DESC: &str = "Generate shell completions.\n\n\
    Pipe into your shell's completion directory. Example: \
    `emery completions zsh > ~/.zsh/_emery`";

const SPECIFY_DESC: &str = "Propose the next spec.json and design.json for a target from source adapters.\n\n\
    Name one or more sources, use `--description <source>=<text>` for inline input, \
    or use `--config [<path>]` (default: `emery.toml`) for the `[[source]]` tables of a \
    file. With no sources, Emery looks for `emery.toml` in the project root. A \
    command-line source is an adapter reference, or the `name` of a `[[source]]` the file \
    sets, taking that entry's adapter, `digest`, `rank`, and `scope` with the command \
    line's input: `emery specify -d intent=\"Retire CSV export.\"` sends the text to the \
    configured `intent` source alone. Command-line sources layer over the file: one named \
    as a `[[source]]` is — by its name, an adapter's being its package name — takes that \
    entry's place whole; any other is appended. A name no `[[source]]` sets is refused \
    (`adapter-reference`).\n\n\
    The target is the `[target]` table of the file read, else of the project-root \
    `emery.toml`; the project's own `[[source]]` tables run only when the run names no \
    sources or names that file, and otherwise only resolve the names it gives. A run with \
    no target is refused (`build-target-required`). \
    What is current is resolved before any adapter loads: the tip of the result branch \
    `emery/<target>` where it exists, else the commit the repository stands at. It is the \
    target's system specification: `spec.json`, `design.json` and `contracts.json` under \
    `spec/`. A new target's repository, the one Emery keeps when no `repository` key is \
    set, is created first where it is absent or has no commit, with a first commit holding \
    an empty specification, and a proposal for it states additions alone; anything else is \
    refused, among it code with no `spec/` (`target-unmanaged`) and an incomplete, \
    malformed, or ambiguous `spec/`. The target's earlier \
    proposal is then no longer eligible, whatever the run's outcome.\n\n\
    An adapter is an exact package reference, `namespace:name@version`. Emery reads it \
    from its store, `~/.emery/adapters`, where the file `namespace_name@version.wasm` is \
    that release on this machine, and fetches a release the store lacks through the \
    `emery` namespace's registry, `augentic.io`, keeping it there. Another namespace is \
    fetched by `wkg get <reference> -o ~/.emery/adapters/`. A `[[source]]` naming a \
    `repository` and `revision` is read from a clone kept under `.emery/vcs/`, checked out \
    at the revision for the run.\n\n\
    Claims are matched to the current requirements and decisions by record, every source \
    ranked above them: what no claim touches is kept byte for byte, a matched record keeps \
    its id, a new one takes an id the target never held, and a `retire` withdraws the \
    requirement it matches or the decision its statement names (`ADR-NNN`). Silence \
    retires nothing, except under a behaviour source with `scope = \"whole\"`. Sources \
    tied at the top rank that disagree, a claim that could revise two records, a \
    scenario no source evidences, or a retirement of a requirement a contract names \
    refuse the run (`proposal-unresolved`), naming each; a \
    withdrawal matching nothing is `retire-unmatched`. Otherwise the three documents are staged \
    whole for the target, outside its repository, for `emery show amendment` to review. A \
    run that changes nothing stages nothing.";

const BUILD_DESC: &str = "Build the proposal staged for a target through a target adapter, and verify it.\n\n\
    Name the adapter, or use `--config [<path>]` (default: `emery.toml`) to read its \
    `[target]` table; a change file with none inherits the project's, as for `emery specify` \
    and `emery show amendment`. With no adapter, Emery looks for `emery.toml` in the project root. \
    A command-line adapter layers over the config, taking the place of its `adapter` \
    under its `name` and dropping its `digest`; `--repository` takes the place of its \
    `repository`.\n\n\
    What is current is the tip of the target's result branch `emery/<name>` where it \
    exists, else the commit the repository stands at: a URL's clone under \
    `.emery/vcs/repos/<name>` at its default branch; `.`, the project checkout, at its \
    head, which must hold no pending change outside `.emery/`; or, with none named, the \
    repository Emery keeps at `.emery/vcs/repos/<name>`. A checkout holding commits the \
    result branch lacks is refused (`checkout-ahead`, `checkout-diverged`). The build \
    reads the proposal `emery specify` staged for the target (`nothing-staged` when there \
    is none), drafted over that commit (`proposal-stale` when the target has moved since), \
    and assigns the adapter its change list: each requirement, decision, and contract the \
    proposal adds, changes, or retires, the record as the base held it beside each change \
    and retirement, and the proposed specification whole as reference. On a target's first \
    build over an existing specification, every record the change list leaves alone is \
    kept, and the verification judges each kept requirement.\n\n\
    Each run claims a tree of its own under `.emery/vcs/worktrees/<name>.<n>`, never \
    removing one another run holds. The adapter builds there in a working copy cut at \
    that commit, which for a new target is the first commit `emery specify` made and \
    which the adapter first initialises. A build never creates a repository. After each task the tree must stand on the commit it was cut at. What the build \
    changed may not touch `spec/` (`spec-rewritten`) or carry a credential \
    (`secret-detected`). Emery then writes the proposed specification beside it and commits \
    both as a private candidate. Emery checks the staged documents in a clean copy, and the \
    adapter verifies \
    that copy without changing it, reporting one result per check. Emery refuses a \
    verification that changed a file the candidate tracks, and passes it only when no \
    check failed or was skipped and every record the change list needs judged has a \
    check. A failed verdict is repaired once: the adapter builds again in a fresh tree at the \
    base holding what the failed build wrote, handed the failed checks, and Emery commits and \
    verifies that candidate the same way; a second failure is `verify-failed`. A build or a \
    verification that fails upstream or runs out of the model's time is put once more in a fresh tree. \
    On a pass, Emery publishes that commit to the local result branch while it still stands \
    as proposed, without moving the checkout or pushing. Building an already-published proposal \
    reports its result without loading an adapter. An error after commit names the candidate, its repository, \
    and any copy left for inspection. The adapter is an exact \
    package reference, `namespace:name@version`, read from the store `~/.emery/adapters` and \
    fetched through the `emery` namespace's registry when the store lacks it, as for \
    `specify`.";

const SHOW_DESC: &str = "Print an artifact of what is current for a target, the proposal staged for it, or a saved change.\n\n\
    The target is the `[target]` table of `--config [<path>]` (default: `emery.toml`). \
    What is current is read from its result branch `emery/<name>`, or, before the branch \
    exists, from the commit the repository stands at. `spec` and `design` read the complete \
    system specification. \
    `amendment` prints the proposal `emery specify` staged for the target, inheriting the \
    project's target when the named file has none. If that target has no proposal, the \
    command returns `nothing-staged`. `change <number>` reads that request whole from the \
    `[change] store` (default: `local`) and resolves it against what is current for the \
    same target, writing nothing: the proposal ID, each record added, changed or retired, \
    a changed requirement's scenarios by ID, a changed contract's content as a line diff, \
    the requirements a contract edit reaches, and, once the target has moved since the \
    request was authored, the operations that no longer change anything and the records \
    Git added since. A conflicting edit is `proposal-unresolved`, and history the \
    repository no longer holds is `revision-not-found`. Text output contains only the \
    artifact body.";

#[derive(Debug, Subcommand)]
enum Verb {
    Specify(SpecifyArgs),
    Build(BuildArgs),
    Show(ShowArgs),
    Completions(CompletionsArgs),
}

#[derive(Debug, clap::Args)]
#[command(
    about = "Print a shell-completion script for `<shell>` to stdout",
    long_about = COMPLETIONS_DESC
)]
struct CompletionsArgs {
    /// Shell to generate completions for
    shell: Shell,
}

#[derive(Debug, clap::Args)]
#[command(
    about = "Propose the next spec.json and design.json for a target from the named sources",
    long_about = SPECIFY_DESC
)]
struct SpecifyArgs {
    /// Workspace-backed sources, each an exact adapter reference
    /// `namespace:name@version` or the name of a configured `[[source]]`.
    /// An adapter's source is named for its package name; over `--config`, a
    /// source replaces the `[[source]]` of that name.
    #[arg(value_name = "SOURCE")]
    sources: Vec<String>,
    /// Bind an inline source as `<adapter|source>=<text>`; repeatable.
    #[arg(long = "description", short = 'd')]
    descriptions: Vec<String>,
    /// Operator-owned config; the omitted value selects emery.toml.
    #[arg(long, short = 'c', num_args = 0..=1, default_missing_value = config::CONFIG_FILE)]
    config: Option<PathBuf>,
}

impl TryFrom<SpecifyArgs> for SpecifyInput {
    type Error = Error;

    fn try_from(args: SpecifyArgs) -> Result<Self, Error> {
        let (sources, target) = config::SourceCarriers {
            positional: args.sources,
            descriptions: args.descriptions,
            config: args.config,
        }
        .resolve()?;
        Ok(Self { sources, target })
    }
}

#[derive(Debug, clap::Args)]
#[command(
    about = "Build the proposal staged for a target through a target adapter, and verify it",
    long_about = BUILD_DESC
)]
struct BuildArgs {
    /// The target adapter, an exact package reference `namespace:name@version`; over `--config`, it replaces the `[target] adapter`.
    adapter: Option<String>,
    /// The repository the target lives in: a URL, cloned under .emery/vcs/repos/<name>, or `.` for the project checkout; over `--config`, it replaces the `[target] repository`.
    #[arg(long, value_name = "URL|.")]
    repository: Option<String>,
    /// Operator-owned config; the omitted value selects emery.toml.
    #[arg(long, short = 'c', num_args = 0..=1, default_missing_value = config::CONFIG_FILE)]
    config: Option<PathBuf>,
}

impl TryFrom<BuildArgs> for BuildInput {
    type Error = Error;

    fn try_from(args: BuildArgs) -> Result<Self, Error> {
        config::TargetCarriers {
            adapter: args.adapter,
            repository: args.repository,
            config: args.config,
        }
        .resolve()
    }
}

#[derive(Debug, clap::Args)]
#[command(
    about = "Print a reviewable artifact of what is current for the target, the proposal staged for it, or a saved change, to stdout",
    long_about = SHOW_DESC,
    subcommand_required = true,
    disable_help_subcommand = true
)]
struct ShowArgs {
    #[command(subcommand)]
    view: View,
    /// Operator-owned config naming the target; the omitted value selects emery.toml.
    #[arg(
        long,
        short = 'c',
        num_args = 0..=1,
        default_missing_value = config::CONFIG_FILE,
        global = true
    )]
    config: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum View {
    /// The behavioural specification artifact.
    Spec,
    /// The rebuild design artifact.
    Design,
    /// Review the proposal staged for the selected target.
    Amendment,
    /// Review a saved change request, resolved against what is current for the selected target.
    Change {
        /// The change's number in the configured change store.
        number: Id,
    },
}

// Flag and verb vocabulary stays at the CLI boundary. `Invoked::Build` tells a
// build's upstream failure, or a turn whose model time budget ran out, which a
// re-run puts again from the same proposal, apart from a specify's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Invoked {
    Specify,
    Build,
    Show,
    Completions,
}

impl Invoked {
    const NEW_TARGET_HINT: &str = "for a new specification, omit `repository` from `[target]` so Emery can create the target repository";

    fn hint(self, error: &Error) -> Option<&'static str> {
        if let Some(hint) = Self::adoption_hint(error.code()) {
            return Some(hint);
        }
        let hint = match error.code() {
            "bad_gateway" | "unavailable" | "bad_request" | "exhausted"
                if self == Self::Build && !is_adapter_error(error) && is_retryable(error) =>
            {
                "re-run `emery build`, which builds the same proposal from its base again"
            }
            "unsupported-version" => {
                "update emery: `brew upgrade emery`, or `cargo install --git https://github.com/augentic/emery --locked`"
            }
            "conflict" => {
                "resolve the conflict and re-run, or name a different digest or adapter version"
            }
            "specify-source-required" => {
                "pass one or more sources to `emery specify`, or add `emery.toml`"
            }
            "build-target-required" => self.target_hint(),
            "spec-not-generated" => Self::not_generated_hint(error.description()),
            "nothing-staged" => {
                "run `emery specify` with your sources and the configuration for this target"
            }
            "proposal-stale" => {
                "the target moved after the proposal was drafted; run `emery specify` again to propose against what is current"
            }
            "proposal-superseded" => {
                "a later `emery specify` for this target claimed it while this run drafted; review what that run staged with `emery show amendment`, or run `emery specify` again once it finishes"
            }
            "proposal-unresolved" if error.description().starts_with(CHANGE_REQUEST) => {
                "the saved change no longer applies to what is current; compare each named requirement or decision with `emery show spec` and `emery show design`, and each named contract with `spec/contracts.json` at the current commit, then author the change again over the current specification"
            }
            "proposal-unresolved" => {
                "correct the named sources or change a source's `rank` in `emery.toml`, then re-run `emery specify`"
            }
            "retire-unmatched" => {
                "compare the claim against `emery show spec` and `emery show design`, then remove or reword the withdrawal"
            }
            "repository-required" if self == Self::Specify => Self::NEW_TARGET_HINT,
            "repository-required" => {
                "run `git init` and commit, set `[target] repository` to a URL, or drop the key"
            }
            "base-not-sealed" => Self::unsealed_hint(error.description()),
            "revision-not-found" if error.description().ends_with("has no `origin/HEAD`") => {
                "check that the remote has a default branch with a commit; for a new specification omit `repository` from `[target]`"
            }
            "revision-not-found" if error.description().starts_with(CHANGE_REQUEST) => {
                "the target no longer holds the commit the change was authored at, or what is current does not descend from it; abandon the change and author it again over the current specification"
            }
            "revision-not-found" if error.description().contains(PROPOSAL_BASE) => {
                "the target repository no longer holds the commit the proposal was drafted over; run `emery specify` again to propose against what is current"
            }
            "revision-not-found" => {
                "check `repository` and `revision` in `emery.toml`, or remove `.emery/vcs/repos/<name>` if the URL changed"
            }
            "verify-failed" => {
                "inspect the tree the message names under `.emery/vcs/worktrees/`, then re-run `emery build`; a needed repair is the build's to make, never the verification's"
            }
            "secret-detected" if error.description().contains(STAGED_LEAK) => {
                "the credential came from the sources into the proposal; remove it from them, run `emery specify` again, then `emery build`"
            }
            "secret-detected" => {
                "inspect the tree the message names under `.emery/vcs/worktrees/`, keep the credential out of what the build writes or of the sources, and re-run"
            }
            "spec-rewritten" => {
                "the build may not write `spec/`; correct the target adapter or its prompt and re-run `emery build`"
            }
            "adapter-reference" => self.adapter_reference_hint(),
            "refused" => {
                "verify `digest` in `emery.toml`, or update the adapter in `~/.emery/adapters/`"
            }
            "not-found" if is_adapter_error(error) => {
                "fetch the adapter with `wkg get <reference> -o ~/.emery/adapters/`, or place `<namespace>_<name>@<version>.wasm` in `~/.emery/adapters/`"
            }
            "invalid" if is_adapter_error(error) => {
                "replace the file in `~/.emery/adapters/` with a raw `.wasm` component, or verify `digest` in `emery.toml`"
            }
            "denied" if is_adapter_error(error) => {
                "rebuild the adapter against the `emery:adapter` world within `[plugins.grants]`"
            }
            "unavailable" if is_adapter_error(error) => {
                "check the network and version, or place `<namespace>_<name>@<version>.wasm` in `~/.emery/adapters/`"
            }
            _ => return None,
        };
        Some(hint)
    }

    fn unsealed_hint(description: &str) -> &'static str {
        if description.starts_with("the project repository has no commit") {
            Self::NEW_TARGET_HINT
        } else {
            "commit or stash pending changes, and add `.emery/` to `.gitignore`"
        }
    }

    // The description says whether a proposal stands staged for the target.
    fn not_generated_hint(description: &str) -> &'static str {
        if description.contains("proposal `") {
            "review the proposal with `emery show amendment` using its target configuration"
        } else {
            "select a target with a committed specification to read"
        }
    }

    const fn adapter_reference_hint(self) -> &'static str {
        match self {
            Self::Specify => {
                "an adapter is an exact package reference, `namespace:name@version`; a command-line source may instead be the `name` of a configured `[[source]]`"
            }
            Self::Build | Self::Show | Self::Completions => {
                "an adapter is an exact package reference, `namespace:name@version`"
            }
        }
    }

    const fn target_hint(self) -> &'static str {
        match self {
            Self::Build => {
                "pass `<adapter>` to `emery build`, or add a `[target]` table to `emery.toml`"
            }
            Self::Specify | Self::Show | Self::Completions => {
                "add a `[target]` table to `emery.toml`, or pass `--config <path>` naming one"
            }
        }
    }

    fn adoption_hint(code: &str) -> Option<&'static str> {
        let hint = match code {
            "checkout-ahead" => {
                "in the named repository, review `git diff <result> <commit> -- spec/` using the two reported commits, verify <commit> read-only in a clean copy, then `git update-ref refs/heads/emery/<target> <commit> <result>` and re-run"
            }
            "checkout-diverged" => {
                "in the named repository, integrate `emery/<target>` and the reported checkout commit on a branch you own, verify the merge read-only in a clean copy, then `git update-ref refs/heads/emery/<target> <merge-commit> <result>` and re-run"
            }
            "target-unmanaged" => {
                "if the local result branch is missing and the remote has a verified result, run `git branch emery/<target> origin/emery/<target>` in the target repository; for a new specification name a new target with no `repository` key"
            }
            "spec-incomplete" => {
                "restore the missing document in `spec/` on a branch you own, then re-run"
            }
            "spec-malformed" => {
                "correct the named record, or restore the named document to the layout Emery writes, in `spec/` on a branch you own, then re-run; `emery show` output is never a source"
            }
            "spec-ambiguous" => {
                "remove what the description names from `spec/` on a branch you own, verify that commit, then re-run"
            }
            _ => return None,
        };
        Some(hint)
    }
}

// Distinguishes plugin loader errors (`adapter `<ref>`: ...`) from model or
// storage capability errors sharing the same `omnia_sdk::Error` code.
fn is_adapter_error(error: &Error) -> bool {
    error.description().starts_with("adapter `")
}
