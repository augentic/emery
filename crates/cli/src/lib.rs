//! Implements Emery's command-line interface.
//!
//! [`router`] registers every verb on omnia's command façade, and [`run`]
//! returns a buffered response, leaving process I/O and exit handling to the
//! caller. The crate installs no subscriber of its own; tracing follows the
//! `RUST_LOG` the runtime sets from its verbosity flags, which the grammar
//! declares (`-v`, `-q`) and never reads.

mod config;
mod text;

use std::borrow::Cow;
use std::cell::Cell;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use clap::{Parser, Subcommand};
pub use config::change_store;
use emery_engine::build::{
    BuildInput, COMPLETED, COMPLETION_UNKNOWN, DELIVERED_AS, PROPOSAL_LEAK, PUBLISHED, build,
};
use emery_engine::change::{
    self, Action, CHANGE_REQUEST, EXAMPLES_UNRESOLVED, ExampleFile, Id, NO_LONGER_APPLIES,
    SPECIFICATION_LEAK, StoreRef,
};
use emery_engine::show::{Artifact, DELIVERY_LOST, MILESTONE_DELIVERED, review, show};
use emery_engine::sources::OUTSIDE_CONFLICTS;
use emery_engine::vcs::{NO_DEFAULT_BRANCH, NO_PROJECT_COMMIT};
use emery_engine::{ADAPTER_FAILURE, Axis, is_retryable};
use omnia_sdk::command::{Format, Render, Response, Shell, Verbosity, completions};
use omnia_sdk::{Error, Handlers, Router, bad_request};
use serde::Serialize;

use self::text::{BuildReport, ChangeReport, ShowReport, config_argument};

const NAME: &str = "emery";
const ABOUT: &str = "A deterministic direction harness for software analysis and delivery";

thread_local! {
    static INVOKED: Cell<Option<Invoked>> = const { Cell::new(None) };
}

