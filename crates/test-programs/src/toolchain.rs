//! What the toolchain probe adapter runs through the host's runner, and how it reports each run.
//!
//! Each attempt is one line of the report the probe puts to the model: a
//! run's exit code and output, or the code of the refusal, so the host
//! suite holds the report whole.

use emery_sdk::Error;
use emery_sdk::target::Exit;

/// The variable the probe's metadata grants, and the value it sets.
pub const GRANTED: (&str, &str) = ("PROBE_GRANTED", "granted");

/// The prefixes and names of host variables no program may see.
pub const WITHHELD: [&str; 6] =
    ["EMERY_", "CURSOR_", "GENAI_", "GIT_", "OPENAI_API_KEY", "RUST_LOG"];

/// The report line for the attempt `label`: its exit, or the code of its refusal.
#[must_use]
pub fn line(label: &str, ran: &Result<Exit, Error>) -> String {
    match ran {
        Ok(exit) => format!(
            "{label}: exit {code:?} stdout {stdout:?} stderr {stderr:?} truncated {truncated}",
            code = exit.code,
            stdout = exit.stdout,
            stderr = exit.stderr,
            truncated = exit.truncated,
        ),
        Err(error) => format!("{label}: refused {}", error.code()),
    }
}
