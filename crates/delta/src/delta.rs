use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command};

const SOURCE: &str = "emery-delta";

pub struct Delta<'a> {
    selector: &'a str,
    thread: &'a str,
    id: &'a str,
}

pub enum Delivery {
    Confirmed,
    Refused(String),
}

impl<'a> Delta<'a> {
    pub const fn new(selector: &'a str, thread: &'a str, id: &'a str) -> Self {
        Self { selector, thread, id }
    }

    fn command(&self, verb: &str) -> Command {
        let mut command = Command::new("delta");
        command.args([
            "--json",
            "thread",
            verb,
            "--source",
            SOURCE,
            "--external-id",
            self.id,
            "--",
            self.selector,
        ]);
        command.kill_on_drop(true);
        command
    }

    pub async fn check_contract() -> Result<()> {
        let output = Command::new("delta")
            .args(["--json", "thread", "contract"])
            .output()
            .await
            .context("running Delta CLI")?;
        let contract = response("contract", &output)?;
        ensure!(
            contract["operation"] == "contract"
                && contract["min"].as_u64().is_some_and(|min| min <= 8)
                && contract["max"].as_u64().is_some_and(|max| max >= 8),
            "the installed Delta CLI must support recording contract 8"
        );
        Ok(())
    }

    pub async fn check_binding(&self, binding: &Binding) -> Result<()> {
        let status = Status::get(self.selector, self.id).await?;
        ensure!(
            status.thread_id == self.thread && status.contains(binding)?,
            "selected checkout is no longer bound to this worktree in the destination thread"
        );
        Ok(())
    }

    pub async fn append(&self, line: &str) -> Result<Delivery> {
        let mut command = self.command("append");
        let mut child =
            command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let mut stdin = child.stdin.take().context("missing append stdin")?;
        let (write, output) = tokio::join!(
            async move { stdin.write_all(line.as_bytes()).await },
            child.wait_with_output()
        );
        let output = output?;
        if !output.status.success()
            && let Ok(envelope) = serde_json::from_slice::<Value>(&output.stdout)
            && envelope["error"]["retryable"] == false
            && let (Some(code), Some(message)) =
                (envelope["error"]["code"].as_str(), envelope["error"]["message"].as_str())
        {
            return Ok(Delivery::Refused(format!("{code}: {message}")));
        }
        let receipt = response("append", &output)?;
        write?;
        ensure!(
            receipt["operation"] == "appended"
                && receipt["thread_id"] == self.thread
                && receipt["sequence"] == 1
                && receipt.get("turn_sequence") == Some(&Value::Null)
                && receipt["duplicate"].is_boolean()
                && receipt["version"].as_str().is_some_and(|version| !version.is_empty())
                && receipt["next_sequence"] == 2,
            "invalid Delta acknowledgment; review retained for resume"
        );
        match receipt["disposition"].as_str() {
            Some("recorded" | "duplicate") => Ok(Delivery::Confirmed),
            Some("fenced") => Ok(Delivery::Refused("Delta fenced this review".to_owned())),
            _ => bail!("unknown Delta acknowledgment; review retained for resume"),
        }
    }
}