/// Builds the command [`Router`] with every verb registered.
pub fn router() -> Router {
    Handlers::new()
        .command("change", change_command)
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

async fn change_command(args: ChangeArgs) -> Result<ChangeReport, Error> {
    INVOKED.set(Some(Invoked::Change));
    let config = args.config.clone();
    let output = change::run(args.into_command()?).await?;
    Ok(ChangeReport { output, config })
}

async fn build_command(args: BuildArgs) -> Result<BuildReport, Error> {
    INVOKED.set(Some(Invoked::Build));
    build(BuildInput::try_from(args)?).await.map(BuildReport)
}

async fn show_command(args: ShowArgs) -> Result<ShowReport, Error> {
    INVOKED.set(Some(Invoked::Show));
    let config = args.config;
    let (output, change) = match args.view {
        View::Spec => (show(config::show(Artifact::Spec, config.as_deref())?).await?, None),
        View::Design => (show(config::show(Artifact::Design, config.as_deref())?).await?, None),
        View::Change { number } => {
            let reviewed = review(config::change(number, config.as_deref())?).await;
            (reviewed.map_err(|error| carrying(error, number, config.as_deref()))?, Some(number))
        }
    };
    Ok(ShowReport {
        output,
        change,
        config,
    })
}

// `error` with the `--milestone` command its description names carrying
// the run's `--config`, when the review refused change `number` as not yet
// carried forward past a delivered milestone.
fn carrying(error: Error, number: Id, config: Option<&Path>) -> Error {
    let pending = error.code() == "proposal-unresolved"
        && error.description().starts_with(MILESTONE_DELIVERED);
    let Some(config) = config_argument(config).ok().filter(|config| pending && !config.is_empty())
    else {
        return error;
    };
    let command = format!("`emery change {number} --milestone`");
    let carried = format!("`emery change {number} --milestone{config}`");
    Error::bad_request("proposal-unresolved", error.description().replace(&command, &carried))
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

const CHANGE_DESC: &str = "Open, refine, read, list, or abandon a numbered change to a target's specification, or open its next milestone.\n\n\
    A change is a request to change the target's system specification, saved under a number \
    that stays the same through edits and abandonment in the `[change] store` (default: \
    `local`). Several changes can stay open for one target at once.\n\n\
    With no number, the run opens a new change from its sources. With a number first and \
    sources after it, the run refines that open change, keeping its earlier edits until a \
    claim touches them. With `--reconcile`, restate only conflicting edits: an omitted \
    conflict is dropped and reported, even if nothing else changes. Only a successful \
    reconciliation advances the authoring commit. Review the change again before building. \
    With a number and `--example <file>`, the run adds the recorded examples each JSON file \
    lists to that open change, each beside its requirement's ID, with no source and no model \
    turn. With a number and `--milestone`, the run opens that open change's next milestone, as \
    the `[plan]` table divides it, as a new change holding exactly its records, authored at \
    the current commit, with no source and no model turn. It first carries the change forward \
    past each completed milestone the result branch proves delivered: the records it \
    delivered leave the change, which is saved over the version read. While a milestone \
    opened from it is open, the run opens nothing and names it. When the plan does not \
    divide what is left, the run opens nothing and names the change's own review command: \
    the change is its own last milestone. With a number \
    alone, it prints that change whole, in any state, without resolving it against Git, with \
    the change it was opened from as a milestone and each milestone opened from it. `--list` prints the target's open changes. A number \
    with `--abandon` abandons that open change at the version the run reads: nothing is \
    built and Git is unchanged. A completed or abandoned change stays readable but cannot \
    change (`change-closed`). A change written by another run after this one read it is \
    `change-moved`, and the newer version stands.\n\n\
    Name one or more sources, use `--description <source>=<text>` for inline input, or use \
    `--config [<path>]` (default: `emery.toml`) for the `[[source]]` tables of a file. With no \
    number and no sources, Emery looks for `emery.toml` in the project root. A command-line \
    source is an adapter reference, or the `name` of a `[[source]]` the file sets, taking \
    that entry's adapter, `digest`, `rank`, and `scope` with the command line's input: \
    `emery change -d intent=\"Retire CSV export.\"` sends the text to the configured `intent` \
    source alone. Command-line sources layer over the file: one named as a `[[source]]` is \
    takes that entry's place whole; any other is appended. A name no `[[source]]` sets is \
    refused (`adapter-reference`).\n\n\
    The target is the `[target]` table of the file read, else of the project-root \
    `emery.toml`; the change store is its `[change]` table, inherited the same way. A run \
    with no target is refused (`build-target-required`). What is current is resolved \
    before any adapter loads: the tip of the result branch `emery/<target>` where \
    it exists, else the commit the repository stands at. A new target's repository, the one \
    Emery keeps when no `repository` key is set, is created first where it is absent or has \
    no commit, with a first commit holding an empty specification, and its first change \
    states additions alone; anything else is refused, among it code with no `spec/` \
    (`target-unmanaged`) and an incomplete, malformed, or ambiguous `spec/`.\n\n\
    An adapter is an exact package reference, `namespace:name@version`. Emery reads it from \
    its store, `~/.emery/adapters`, and fetches a release the store lacks through the \
    `emery` namespace's registry, `augentic.io`, keeping it there. Another namespace is \
    fetched by `wkg get <reference> -o ~/.emery/adapters/`. A `[[source]]` naming a \
    `repository` and `revision` is read from a clone kept under `.emery/vcs/`, checked out at \
    the revision for the run.\n\n\
    Claims are matched to the current requirements, decisions and contracts, with the \
    change's earlier edits applied, by record, every source ranked above them: what no claim \
    touches is kept byte for byte, a matched record keeps its id, a new one takes a \
    placeholder such as `REQ-NEW-1`, and a `retire` withdraws the requirement it matches, the \
    scenario its statement addresses (`REQ-002/SCN-003`), or the decision or contract its \
    statement names. Silence retires nothing, except under a \
    behaviour source with `scope = \"whole\"`. Sources tied at the top rank that disagree, a \
    claim that could revise two records, a scenario no source evidences, or a retirement of \
    a requirement a contract names refuse the run (`proposal-unresolved`), naming each; a \
    withdrawal matching nothing is `retire-unmatched`. A refused run saves nothing. \
    Sources that change nothing save nothing unless reconciliation drops a conflicting edit. \
    Review the complete proposal with `emery show change <number>`.";

const BUILD_DESC: &str = "Build a change at the proposal a reviewer approved through a target adapter, and verify it.\n\n\
    Name the change with `--change <number>` and the proposal ID its review showed with \
    `--proposal <id>`; both are required. Name the adapter, or use `--config [<path>]` \
    (default: `emery.toml`) to read its `[target]` table and `[change] store`; a change file \
    with no `[target]` or no `[change]` inherits the project's table. With no adapter, Emery \
    looks for `emery.toml` in the project root. A command-line adapter layers over the \
    config, taking the place of its `adapter` under its `name` and dropping its `digest`; \
    `--repository` takes the place of its `repository`.\n\n\
    What is current is the tip of the target's result branch `emery/<name>` where it \
    exists, else the commit the repository stands at: a URL's clone under \
    `.emery/vcs/repos/<name>` at its default branch; `.`, the project checkout, at its \
    head, which must hold no pending change outside `.emery/`; or, with none named, the \
    repository Emery keeps at `.emery/vcs/repos/<name>`. A checkout holding commits the \
    result branch lacks is refused (`checkout-ahead`, `checkout-diverged`). The build reads \
    the change whole. Where the result branch already holds a commit that delivered the \
    approved proposal, proven by its trailers and by resolving its parent and `spec/` to \
    that proposal ID again, the build completes the change if it is still the version built \
    and reports `already-published` with that commit, building nothing; an approval other \
    than the delivered one is `proposal-stale`, and a change edited since is `change-moved`. \
    Otherwise it resolves the change against that commit, as `emery show change` does. An \
    abandoned change is `change-closed`. A resolved proposal whose ID is not the \
    approved one is `proposal-stale`, naming both: an edit to the change, a moved base, or a \
    changed contract each need a fresh review. Each refusal comes before any adapter loads. \
    The build assigns the adapter the change list: each requirement, decision, and contract \
    the proposal adds, changes, or retires, the record as the base held it beside each change \
    and retirement, and the proposed specification whole as reference. The build keeps \
    standing each requirement the change list leaves alone, and, on a target's first build \
    over an existing specification, every record it leaves alone. The verification judges \
    each kept requirement too, and each kept decision where the change edits a definition.\n\n\
    Each run claims a tree of its own under `.emery/vcs/worktrees/<name>.<n>`, never \
    removing one another run holds. The adapter builds there in a working copy cut at \
    that commit, which for a new target is the first commit `emery change` made and \
    which the adapter first initialises. A build never creates a repository. After each \
    task the tree must stand on the commit it was cut at. What the build \
    changed may not touch `spec/` (`spec-rewritten`) or carry a credential \
    (`secret-detected`). Emery then writes the proposed specification beside it and commits \
    both as a private candidate. Emery checks the approved documents in a clean copy, and \
    the adapter verifies that copy without changing it, reporting one result per check. \
    Emery refuses a verification that changed a file the candidate tracks, and passes it \
    only when no check failed or was skipped and every record the change list needs judged \
    has a check. A failed verdict is repaired once: the adapter builds again in a fresh tree \
    at the base holding what the failed build wrote, handed the failed checks, and Emery \
    commits and verifies that candidate the same way; a second failure is `verify-failed`. \
    A build or a verification that fails upstream or runs out of the model's time is put \
    once more in a fresh tree. On a pass, Emery publishes that commit to the local result \
    branch while it still stands as resolved and the change is still the version built, \
    without moving the checkout or pushing, then completes the change with the proposal and \
    commit that delivered it. A change edited or abandoned meanwhile is never published or \
    overwritten (`change-moved`). An error after commit names \
    the candidate, its repository, and any copy left for inspection. The adapter is an \
    exact package reference, `namespace:name@version`, read from the store \
    `~/.emery/adapters` and fetched through the `emery` namespace's registry when the store \
    lacks it, as for `change`.";

const SHOW_DESC: &str = "Print an artifact of what is current for a target, or a saved change resolved into a complete proposal.\n\n\
    The target is the `[target]` table of `--config [<path>]` (default: `emery.toml`). \
    What is current is read from its result branch `emery/<name>`, or, before the branch \
    exists, from the commit the repository stands at. `spec` and `design` read the complete \
    system specification. `change <number>` reads that request whole from the \
    `[change] store` (default: `local`) and resolves it against what is current for the \
    same target, inheriting the project's target and store where the named file has none, \
    and writing nothing: the proposal ID, each record added, changed or retired, a changed \
    requirement's scenarios by ID, a changed contract's content as a line diff, the requirements a \
    contract edit reaches, and, once the target has moved since the request was authored, \
    the operations that no longer change anything and the records Git added since. A \
    conflicting edit is `proposal-unresolved`, and history the repository no longer holds \
    is `revision-not-found`. A completed change is shown as delivered instead: once Git \
    proves the commit the store records delivered it, the review resolves the change over \
    that commit's first parent, as its build did, and names the commit beside the approved \
    proposal. A delivery the result branch no longer reaches is `revision-not-found`. An \
    abandoned change is resolved against what is current. Where the `[plan]` table, inherited \
    like the store, divides an open change, the review lists its milestones: the ordered \
    steps it would be delivered in, each with the records it holds and what it adds, while the \
    proposal stays the whole change. A milestone's review names the change it was opened \
    from. An open change that still holds records a completed milestone delivered is \
    `proposal-unresolved`, naming the `--milestone` command that carries it forward. Text \
    output contains the artifact body; only the review of an open change ends \
    with a command: for a change the plan divides, the `emery change <number> --milestone` \
    command that opens its next milestone, and otherwise the `emery build` command for \
    exactly the proposal it shows.";

#[derive(Debug, Subcommand)]
enum Verb {
    Change(ChangeArgs),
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
    about = "Open, refine, read, list, or abandon a numbered change to a target's specification, or open its next milestone",
    long_about = CHANGE_DESC
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is a clap flag, and clap's conflicts keep the actions they select apart"
)]
struct ChangeArgs {
    /// The change's number, to refine, read, or abandon it, then workspace-backed sources,
    /// each an exact adapter reference `namespace:name@version` or the name of a configured
    /// `[[source]]`. An adapter's source is named for its package name; over `--config`, a
    /// source replaces the `[[source]]` of that name. A first argument of digits alone is
    /// always the change's number, never a source name.
    #[arg(value_name = "NUMBER|SOURCE")]
    selectors: Vec<String>,
    /// Bind an inline source as `<adapter|source>=<text>`; repeatable.
    #[arg(long = "description", short = 'd')]
    descriptions: Vec<String>,
    /// Print the target's open changes.
    #[arg(long, conflicts_with_all = ["selectors", "descriptions", "abandon"])]
    list: bool,
    /// Abandon the numbered change at the version this run reads; nothing is built and Git is unchanged.
    #[arg(long, conflicts_with = "descriptions")]
    abandon: bool,
    /// Restate conflicting edits of a numbered change from sources, dropping omitted conflicts.
    #[arg(long, conflicts_with_all = ["list", "abandon"])]
    reconcile: bool,
    /// Add the recorded examples a JSON file lists to the numbered open change, with no source
    /// and no model turn; repeatable.
    #[arg(
        long = "example",
        value_name = "FILE",
        conflicts_with_all = ["descriptions", "list", "abandon", "reconcile"]
    )]
    examples: Vec<PathBuf>,
    /// Open the numbered open change's next milestone, as the `[plan]` table divides it, as a
    /// new change, once the change is carried forward past each delivered milestone.
    #[arg(
        long,
        requires = "selectors",
        conflicts_with_all = ["descriptions", "list", "abandon", "reconcile", "examples"]
    )]
    milestone: bool,
    /// Operator-owned config naming the sources, target, change store and plan; the omitted
    /// value selects emery.toml.
    #[arg(long, short = 'c', num_args = 0..=1, default_missing_value = config::CONFIG_FILE)]
    config: Option<PathBuf>,
    /// Confirm writing to a remote change store's destination, as a refused run names it
    /// (`destination-unconfirmed`); check who can see it first.
    #[arg(long, value_name = "DESTINATION", conflicts_with = "list")]
    confirm: Option<String>,
}

