//! Renders verb outputs as `--format text` stdout.

use std::fmt;

use omnia_sdk::command::Render;

use crate::build::{BuildOutcome, BuildOutput};
use crate::roadmap::{Ask, Question, Review, Reviewed};
use crate::show::ShowOutput;
use crate::specify::{RepositorySource, SpecifyOutput};

impl Render for SpecifyOutput {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        self.render_with_commands(w, "emery build", "emery show amendment")
    }
}

impl SpecifyOutput {
    /// Renders the summary with the supplied build and review commands if a proposal is staged.
    ///
    /// # Errors
    ///
    /// Returns [`fmt::Error`] if writing the summary fails.
    pub fn render_with_commands(
        &self, w: &mut dyn fmt::Write, build: &str, review: &str,
    ) -> fmt::Result {
        match &self.proposal {
            Some(id) => writeln!(w, "proposal {id} staged for target {}", self.target)?,
            None => writeln!(
                w,
                "nothing staged for target {}: the sources change nothing",
                self.target
            )?,
        }
        let base = short_commit(&self.base);
        if self.result.is_some() {
            writeln!(w, "  base {base} on {}", self.branch)?;
        } else {
            writeln!(w, "  base {base} ({} not created yet)", self.branch)?;
        }
        writeln!(w, "  {}", self.changes)?;
        repositories(&self.repositories, w)?;
        if self.proposal.is_some() {
            writeln!(w, "  ready to build with `{build}`; review it with `{review}`")
        } else {
            writeln!(w, "  nothing is ready to build")
        }
    }
}

impl Render for BuildOutput {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        let action = match self.outcome {
            BuildOutcome::Published(_) => "published",
            BuildOutcome::AlreadyPublished => "already published",
        };
        writeln!(w, "{action} proposal {} for target {}", self.proposal, self.target)?;
        writeln!(w, "  base {}", short_commit(&self.base))?;
        writeln!(w, "  repository {}", self.repository)?;
        if let BuildOutcome::Published(run) = &self.outcome {
            writeln!(w, "  {}", run.changes)?;
            if !run.keep.is_empty() {
                writeln!(w, "  kept: {}", comma_separated(&run.keep))?;
            }
            if !run.initialised.is_empty() {
                writeln!(w, "  initialised {}", counted(run.initialised.len(), "file"))?;
            }
            let total = run.covered.len() + run.uncovered.len();
            write!(w, "  covered {}/{total}", run.covered.len())?;
            if !run.uncovered.is_empty() {
                write!(w, " (uncovered {})", comma_separated(&run.uncovered))?;
            }
            writeln!(w, ", written {}", counted(run.written.len(), "file"))?;
            writeln!(w, "  verified: {} passed", counted(run.checks.len(), "check"))?;
            writeln!(w, "  candidate {}", run.candidate)?;
        }
        writeln!(w, "  result branch {} at {}", self.branch, self.result)?;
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

impl Render for Reviewed {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        match self {
            Self::Published(review) => review.render(w),
            Self::Asked { revision, question } => asked(revision.as_deref(), question, w),
        }
    }
}

impl Render for Review {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        let published = self.published();
        writeln!(
            w,
            "published breakdown {} ({})",
            short_revision(published.revision()),
            self.breakdown()
        )?;
        writeln!(w, "  board {}", published.project())?;
        writeln!(w, "  issues in {}", published.repository())?;
        if published.public_issues() {
            writeln!(w, "  the issues are public: anyone can read them")?;
        }
        for item in published.items() {
            writeln!(w, "  {item}")?;
        }
        if !published.flagged().is_empty() {
            writeln!(
                w,
                "  flagged, left for you to reconcile: {}",
                comma_separated(published.flagged())
            )?;
        }
        for separation in published.separated() {
            write!(
                w,
                "  {} names other work now: {} left as it is",
                separation.record(),
                separation.original()
            )?;
            if separation.new_work().is_empty() {
                writeln!(w, "; no item names it now")?;
            } else {
                writeln!(w, "; new work in {}", comma_separated(separation.new_work()))?;
            }
        }
        if !published.uncovered().is_empty() {
            writeln!(w, "  uncovered by any item: {}", published.uncovered())?;
        }
        let mut affected = self.trace().affected().peekable();
        if affected.peek().is_some() {
            writeln!(w, "  affected issues:")?;
            for traced in affected {
                writeln!(w, "    {traced}")?;
            }
        }
        Ok(())
    }
}

// A question in place of a drafted or refined revision; `revision`, when
// one is saved, still stands.
fn asked(revision: Option<&str>, question: &Question, w: &mut dyn fmt::Write) -> fmt::Result {
    let (obstacle, next) = match question.ask() {
        Ask::Clarify => (
            "the feedback is unclear",
            "run `emery roadmap --feedback` again with clearer, self-contained feedback",
        ),
        Ask::Specify => (
            "the feedback would change a requirement or decision",
            "make that change with `emery specify`, then run `emery roadmap` on the proposal it \
             stages",
        ),
    };
    write!(w, "nothing saved or published: {obstacle}")?;
    match revision {
        Some(revision) => writeln!(w, "; breakdown {} stands", short_revision(revision))?,
        None => writeln!(w)?,
    }
    writeln!(w, "  {}", question.text())?;
    writeln!(w, "  next: {next}")
}

fn short_revision(revision: &str) -> &str {
    revision.get(..12).unwrap_or(revision)
}

fn repositories(reads: &[RepositorySource], w: &mut dyn fmt::Write) -> fmt::Result {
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
