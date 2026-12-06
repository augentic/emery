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
use std::num::NonZeroUsize;
use std::path::PathBuf;

use anyhow::Context as _;
use clap::builder::{PossibleValue, PossibleValuesParser, TypedValueParser};
use clap::{Parser, Subcommand};
use emery_engine::build::{BuildInput, BuildOutput, build};
use emery_engine::is_retryable;
use emery_engine::show::{Artifact, PROPOSAL_BASE, ShowInput, ShowOutput, show};
use emery_engine::specify::{SpecifyInput, SpecifyOutput, specify};
use omnia_sdk::command::{Format, Render, Response, Shell, Verbosity, completions};
use omnia_sdk::{Error, Handlers, Router};
use serde::Serialize;
use strum::VariantArray as _;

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
    show(ShowInput::try_from(args)?).await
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
        self.output
            .render_with_review(out, &format!("emery show amendment --config{separator}{quoted}"))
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
    Name one or more adapters, use `--description <adapter>=<text>` for inline input, \
    or use `--config [<path>]` (default: `emery.toml`) for the `[[source]]` tables of a \
    file. With no sources, Emery looks for `emery.toml` in the project root. Command-line \
    sources layer over the file: one named as a `[[source]]` is — by its adapter's package \
    name — takes that entry's place whole; any other is appended.\n\n\
    The target is the `[target]` table of the file read, else of the project-root \
    `emery.toml`; the project's own `[[source]]` tables are read only when the run names no \
    sources or names that file. A run with no target is refused (`build-target-required`). \
    What is current is resolved before any adapter loads: the tip of the result branch \
    `emery/<target>` where it exists, else the commit the repository stands at. It is the \
    target's grammar 11 pair, or nothing for a new target, whose repository Emery creates \
    and keeps (no `repository` key); anything else is refused, among it code with no \
    `spec/` pair (`target-unmanaged`), grammar 10 documents (`spec-legacy`), and an \
    incomplete, unsupported, malformed, or ambiguous `spec/`. The target's earlier \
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
    tied at the top rank that disagree, a claim that could revise two records, or a \
    scenario no source evidences refuse the run (`proposal-unresolved`), naming each; a \
    withdrawal matching nothing is `retire-unmatched`. Otherwise both documents are staged \
    whole for the target, outside its repository, for `emery show amendment` to review. A \
    run that changes nothing stages nothing.";

const BUILD_DESC: &str = "Build the current grammar 10 plan through a target adapter.\n\n\
    Name the adapter, or use `--config [<path>]` (default: `emery.toml`) to read its \
    `[target]` table. With no adapter, Emery looks for `emery.toml` in the project root. \
    A command-line adapter layers over the config, taking the place of its `adapter` \
    under its `name` and dropping its `digest`; `--repository` takes the place of its \
    `repository`.\n\n\
    The build lands as commits on the target's result branch `emery/<name>` in one \
    repository, never in the checkout, the one `--repository` or the `[target] \
    repository` names, which also holds the grammar 10 revision it builds: a URL, cloned \
    under `.emery/vcs/repos/<name>` and built from its default branch; `.`, the project \
    checkout, from its head, which must hold no pending change outside `.emery/`; or, \
    with none named, the repository Emery keeps at `.emery/vcs/repos/<name>`. A target \
    holding a grammar 11 pair is not built yet, and a proposal `emery specify` staged is \
    never read. \
    `<name>` is the `[target] name`, the adapter's package name when the config gives \
    none. A build in which no slice is merged yet first has the adapter initialise the \
    tree — scaffold the files of its layout the tree lacks, with no model turn — and \
    seals them as the `Initialise` commit every slice builds over. Slices of this revision \
    already merged into the selected commit are not built again, and neither are the slices \
    `.emery/vcs/integration` holds merged over it from a run that ended before their wave \
    was verified, which are verified instead. The rest go \
    in waves: every slice whose dependencies are merged is built at once, up to `--jobs` \
    concurrently, each in its own working copy under `.emery/vcs/worktrees/<id>` cut at \
    the wave's head; what each changed is sealed as one commit and merged in id order into \
    `.emery/vcs/integration` under the adapter's merge rules, a path the rules leave \
    conflicted resolved with the model and merged in its place. The adapter then verifies \
    the integrated tree, repairing what its checks find, and the result branch moves to \
    it; the branch stands in the repository for the operator to read or push. A checkout \
    holding commits the result branch lacks is refused before any slice is built \
    (`checkout-ahead`, `checkout-diverged`). A build that fails \
    upstream or runs out of the model's time is put once more in a fresh copy, a \
    verification once more over the same one. A conflict the model cannot resolve ends the \
    run (`merge-unresolved`), as a wave the adapter does not verify does (`verify-failed`), \
    the result branch where the last verified wave left it and the integration working copy left \
    for the next run to resume from. The adapter is an exact package reference, \
    `namespace:name@version`, read from the store `~/.emery/adapters` and fetched through \
    the `emery` namespace's registry when the store lacks it, as for `specify`.";