impl ChangeArgs {
    // A leading selector of decimal digits is the change's number, which no
    // adapter reference spells.
    fn into_command(self) -> Result<change::Command, Error> {
        let Self {
            mut selectors,
            descriptions,
            list,
            abandon,
            reconcile,
            examples,
            milestone,
            config,
            confirm,
        } = self;
        let number = match selectors.first() {
            Some(first) if !first.is_empty() && first.bytes().all(|byte| byte.is_ascii_digit()) => {
                let number = selectors.remove(0);
                Some(number.parse::<Id>().map_err(|_overflow| {
                    bad_request!("change number `{number}` is out of range")
                })?)
            }
            _ => None,
        };
        let store = StoreRef {
            confirmation: confirm,
            ..change_store(config.as_deref())?
        };
        let named = |action| -> Result<change::Command, Error> {
            Ok(change::Command {
                action,
                store: store.clone(),
                target: config::target(config.as_deref())?,
            })
        };
        let names_sources = !selectors.is_empty() || !descriptions.is_empty();
        if milestone {
            let (Some(change), false) = (number, names_sources) else {
                return Err(bad_request!(
                    "`--milestone` takes the change's number alone: `emery change <number> --milestone`"
                ));
            };
            let plan = config::plan(config.as_deref())?;
            return named(Action::Milestone { change, plan });
        }
        if !examples.is_empty() {
            let (Some(change), false) = (number, names_sources) else {
                return Err(bad_request!(
                    "`--example` takes the change's number alone: `emery change <number> --example <file>...`"
                ));
            };
            let files = examples.iter().map(|path| example_file(path)).collect::<Result<_, _>>()?;
            return named(Action::AddExamples { change, files });
        }
        match (number, list, abandon) {
            (None, true, _) => named(Action::List),
            (Some(id), false, true) if !names_sources => named(Action::Abandon(id)),
            (_, false, true) => Err(bad_request!(
                "`--abandon` takes the change's number alone, as `emery change <number> --abandon`"
            )),
            (Some(id), false, false) if !names_sources && !reconcile => named(Action::Read(id)),
            (change, _, _) => {
                if reconcile && (change.is_none() || !names_sources) {
                    return Err(bad_request!(
                        "`--reconcile` needs a change number and sources: `emery change <number> --reconcile <source>...`"
                    ));
                }
                let (sources, target) = config::SourceCarriers {
                    positional: selectors,
                    descriptions,
                    config,
                }
                .resolve()?;
                Ok(change::Command {
                    action: match change {
                        Some(change) if reconcile => Action::Reconcile { change, sources },
                        _ => Action::Author { change, sources },
                    },
                    store,
                    target,
                })
            }
        }
    }
}

