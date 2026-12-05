//! Renders verb outputs as `--format text` stdout.

use std::fmt;

use omnia_sdk::command::Render;

use crate::build::{BuildOutput, BuiltSlice, Candidate, ScheduledSlice};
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
        writeln!(w, "built revision {}", self.revision)?;
        build_plan(self, w)?;
        let mut over = self.schedule.iter().filter(|slice| slice.over_budget).peekable();
        if over.peek().is_some() {
            writeln!(w, "  over budget: {}", comma_separated(over.map(over_slice)))?;
        }
        if let Some(Candidate { id }) = &self.candidate {
            writeln!(
                w,
                "  proposal {id} is staged and not built; `emery show amendment` reviews it"
            )?;
        }
        writeln!(w, "  base {}", self.base)?;
        if self.repository != "." {
            writeln!(w, "  repository {}", self.repository)?;
        }
        if let Some(initialised) = &self.initialised {
            writeln!(
                w,
                "  initialised {}, {}",
                short_commit(&initialised.commit),
                counted(initialised.paths.len(), "file")
            )?;
        }
        if !self.resumed.is_empty() {
            writeln!(w, "  resumed: {}", comma_separated(&self.resumed))?;
        }
        for verified in &self.verified {
            let wave = verified.wave;
            write!(
                w,
                "  wave {wave}: {} verified at {}",
                counted(verified.slices.len(), "slice"),
                short_commit(&verified.head)
            )?;
            // `repaired` when verification modified files outside `ours` rules;
            // `sealed` when it left only regenerated `ours` paths (lockfiles).
            if self.repaired.contains(&wave) {
                w.write_str(", repaired")?;
            } else if self.sealed.iter().any(|seal| seal.wave == wave) {
                w.write_str(", sealed")?;
            }
            writeln!(w)?;
            for id in &verified.slices {
                match self.slices.iter().find(|slice| slice.id == *id && slice.wave == wave) {
                    Some(slice) => built(slice, w)?,
                    None => writeln!(w, "    {id}: staged by an earlier run, not built again")?,
                }
            }
        }
        writeln!(w, "  result branch {} at {}", self.branch, self.head)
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

fn build_plan(output: &BuildOutput, w: &mut dyn fmt::Write) -> fmt::Result {
    let parts = &output.parts;
    let waves = &output.waves;
    writeln!(
        w,
        "  plan: {} in {}; budget {} ({}): {} in {}, widest {}",
        counted(parts.parts(), "part"),
        counted(parts.len(), "wave"),
        output.budget,
        output.budget_source.as_ref(),
        counted(waves.slices(), "slice"),
        counted(waves.len(), "wave"),
        waves.widest()
    )
}

fn over_slice(slice: &ScheduledSlice) -> impl fmt::Display {
    fmt::from_fn(move |f| {
        write!(
            f,
            "{} {} ({})",
            slice.id,
            slice.name,
            counted(slice.requirements.len(), "requirement")
        )
    })
}

fn built(slice: &BuiltSlice, w: &mut dyn fmt::Write) -> fmt::Result {
    let total = slice.covered.len() + slice.uncovered.len();
    write!(w, "    {} {}", slice.id, slice.name)?;
    if slice.count > 1 {
        write!(w, " ({}/{})", slice.index, slice.count)?;
    }
    write!(w, ": covered {}/{total}", slice.covered.len())?;
    if !slice.uncovered.is_empty() {
        write!(w, " (uncovered {})", comma_separated(&slice.uncovered))?;
    }
    write!(w, ", written {}", counted(slice.written.len(), "file"))?;
    match &slice.commit {
        Some(commit) => write!(w, ", merged {commit}")?,
        None => write!(w, ", nothing to merge")?,
    }
    if !slice.resolved.is_empty() {
        write!(w, ", resolved ({})", comma_separated(&slice.resolved))?;
    }
    writeln!(w)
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