const SHOW_DESC: &str = "Print an artifact of a target's current revision, or the proposal staged for it.\n\n\
    The target is the `[target]` table of `--config [<path>]` (default: `emery.toml`). \
    What is current is read from its result branch `emery/<name>`, or, before the branch \
    exists, from the commit the repository stands at. `spec` and `design` read a grammar 11 \
    pair there or a grammar 10 revision; `plan` and `schedule` read a grammar 10 revision \
    alone, `schedule` cutting its plan into build slices under `--budget`, the `[target] \
    budget`, or the target adapter's default, with no model turn. `amendment` prints the \
    proposal `emery specify` staged for the target, inheriting the project's target when \
    the named file has none. If that target has no proposal, the command returns \
    `nothing-staged`. Text output contains only the artifact body.";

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
    /// Workspace-backed source adapters, each an exact package reference
    /// `namespace:name@version`. Each source is named for its adapter's
    /// package name; over `--config`, it replaces the `[[source]]` of that name.
    adapters: Vec<String>,
    /// Bind an inline source as `<adapter>=<text>`; repeatable.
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
            adapters: args.adapters,
            descriptions: args.descriptions,
            config: args.config,
        }
        .resolve()?;
        Ok(Self { sources, target })
    }
}

#[derive(Debug, clap::Args)]
#[command(
    about = "Build every slice of the current plan through a target adapter",
    long_about = BUILD_DESC
)]
struct BuildArgs {
    /// The target adapter, an exact package reference `namespace:name@version`; over `--config`, it replaces the `[target] adapter`.
    adapter: Option<String>,
    /// The repository the build lands in: a URL, cloned under .emery/vcs/repos/<name>, or `.` for the project checkout; over `--config`, it replaces the `[target] repository`.
    #[arg(long, value_name = "URL|.")]
    repository: Option<String>,
    /// Operator-owned config; the omitted value selects emery.toml.
    #[arg(long, short = 'c', num_args = 0..=1, default_missing_value = config::CONFIG_FILE)]
    config: Option<PathBuf>,
    /// How many slices of a wave to build at once; unset builds every slice of a wave at once, within the model backend's own agent cap.
    #[arg(long, short = 'j', env = "EMERY_JOBS", value_name = "N")]
    jobs: Option<NonZeroUsize>,
    /// The maximum number of requirements per build slice; over `--config`, it replaces the `[target] budget`.
    #[arg(long, short = 'b', env = "EMERY_BUDGET", value_name = "N")]
    budget: Option<NonZeroUsize>,
}

impl TryFrom<BuildArgs> for BuildInput {
    type Error = Error;

    fn try_from(args: BuildArgs) -> Result<Self, Error> {
        config::TargetCarriers {
            adapter: args.adapter,
            repository: args.repository,
            config: args.config,
            jobs: args.jobs,
            budget: args.budget,
        }
        .resolve()
    }
}

#[derive(Debug, clap::Args)]
#[command(
    about = "Print a reviewable artifact of the current revision, or the proposal staged for the target, to stdout",
    long_about = SHOW_DESC
)]
struct ShowArgs {
    /// Reviewable artifact of the current revision, or the proposal staged for the target.
    #[arg(value_parser = artifacts())]
    artifact: Artifact,
    /// Operator-owned config naming the target; the omitted value selects emery.toml.
    #[arg(long, short = 'c', num_args = 0..=1, default_missing_value = config::CONFIG_FILE)]
    config: Option<PathBuf>,
    /// The maximum number of requirements per build slice for `schedule`; over `--config`, it replaces the `[target] budget`.
    #[arg(long, short = 'b', env = "EMERY_BUDGET", value_name = "N")]
    budget: Option<NonZeroUsize>,
}