// One `--example` file, read beneath the project as the operator named it.
fn example_file(path: &Path) -> Result<ExampleFile, Error> {
    let named = path.display().to_string();
    let within = emery_engine::preopen_path(path).map_err(|err| {
        let description = err.description();
        bad_request!("invalid argument --example: {description}")
    })?;
    let text = std::fs::read_to_string(&within)
        .map_err(|err| bad_request!("reading example file `{named}`: {err}"))?;
    Ok(ExampleFile { path: named, text })
}

#[derive(Debug, clap::Args)]
#[command(
    about = "Build a change at the proposal a reviewer approved through a target adapter, and verify it",
    long_about = BUILD_DESC
)]
struct BuildArgs {
    /// The target adapter, an exact package reference `namespace:name@version`; over `--config`, it replaces the `[target] adapter`.
    adapter: Option<String>,
    /// The number of the change to build, in the configured change store.
    #[arg(long, value_name = "NUMBER")]
    change: Id,
    /// The ID of the proposal a reviewer approved, as `emery show change` printed it.
    #[arg(long, value_name = "ID")]
    proposal: String,
    /// The repository the target lives in: a URL, cloned under .emery/vcs/repos/<name>, or `.` for the project checkout; over `--config`, it replaces the `[target] repository`.
    #[arg(long, value_name = "URL|.")]
    repository: Option<String>,
    /// Operator-owned config; the omitted value selects emery.toml.
    #[arg(long, short = 'c', num_args = 0..=1, default_missing_value = config::CONFIG_FILE)]
    config: Option<PathBuf>,
    /// Confirm completing the change in a remote change store's destination, as a refused run
    /// names it (`destination-unconfirmed`); check who can see it first. It approves no build.
    #[arg(long, value_name = "DESTINATION")]
    confirm: Option<String>,
}