fn response(verb: &str, output: &std::process::Output) -> Result<Value> {
    if !output.status.success() {
        if let Ok(value) = serde_json::from_slice::<Value>(&output.stdout)
            && let Some(message) = value["error"]["message"].as_str()
        {
            bail!("delta thread {verb}: {message}");
        }
        bail!(
            "delta thread {verb} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    serde_json::from_slice(&output.stdout)
        .with_context(|| format!("invalid delta thread {verb} response"))
}

#[derive(Deserialize)]
pub struct Status {
    pub thread_id: String,
    worktrees: Worktrees,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Worktrees {
    Available { items: Vec<Tree> },
    Unavailable,
}

#[derive(Deserialize)]
struct Tree {
    reference: String,
    checkouts: Vec<Checkout>,
}

#[derive(Deserialize)]
struct Checkout {
    directory: PathBuf,
    state: String,
    active: Option<bool>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Binding {
    pub reference: String,
    pub directory: PathBuf,
}

impl Worktrees {
    fn items(&self) -> Result<&[Tree]> {
        match self {
            Self::Available { items } => Ok(items),
            Self::Unavailable => bail!("Delta could not inspect thread checkouts"),
        }
    }
}

impl Tree {
    fn active(&self) -> impl Iterator<Item = &Checkout> {
        self.checkouts.iter().filter(|c| {
            (c.state == "attached" && c.active != Some(false))
                || (c.state == "detached" && c.active == Some(true))
        })
    }
}

impl Status {
    pub async fn get(thread: &str, id: &str) -> Result<Self> {
        let output = Delta::new(thread, thread, id).command("status").output().await?;
        let status = response("status", &output)?;
        ensure!(
            status["operation"] == "status" && status["access"]["state"] == "granted",
            "thread must already grant shared access; no thread was created or shared"
        );
        let status: Self = serde_json::from_value(status).context("invalid Delta thread status")?;
        ensure!(!status.thread_id.is_empty(), "missing Delta thread identity");
        Ok(status)
    }

    pub fn checkout(&self, selected: Option<&Path>) -> Result<Binding> {
        let items = self.worktrees.items()?;
        ensure!(
            selected.is_some() || (items.len() == 1 && items[0].active().count() == 1),
            "select one attached checkout with --checkout"
        );
        let path = selected
            .unwrap_or_else(|| Path::new("."))
            .canonicalize()
            .context("resolving checkout root")?;
        let reference = self
            .reference_at(&path)?
            .context("selected path is not a unique active checkout root in this thread")?;
        Ok(Binding {
            reference: reference.to_owned(),
            directory: path,
        })
    }

    pub fn contains(&self, binding: &Binding) -> Result<bool> {
        Ok(self.reference_at(&binding.directory)? == Some(&binding.reference))
    }

    fn reference_at(&self, path: &Path) -> Result<Option<&str>> {
        let mut matches = self.worktrees.items()?.iter().flat_map(|tree| {
            tree.active()
                .filter(|c| {
                    c.directory.is_absolute() && c.directory.canonicalize().is_ok_and(|p| p == path)
                })
                .map(|_| tree.reference.as_str())
        });
        let first = matches.next();
        Ok(first.filter(|r| !r.is_empty() && matches.next().is_none()))
    }
}

pub struct Watch<'a> {
    _child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    reference: &'a str,
}

impl<'a> Watch<'a> {
    pub async fn open(delta: &Delta<'_>, reference: &'a str, resuming: bool) -> Result<Self> {
        let mut child = delta.command("watch").stdout(Stdio::piped()).spawn()?;
        let lines = BufReader::new(child.stdout.take().context("missing watch stdout")?).lines();
        let mut watch = Self {
            _child: child,
            lines,
            reference,
        };
        let ready = watch.frame().await?;
        ensure!(
            ready["type"] == "ready"
                && ready["thread_id"] == delta.thread
                && ready["producer"]["source"] == SOURCE
                && ready["producer"]["external_id"] == delta.id,
            "Delta watch has the wrong thread or producer"
        );
        let next = &ready["producer"]["next_sequence"];
        ensure!(next == 1 || (resuming && next == 2), "unexpected producer sequence");
        let mut live = false;
        let mut idle = false;
        let mut attached = false;
        while !(live && idle && attached) {
            let frame = watch.frame().await?;
            match frame["type"].as_str() {
                Some("live") => live = true,
                Some("turn") => idle = true,
                Some("worktrees") => attached = true,
                _ => {}
            }
        }
        Ok(watch)
    }

    async fn frame(&mut self) -> Result<Value> {
        let line = self.lines.next_line().await?.context("Delta watch disconnected")?;
        let frame: Value = serde_json::from_str(&line).context("malformed Delta watch frame")?;
        if let Some(error) = frame.get("error") {
            bail!("Delta watch: {error}");
        }
        match frame["type"].as_str() {
            Some("turn") => {
                ensure!(frame["state"] == "idle", "thread is busy; wait for an idle thread");
            }
            Some("worktrees") => ensure!(
                frame["worktrees"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|i| i["reference"] == self.reference)),
                "selected worktree is no longer attached to the thread"
            ),
            _ => {}
        }
        Ok(frame)
    }

    pub async fn guard<T>(&mut self, work: impl Future<Output = Result<T>>) -> Result<T> {
        tokio::select! {
            biased;
            failure = async {
                loop { self.frame().await?; }
            } => failure,
            result = work => result,
        }
    }
}
