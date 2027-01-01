//! Renders each verb's outcome as `--format text` stdout.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use emery_engine::build::{BuildOutput, Publication};
use emery_engine::change::{ChangeOutput, Id, Opened, Saved, State};
use emery_engine::show::ShowOutput;
use emery_engine::sources::RepositorySource;
use omnia_sdk::command::Render;
use serde::Serialize;

use crate::config;

// A change's outcome, whose printed commands carry the `--config` that
// selected its target and store.
#[derive(Serialize)]
#[serde(transparent)]
pub struct ChangeReport {
    pub output: ChangeOutput,
    #[serde(skip)]
    pub config: Option<PathBuf>,
}

impl Render for ChangeReport {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        let config = config_argument(self.config.as_deref())?;
        match &self.output {
            ChangeOutput::Opened(saved) => saved_change(w, saved, "opened", &config),
            ChangeOutput::Refined(saved) => saved_change(w, saved, "refined", &config),
            ChangeOutput::Unchanged {
                target,
                change,
                repositories,
            } => {
                writeln!(w, "nothing saved for target {target}: the sources change nothing")?;
                repositories_read(w, repositories)?;
                change.map_or(Ok(()), |id| writeln!(w, "  change {id} stands as it was"))
            }
            ChangeOutput::Read {
                change,
                version,
                state,
                request,
                milestone_of,
                milestones,
                ..
            } => {
                writeln!(
                    w,
                    "change {change} ({state}) for target {}: {}",
                    request.target, request.title
                )?;
                if let Some(of) = milestone_of {
                    writeln!(w, "  a milestone of change {of}")?;
                }
                if !milestones.is_empty() {
                    writeln!(w, "  milestones: {}", listed(milestones))?;
                }
                writeln!(w, "  authored at {}", short_commit(&request.authored_at))?;
                writeln!(w, "  version {version}")?;
                writeln!(w, "  {}", request.changes())?;
                for item in &request.work_items {
                    writeln!(
                        w,
                        "  work item {} {}: {}",
                        item.id,
                        item.title,
                        comma_separated(&item.records)
                    )?;
                }
                if let State::Completed(delivery) = state {
                    writeln!(
                        w,
                        "  delivered proposal {} in commit {}",
                        delivery.proposal, delivery.commit
                    )?;
                }
                review_hint(w, *change, &config)
            }
            ChangeOutput::Listed { target, changes } => {
                if changes.is_empty() {
                    return writeln!(w, "no open changes for target {target}");
                }
                writeln!(w, "open changes for target {target}:")?;
                for change in changes {
                    writeln!(w, "  {}  {}", change.id, change.title)?;
                }
                Ok(())
            }
            ChangeOutput::MilestoneOpen {
                target,
                change,
                milestones,
            } => {
                writeln!(
                    w,
                    "nothing saved for target {target}: change {change} already has an open \
                     milestone, {}",
                    listed(milestones)
                )?;
                for milestone in milestones {
                    review_hint(w, milestone.change, &config)?;
                }
                Ok(())
            }
            ChangeOutput::MilestoneLast {
                target,
                change,
                carried,
                added_in_git,
                added_by_change,
            } => {
                writeln!(
                    w,
                    "nothing opened for target {target}: the `[plan]` table does not divide change \
                     {change}, so it is its own last milestone"
                )?;
                carried_past(w, *change, carried)?;
                compare_additions(w, added_in_git, added_by_change)?;
                review_hint(w, *change, &config)
            }
            ChangeOutput::Abandoned { target, change } => {
                writeln!(w, "abandoned change {change} for target {target}; Git is unchanged")
            }
        }
    }
}

#[derive(Serialize)]
#[serde(transparent)]
pub struct BuildReport(pub BuildOutput);

impl Render for BuildReport {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        let output = &self.0;
        let verb = match output.publication {
            Publication::Published(_) => "published",
            Publication::AlreadyPublished => "already published",
        };
        writeln!(
            w,
            "{verb} change {} (proposal {}) for target {}",
            output.change, output.proposal, output.target
        )?;
        writeln!(w, "  base {}", short_commit(&output.base))?;
        writeln!(w, "  repository {}", output.repository)?;
        let Publication::Published(work) = &output.publication else {
            writeln!(w, "  result branch {} holds {}", output.branch, output.result)?;
            writeln!(w, "  change {} completed", output.change)?;
            writeln!(w, "  git -C {} diff {} {}", output.repository, output.base, output.result)?;
            return writeln!(w, "  nothing was built, and the checkout did not move");
        };
        writeln!(w, "  {}", work.changes)?;
        if !work.keep.is_empty() {
            writeln!(w, "  kept: {}", comma_separated(&work.keep))?;
        }
        if !work.unproven.is_empty() {
            writeln!(w, "  unproven: {}", comma_separated(&work.unproven))?;
        }
        if !work.initialised.is_empty() {
            writeln!(w, "  initialised {}", counted(work.initialised.len(), "file"))?;
        }
        let total = work.covered.len() + work.uncovered.len();
        write!(w, "  covered {}/{total}", work.covered.len())?;
        if !work.uncovered.is_empty() {
            write!(w, " (uncovered {})", comma_separated(&work.uncovered))?;
        }
        writeln!(w, ", written {}", counted(work.written.len(), "file"))?;
        writeln!(w, "  verified: {} passed", counted(work.checks.len(), "check"))?;
        writeln!(w, "  result branch {} at {}", output.branch, output.result)?;
        writeln!(w, "  change {} completed", output.change)?;
        writeln!(w, "  git -C {} diff {} {}", output.repository, output.base, output.result)?;
        writeln!(w, "  the checkout did not move")
    }
}