impl TryFrom<BuildArgs> for BuildInput {
    type Error = Error;

    fn try_from(args: BuildArgs) -> Result<Self, Error> {
        config::TargetCarriers {
            adapter: args.adapter,
            repository: args.repository,
            config: args.config,
            change: args.change,
            proposal: args.proposal,
            confirm: args.confirm,
        }
        .resolve()
    }
}

#[derive(Debug, clap::Args)]
#[command(
    about = "Print a reviewable artifact of what is current for the target, or a saved change, to stdout",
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
    /// Review a saved change request: resolved against what is current, or a completed one as delivered.
    Change {
        /// The change's number in the configured change store.
        number: Id,
    },
}

// Flag and verb vocabulary stays at the CLI boundary. `Invoked::Build` tells a
// build's upstream failure, or a turn whose model time budget ran out, which a
// re-run puts again from the same proposal, apart from a change's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Invoked {
    Change,
    Build,
    Show,
    Completions,
}

impl Invoked {
    const NEW_TARGET_HINT: &str = "for a new specification, omit `repository` from `[target]` so Emery can create the target repository";

    fn hint(self, error: &Error) -> Option<&'static str> {
        if let Some(hint) = Self::published_hint(error)
            .or_else(|| Self::adoption_hint(error.code()))
            .or_else(|| Self::store_hint(error.code()))
            .or_else(|| Self::version_hint(error))
            .or_else(|| Self::milestone_hint(error))
        {
            return Some(hint);
        }
        let hint = match error.code() {
            "bad_gateway" | "unavailable" | "bad_request" | "exhausted"
                if self == Self::Build && !is_adapter_error(error) && is_retryable(error) =>
            {
                "re-run `emery build` with the same `--change` and `--proposal`, which builds the same proposal from its base again"
            }
            "conflict" => {
                "resolve the conflict and re-run, or name a different digest or adapter version"
            }
            "change-source-required" => {
                "pass one or more sources to `emery change`, or add `[[source]]` tables to `emery.toml`"
            }
            "build-target-required" => self.target_hint(),
            "spec-not-generated" => {
                "select a target with a committed specification, or open its first change with `emery change`"
            }
            "proposal-stale" if error.description().contains(DELIVERED_AS) => {
                "this change was delivered as the proposal the message names, and only that proposal ID can check, report or finish that delivery; build that ID, never another"
            }
            "proposal-stale" => {
                "the change or what is current moved since that proposal was reviewed; review it again with `emery show change <number>`, then build the proposal ID that review shows"
            }
            "change-moved" => {
                "another run wrote the change after this one read it, and that version stands; read it with `emery change <number>` and review it with `emery show change <number>` before trying again"
            }
            "change-closed" => {
                "a completed or abandoned change stays readable but never changes again; open a new change with `emery change`"
            }
            "change-reconcile-unsupported" => {
                "read the change with `emery change <number>` and author a new change over the current specification; reconciliation requires a store with conditional updates"
            }
            "proposal-unresolved" if error.description().starts_with(OUTSIDE_CONFLICTS) => {
                "reconcile any conflicting edits first, then make these edits separately with an ordinary refinement: `emery change <number> <source>...`"
            }
            "proposal-unresolved"
                if error.description().starts_with(CHANGE_REQUEST)
                    || error.description().starts_with(NO_LONGER_APPLIES) =>
            {
                "the saved change no longer applies to what is current; compare each named requirement or decision with `emery show spec` and `emery show design`, and each named contract with `spec/contracts.json` at the current commit. For an open change with overlapping edits, run `emery change <number> --reconcile <source>...` to restate the conflicts to keep; omitted conflicts are dropped. Review the change again"
            }
            "proposal-unresolved" if error.description().starts_with(EXAMPLES_UNRESOLVED) => {
                "correct each example file entry the message names, then run `emery change <number> --example <file>...` again"
            }
            "proposal-unresolved" => {
                "correct the named sources or change a source's `rank` in `emery.toml`, then re-run `emery change`"
            }
            "retire-unmatched" => {
                "compare the claim against `emery show spec` and `emery show design`, then remove or reword the withdrawal"
            }
            "repository-required" if self == Self::Change => Self::NEW_TARGET_HINT,
            "repository-required" => {
                "run `git init` and commit, set `[target] repository` to a URL, or drop the key"
            }
            "checkout-uncommitted" => Self::uncommitted_hint(error.description()),
            "revision-not-found" if error.description().ends_with(NO_DEFAULT_BRANCH) => {
                "check that the remote has a default branch with a commit; for a new specification omit `repository` from `[target]`"
            }
            "revision-not-found" if error.description().ends_with(DELIVERY_LOST) => {
                "the store still records the change as completed by that commit; read what it records with `emery change <number>`, or restore the result branch to a commit that reaches it to review the delivery"
            }
            "revision-not-found" if error.description().starts_with(CHANGE_REQUEST) => {
                "the target no longer holds the commit the change was authored at, or what is current does not descend from it; abandon the change and author it again over the current specification"
            }
            "revision-not-found" => {
                "check `repository` and `revision` in `emery.toml`, or remove `.emery/vcs/repos/<name>` if the URL changed"
            }
            "verify-failed" => {
                "inspect the tree the message names under `.emery/vcs/worktrees/`, then re-run `emery build`; a needed repair is the build's to make, never the verification's"
            }
            "secret-detected" => self.secret_hint(error.description()),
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

    // A credential the gate found: in the target's specification, in the
    // sources an authoring run read, in a build's proposal, or in what a
    // build wrote.
    fn secret_hint(self, description: &str) -> &'static str {
        if description.starts_with(SPECIFICATION_LEAK) {
            "the credential is in the target's committed `spec/`, not in the sources, so no \
             change can edit a record that carries it; remove it from the named record in \
             `spec/` on a branch you own, then re-run"
        } else if self == Self::Change {
            "remove the credential from the sources or example files and run `emery change` again; if the change \
             you refine already holds it, in any part the message names, abandon it with \
             `emery change <number> --abandon` and open a new one"
        } else if description.contains(PROPOSAL_LEAK) {
            "the credential came from the sources into the change; remove it from them, open the change again with `emery change`, review it with `emery show change <number>`, then build it"
        } else {
            "inspect the tree the message names under `.emery/vcs/worktrees/`, keep the credential out of what the build writes or of the sources, and re-run"
        }
    }

