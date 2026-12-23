//! Runs a program of the adapter's toolchain in the tree lent to a build or a
//! verification, through the host's `emery:toolchain` runner.

use std::time::Duration;

use omnia_sdk::Error;
use serde::{Deserialize, Serialize};

use super::Grant;

/// One program of the adapter's toolchain to run in the lent tree, and its time bound.
///
/// [`BuildContext::run`](super::BuildContext::run) and
/// [`VerifyContext::run`](super::VerifyContext::run) run it. The program
/// works in the root of the lent tree and reaches beyond it only what the
/// context's grants open.
///
/// # Examples
///
/// ```
/// use std::time::Duration;
///
/// use emery_sdk::target::Command;
///
/// let test =
///     Command::new("cargo").args(["test", "--workspace"]).timeout(Duration::from_secs(600));
/// assert_eq!(test.program, "cargo");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Command {
    /// The program: a bare name, found on the host's `PATH`, or a path.
    pub program: String,
    /// The arguments it is given.
    #[serde(default)]
    pub args: Vec<String>,
    /// How long it may run before it is killed with everything it forked:
    /// more than nothing, at most an hour. Ten minutes by default.
    #[serde(default = "Command::default_timeout", with = "millis")]
    pub timeout: Duration,
}

impl Command {
    /// Returns a command running `program` with no arguments and the default timeout.
    #[must_use]
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            timeout: Self::default_timeout(),
        }
    }

    /// Appends `args` to [`args`](field@Self::args).
    #[must_use]
    pub fn args(mut self, args: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Returns the command with [`timeout`](field@Self::timeout) set.
    #[must_use]
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    const fn default_timeout() -> Duration {
        Duration::from_secs(600)
    }
}

/// How a program ended, and the tail of each captured stream.
///
/// The sandbox captures the first 16 MiB of each stream and discards the
/// rest. The host returns up to the last `64 KiB` of each capture as UTF-8.
/// It replaces invalid sequences and keeps the text within the same limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Exit {
    /// Its exit code, `None` when a signal ended it.
    pub code: Option<i32>,
    /// The tail of the captured standard output.
    pub stdout: String,
    /// The tail of the captured standard error.
    pub stderr: String,
    /// Whether either stream was cut.
    pub truncated: bool,
}

impl Exit {
    /// Returns whether the program exited with code `0`.
    #[must_use]
    pub const fn success(&self) -> bool {
        matches!(self.code, Some(0))
    }
}

// A command refusal is not an upstream model failure. A server error
// crosses the adapter boundary as one and can repeat the entire task.
pub async fn run(grants: &[Grant], command: &Command) -> Result<Exit, Error> {
    let grant = Grant::checked_union(grants)
        .map_err(|detail| Error::bad_request("invalid", detail))?
        .unwrap_or_default();
    let timeout_ms = u32::try_from(command.timeout.as_millis()).unwrap_or(u32::MAX);
    host::run(command, grant, timeout_ms).await
}

mod millis {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(timeout: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u128(timeout.as_millis())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
        u64::deserialize(deserializer).map(Duration::from_millis)
    }
}

#[cfg(target_arch = "wasm32")]
mod host {
    use omnia_sdk::Error;
    use omnia_sdk::model::WorkerGrant;

    use super::{Command, Exit};

    mod generated {
        #![allow(
            missing_docs,
            unsafe_code,
            clippy::pedantic,
            clippy::nursery,
            reason = "wit-bindgen generated bindings are not hand-maintained; the generated code cannot carry this workspace's lint posture"
        )]

        wit_bindgen::generate!({
            world: "emery:toolchain/imports",
            path: "../../wit/toolchain",
            generate_all,
        });
    }

    use generated::emery::toolchain::runner;

    pub async fn run(
        command: &Command, grant: WorkerGrant, timeout_ms: u32,
    ) -> Result<Exit, Error> {
        let exit = runner::run(runner::Command {
            program: command.program.clone(),
            args: command.args.clone(),
            grant: runner::Grant {
                egress: grant.egress,
                read: grant.read,
                env: grant.env,
            },
            timeout_ms,
        })
        .await
        .map_err(|error| {
            let (code, detail) = match error {
                runner::Error::Denied(detail) => ("denied", detail),
                runner::Error::Invalid(detail) => ("invalid", detail),
                runner::Error::TimedOut(detail) => ("timed-out", detail),
                runner::Error::Unavailable(detail) => ("unavailable", detail),
                runner::Error::Other(detail) => ("other", detail),
            };
            Error::bad_request(code, format!("running `{}`: {detail}", command.program))
        })?;
        Ok(Exit {
            code: exit.code,
            stdout: exit.stdout,
            stderr: exit.stderr,
            truncated: exit.truncated,
        })
    }
}

// Stands in for the host import off `wasm32`, where it is not linked.
#[cfg(not(target_arch = "wasm32"))]
mod host {
    use omnia_sdk::Error;
    use omnia_sdk::model::WorkerGrant;

    use super::{Command, Exit};

    #[expect(clippy::unused_async, reason = "the signature of the wasm32 import it stands in for")]
    pub async fn run(_: &Command, _: WorkerGrant, _: u32) -> Result<Exit, Error> {
        unreachable!("the toolchain runs only from wasm32 guests")
    }
}
