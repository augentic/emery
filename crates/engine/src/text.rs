//! Renders verb outputs as `--format text` stdout.

use std::fmt;

use omnia_sdk::command::Render;

use crate::build::BuildOutput;
use crate::show::ShowOutput;
use crate::specify::{RepositorySource, SpecifyOutput};

impl Render for SpecifyOutput {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        self.render_with_review(w, "emery show amendment")
    }
}

impl SpecifyOutput {
    /// Renders the run summary, naming `review` if there is a staged proposal.
    ///
    /// # Errors
    ///
    /// Returns [`fmt::Error`] if writing the summary fails.
    pub fn render_with_review(&self, w: &mut dyn fmt::Write, review: &str) -> fmt::Result {
        match &self.proposal {
            Some(id) => writeln!(w, "proposal {id} staged for target {}", self.target)?,
            None => writeln!(
                w,
                "nothing staged for target {}: the sources change nothing",
                self.target
            )?,
        }
        match (&self.base, &self.result) {
            (Some(base), Some(_)) => {
                writeln!(w, "  base {} on {}", short_commit(base), self.branch)?;
            }
            (Some(base), None) => {
                writeln!(w, "  base {} ({} not created yet)", short_commit(base), self.branch)?;
            }
            (None, _) => writeln!(w, "  base: none, a new target")?,
        }
        writeln!(w, "  {}", self.changes)?;
        repositories(&self.repositories, w)?;
        if self.proposal.is_some() {
            writeln!(w, "  `{review}` reviews it")
        } else {
            writeln!(w, "  nothing is ready to build")
        }
    }
}

impl Render for BuildOutput {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        writeln!(w, "built and verified proposal {} for target {}", self.proposal, self.target)?;
        match &self.base {
            Some(base) => writeln!(w, "  base {}", short_commit(base))?,
            None => writeln!(w, "  base: none, a new target")?,
        }
        if self.repository != "." {
            writeln!(w, "  repository {}", self.repository)?;
        }
        writeln!(w, "  {}", self.changes)?;
        if !self.keep.is_empty() {
            writeln!(w, "  kept: {}", comma_separated(&self.keep))?;
        }
        if !self.initialised.is_empty() {
            writeln!(w, "  initialised {}", counted(self.initialised.len(), "file"))?;
        }
        let total = self.covered.len() + self.uncovered.len();
        write!(w, "  covered {}/{total}", self.covered.len())?;
        if !self.uncovered.is_empty() {
            write!(w, " (uncovered {})", comma_separated(&self.uncovered))?;
        }
        writeln!(w, ", written {}", counted(self.written.len(), "file"))?;
        writeln!(w, "  verified: {} passed", counted(self.checks.len(), "check"))?;
        writeln!(w, "  candidate {}, not published", short_commit(&self.candidate))?;
        match &self.result {
            Some(tip) => writeln!(
                w,
                "  result branch {} not moved: it stays at {}",
                self.branch,
                short_commit(tip)
            ),
            None => writeln!(w, "  result branch {} not created", self.branch),
        }
    }
}

impl Render for ShowOutput {
    fn render(&self, w: &mut dyn fmt::Write) -> fmt::Result {
        // write the document body alone so the Markdown can be piped directly
        w.write_str(&self.body)
    }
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