    fn uncommitted_hint(description: &str) -> &'static str {
        if description.starts_with(NO_PROJECT_COMMIT) {
            Self::NEW_TARGET_HINT
        } else {
            "commit or stash pending changes, and add `.emery/` to `.gitignore`"
        }
    }

    const fn adapter_reference_hint(self) -> &'static str {
        match self {
            Self::Change => {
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
            Self::Change | Self::Show | Self::Completions => {
                "add a `[target]` table to `emery.toml`, or pass `--config <path>` naming one"
            }
        }
    }

    // A build's refusals once its result branch moved, whose descriptions
    // open by naming the published commit.
    fn published_hint(error: &Error) -> Option<&'static str> {
        if !error.description().starts_with(PUBLISHED) {
            return None;
        }
        let hint = match error.code() {
            "change-moved" => {
                "the result branch moved, but the change was not completed because another run wrote it first; that version stands, so read it with `emery change <number>`"
            }
            "change-uncertain" => {
                "the result branch moved, but the store cannot show whether the completion landed; read the change with `emery change <number>`, then re-run the same `emery build`, which completes it only if it is still open"
            }
            "change-overwritten" if error.description().contains(COMPLETED) => {
                "the result branch moved and the change was completed, over another hand's edit or event; compare the two versions in the issue's edit history, and open a new change with `emery change` for anything the replaced version held"
            }
            "change-overwritten" if error.description().contains(COMPLETION_UNKNOWN) => {
                "the result branch moved, and the store found a write saved over another hand's edit or event, but could not read the change back to show whether it was completed; read it with `emery change <number>`, compare the two versions in that issue's edit history, then re-run the same `emery build`, which completes the change only if it is still open"
            }
            "change-overwritten" => {
                "the result branch moved, and the store found a write saved over another hand's edit or event, which the message names; compare the two versions in that issue's edit history, then re-run the same `emery build`, which completes the change only if it is still open"
            }
            _ => return None,
        };
        Some(hint)
    }

    // A review of a change that still holds records a completed milestone
    // delivered.
    fn milestone_hint(error: &Error) -> Option<&'static str> {
        (error.code() == "proposal-unresolved"
            && error.description().starts_with(MILESTONE_DELIVERED))
        .then_some(
            "run the `emery change <number> --milestone` command the message names: it carries the change forward past the milestones Git proves delivered, then opens the next one or names the change's own review. Review the change again after it",
        )
    }

    // A remote change store's refusals, the same for every verb.
    fn store_hint(code: &str) -> Option<&'static str> {
        let hint = match code {
            "destination-unconfirmed" => {
                "check who can see the repository the message names, then re-run with the `--confirm` value it gives; a renamed or replaced repository, or one whose visibility changed, asks again"
            }
            "change-uncertain" => {
                "the store cannot show whether the write landed; read the change with `emery change <number>`, or list the target's changes with `emery change --list`, before writing again, and never repeat the write blind"
            }
            "change-overwritten" => {
                "another edit landed just before this run's write, which replaced it; compare the two versions in the issue's edit history, then refine the change with `emery change <number>` to carry over anything the replaced version held"
            }
            _ => return None,
        };
        Some(hint)
    }

    // An adapter built for an older contract than this emery's is the adapter's
    // to update; any other version refusal is emery's.
    fn version_hint(error: &Error) -> Option<&'static str> {
        if error.code() != "unsupported-version" {
            return None;
        }
        if error.description().contains(Axis::OUTDATED) {
            return Some(
                "update the adapter: name a release built for this emery's contract in `emery.toml`, or rebuild it against the `emery-sdk` this emery ships",
            );
        }
        Some(
            "update emery: `brew upgrade emery`, or `cargo install --git https://github.com/augentic/emery --locked`",
        )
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

// Distinguishes an adapter's or its loader's errors from model or storage
// capability errors sharing the same `omnia_sdk::Error` code.
fn is_adapter_error(error: &Error) -> bool {
    error.description().starts_with(ADAPTER_FAILURE)
}
