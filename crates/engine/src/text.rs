//! Renders verb outputs as `--format text` stdout.

use std::fmt;

use omnia_sdk::command::Render;

use crate::blueprint::Summary;
use crate::build::{BuildOutput, Publication};
use crate::change::{ChangeOutput, Saved, State};
use crate::show::ShowOutput;
use crate::sources::RepositorySource;

impl Render for ChangeOutput {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        self.render_with_config(w, "")
    }
}

impl ChangeOutput {
    /// Renders the outcome, carrying `config` into each command it prints.
    ///
    /// `config` is empty, or the ` --config <path>` argument, shell-quoted, that
    /// selects the same target and store.
    ///
    /// # Errors
    ///
    /// Returns [`fmt::Error`] if writing the outcome fails.
    pub fn render_with_config(&self, w: &mut dyn fmt::Write, config: &str) -> fmt::Result {
        match self {
            Self::Opened(saved) => saved.render(w, "opened", config),
            Self::Refined(saved) => saved.render(w, "refined", config),
            Self::Unchanged {
                target,
                change,
                repositories,
            } => {
                writeln!(w, "nothing saved for target {target}: the sources change nothing")?;
                repositories_read(repositories, w)?;
                change.map_or(Ok(()), |id| writeln!(w, "  change {id} stands as it was"))
            }
            Self::Read {
                change,
                version,
                state,
                request,
                ..
            } => {
                writeln!(
                    w,
                    "change {change} ({state}) for target {}: {}",
                    request.target, request.title
                )?;
                writeln!(w, "  authored at {}", short_commit(&request.authored_at))?;
                writeln!(w, "  version {version}")?;
                writeln!(w, "  {}", Summary::between(&request.base, &request.proposed))?;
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
                writeln!(w, "  review it with `emery show change {change}{config}`")
            }
            Self::Listed { target, changes } => {
                if changes.is_empty() {
                    return writeln!(w, "no open changes for target {target}");
                }
                writeln!(w, "open changes for target {target}:")?;
                for change in changes {
                    writeln!(w, "  {}  {}", change.id, change.title)?;
                }
                Ok(())
            }
            Self::Abandoned { target, change } => {
                writeln!(w, "abandoned change {change} for target {target}; Git is unchanged")
            }
        }
    }
}

impl Saved {
    fn render(&self, w: &mut dyn fmt::Write, action: &str, config: &str) -> fmt::Result {
        writeln!(w, "{action} change {} for target {}", self.change, self.target)?;
        writeln!(w, "  authored at {}", short_commit(&self.authored_at))?;
        writeln!(w, "  {}", self.changes)?;
        if !self.uncovered.is_empty() {
            writeln!(w, "  no work item names: {}", self.uncovered)?;
        }
        repositories_read(&self.repositories, w)?;
        writeln!(w, "  review it with `emery show change {}{config}`", self.change)
    }
}

impl Render for BuildOutput {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        let verb = match self.publication {
            Publication::Published(_) => "published",
            Publication::AlreadyPublished => "already published",
        };
        writeln!(
            w,
            "{verb} change {} (proposal {}) for target {}",
            self.change, self.proposal, self.target
        )?;
        writeln!(w, "  base {}", short_commit(&self.base))?;
        writeln!(w, "  repository {}", self.repository)?;
        let Publication::Published(work) = &self.publication else {
            writeln!(w, "  result branch {} holds {}", self.branch, self.result)?;
            writeln!(w, "  change {} completed", self.change)?;
            writeln!(w, "  git -C {} diff {} {}", self.repository, self.base, self.result)?;
            return writeln!(w, "  nothing was built, and the checkout did not move");
        };
        writeln!(w, "  {}", work.changes)?;
        if !work.keep.is_empty() {
            writeln!(w, "  kept: {}", comma_separated(&work.keep))?;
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
        writeln!(w, "  result branch {} at {}", self.branch, self.result)?;
        writeln!(w, "  change {} completed", self.change)?;
        writeln!(w, "  git -C {} diff {} {}", self.repository, self.base, self.result)?;
        writeln!(w, "  the checkout did not move")
    }
}

impl Render for ShowOutput {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        // write the document body alone so the Markdown can be piped directly
        w.write_str(&self.body)
    }
}

fn repositories_read(reads: &[RepositorySource], w: &mut dyn fmt::Write) -> fmt::Result {
    for read in reads {
        writeln!(
            w,
            "  {} read from {} at {}: {}",
            read.source, read.repository, read.revision, read.commit
        )?;
    }
    Ok(())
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