// The review of an open change ends with the one command that builds exactly
// the proposal it shows.
#[derive(Serialize)]
#[serde(transparent)]
pub struct ShowReport {
    pub output: ShowOutput,
    #[serde(skip)]
    pub change: Option<Id>,
    #[serde(skip)]
    pub config: Option<PathBuf>,
}

impl Render for ShowReport {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        // write the document body alone so the Markdown can be piped directly
        w.write_str(&self.output.body)?;
        let Some(change) = self.change.filter(|_| self.output.document["state"] == "open") else {
            return Ok(());
        };
        let config = config_argument(self.config.as_deref())?;
        if self.output.document.get("milestones").is_some() {
            return writeln!(
                w,
                "\nOpen its next milestone as a change of its own with \
                 `emery change {change} --milestone{config}`."
            );
        }
        writeln!(
            w,
            "\nBuild exactly this proposal with `emery build --change {change} --proposal {}{config}`.",
            self.output.revision,
        )
    }
}

fn saved_change(w: &mut dyn fmt::Write, saved: &Saved, action: &str, config: &str) -> fmt::Result {
    writeln!(w, "{action} change {} for target {}", saved.change, saved.target)?;
    if let Some(of) = saved.milestone_of {
        writeln!(w, "  a milestone of change {of}")?;
        carried_past(w, of, &saved.carried)?;
    }
    writeln!(w, "  authored at {}", short_commit(&saved.authored_at))?;
    writeln!(w, "  {}", saved.changes)?;
    if !saved.dropped.is_empty() {
        writeln!(w, "  dropped conflicting edits: {}", saved.dropped.join(", "))?;
    }
    compare_additions(w, &saved.added_in_git, &saved.added_by_change)?;
    if !saved.uncovered.is_empty() {
        writeln!(w, "  no work item names: {}", saved.uncovered)?;
    }
    repositories_read(w, &saved.repositories)?;
    review_hint(w, saved.change, config)
}

// Where a run carried change `change` forward, the milestones it carried
// it past.
fn carried_past(w: &mut dyn fmt::Write, change: Id, carried: &[Id]) -> fmt::Result {
    if carried.is_empty() {
        return Ok(());
    }
    let noun = if carried.len() == 1 { "milestone" } else { "milestones" };
    writeln!(w, "  change {change} carried forward past {noun} {}", comma_separated(carried))
}

// Where Git added records since the change's previous authoring commit,
// each beside the change's own additions.
fn compare_additions(
    w: &mut dyn fmt::Write, in_git: &BTreeMap<String, String>, by_change: &BTreeMap<String, String>,
) -> fmt::Result {
    if in_git.is_empty() {
        return Ok(());
    }
    writeln!(w, "  compare additions before approval:")?;
    for (id, headline) in in_git {
        writeln!(w, "    added in Git: {id}: {headline}")?;
    }
    for (id, headline) in by_change {
        writeln!(w, "    added by this change: {id}: {headline}")?;
    }
    Ok(())
}

fn review_hint(w: &mut dyn fmt::Write, change: Id, config: &str) -> fmt::Result {
    writeln!(w, "  review it with `emery show change {change}{config}`")
}

// The ` --config <path>` argument a printed command carries to select the
// same target and store, shell-quoted; empty for the project-root file,
// which a command discovers on its own.
pub fn config_argument(config: Option<&Path>) -> Result<String, fmt::Error> {
    let Some(path) = config.filter(|path| path.as_os_str() != config::CONFIG_FILE) else {
        return Ok(String::new());
    };
    let path = path.to_string_lossy();
    let separator = if path.starts_with('-') { "=" } else { " " };
    let quoted = shlex::try_quote(&path).map_err(|_nul| fmt::Error)?;
    Ok(format!(" --config{separator}{quoted}"))
}

fn repositories_read(w: &mut dyn fmt::Write, reads: &[RepositorySource]) -> fmt::Result {
    for read in reads {
        writeln!(
            w,
            "  {} read from {} at {}: {}",
            read.source, read.repository, read.revision, read.commit
        )?;
    }
    Ok(())
}

// Each milestone as `<number> (<state>)`, comma-separated.
fn listed(milestones: &[Opened]) -> impl fmt::Display {
    comma_separated(milestones.iter().map(|m| format!("{} ({})", m.change, m.state)))
}

fn short_commit(commit: &str) -> &str {
    commit.get(..8).unwrap_or(commit)
}

fn counted(count: usize, noun: &str) -> impl fmt::Display {
    let plural = if count == 1 { "" } else { "s" };
    fmt::from_fn(move |f| write!(f, "{count} {noun}{plural}"))
}

fn comma_separated<I>(items: I) -> impl fmt::Display
where
    I: IntoIterator + Clone,
    I::Item: fmt::Display,
{
    fmt::from_fn(move |f| {
        for (position, item) in items.clone().into_iter().enumerate() {
            if position > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{item}")?;
        }
        Ok(())
    })
}