impl TryFrom<ShowArgs> for ShowInput {
    type Error = Error;

    fn try_from(args: ShowArgs) -> Result<Self, Error> {
        config::show(args.artifact, args.config.as_deref(), args.budget)
    }
}

fn artifacts() -> impl TypedValueParser<Value = Artifact> {
    PossibleValuesParser::new(Artifact::VARIANTS.iter().map(|artifact| {
        let help = match artifact {
            Artifact::Spec => "The behavioural specification artifact.",
            Artifact::Design => "The rebuild design artifact.",
            Artifact::Plan => "The build plan artifact.",
            Artifact::Schedule => "The budgeted build schedule cut from the plan.",
            Artifact::Amendment => "Review the proposal staged for the selected target.",
        };
        PossibleValue::new(artifact.as_ref()).help(help)
    }))
    .try_map(|value: String| value.parse::<Artifact>())
}

// Flag and verb vocabulary stays at the CLI boundary. `Invoked::Build` tells a
// build's upstream failure, or a turn of its the model's time budget ended,
// which a re-run resumes, from a specify's, which a re-run starts over.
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
                "re-run `emery build` to resume from the last verified wave"
            }
            "unsupported-version" => {
                "update emery: `brew upgrade emery`, or `cargo install --git https://github.com/augentic/emery --locked`"
            }
            "conflict" => {
                "resolve the conflict and re-run, or name a different digest or adapter version"
            }
            "specify-source-required" => {
                "pass one or more adapters to `emery specify`, or add `emery.toml`"
            }
            "build-target-required" => self.target_hint(),
            "spec-not-generated" => Self::not_generated_hint(error.description()),
            "spec-mismatch" => {
                "on a branch you own, restore the whole directory from a known-good revision (`git restore --source=<good-commit> --staged --worktree -- spec/`), commit the repair, and select that commit"
            }
            "nothing-staged" => {
                "run `emery specify` with your sources and the configuration for this target"
            }
            "proposal-stale" => {
                "another run moved the target after this one read it; re-run the command, which \
                 reads the target where it now stands"
            }
            "proposal-unresolved" => {
                "correct the named sources, or change a source's `rank` in `emery.toml`, then re-run `emery specify` with the same configuration"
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
            "revision-not-found" if error.description().contains(PROPOSAL_BASE) => {
                "the target repository no longer holds the commit the proposal was drafted over; run `emery specify` again to propose against what is current"
            }
            "revision-not-found" => {
                "check `repository` and `revision` in `emery.toml`, or remove `.emery/vcs/repos/<name>` if the URL changed"
            }
            "verify-failed" => {
                "inspect `.emery/vcs/integration` and re-run `emery build`, or run `git bisect` on `emery/<target>`"
            }
            "merge-unresolved" => {
                "re-run `emery build` to retry the slice, or add a merge rule in the target adapter"
            }
            "secret-detected" => {
                "remove the credential from `.emery/vcs/worktrees/<slice>` or the sources and re-run"
            }
            "spec-rewritten" => {
                "remove changes to `spec/` in `.emery/vcs/worktrees/<slice>` and re-run `emery build`"
            }
            "adapter-reference" => {
                "an adapter is an exact package reference, `namespace:name@version`"
            }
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
            "review the proposal with `emery show amendment` using its target configuration; `emery build` needs a committed grammar 10 revision"
        } else {
            "select a target with a committed specification to read, or a committed grammar 10 revision to build"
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
            "spec-legacy" => {
                "a grammar 10 revision is never amended in place; name a new target with no `repository` key and run `emery specify`"
            }
            "spec-incomplete" => {
                "commit the missing companion document beside it on a branch you own, then re-run"
            }
            "spec-malformed" => {
                "correct the named record of `spec/` on a branch you own, then re-run; `emery show` output is never a source"
            }
            "spec-unsupported" => {
                "update emery if the stamp is newer than it reads; otherwise bring both documents to one grammar on a branch you own"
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
