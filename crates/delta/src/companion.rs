use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result, bail, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Deserialize;
use tokio::process::Command;
use uuid::Uuid;

use crate::delta::{Delivery, Delta, Status, Watch};
use crate::outbox::{Outbox, Review};

#[derive(Parser)]
#[command(version, about = "Record a local Emery amendment review in an existing Delta thread")]
struct Args {
    /// Destination thread ID or share link. Never creates or shares a thread.
    #[arg(long, global = true)]
    thread: Option<String>,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Read the staged amendment and record it in an idle thread.
    Show {
        document: Document,
        /// Attached checkout root. Required if the thread has multiple checkouts.
        #[arg(long)]
        checkout: Option<PathBuf>,
    },
    /// Deliver a pending review without invoking Emery or starting a turn.
    Resume,
}

#[derive(Clone, ValueEnum)]
enum Document {
    Amendment,
}

pub async fn run() -> Result<ExitCode> {
    let args = Args::parse();
    let thread = args.thread.context("--thread is required")?;
    Delta::check_contract().await?;
    let id = Uuid::new_v4().to_string();
    let status = Status::get(&thread, &id).await?;
    let outbox = Outbox::open(&status.thread_id)?;
    let pending = outbox.pending()?;
    let (binding, producer) = match args.action {
        Action::Show { checkout, .. } => {
            ensure!(
                pending.is_none(),
                "a review is pending; run `emery-delta resume --thread <thread>`"
            );
            (status.checkout(checkout.as_deref())?, id)
        }
        Action::Resume => {
            let Some(saved) = &pending else {
                return Ok(ExitCode::SUCCESS);
            };
            if !status.contains(&saved.checkout)? {
                outbox.clear()?;
                bail!("saved checkout is no longer bound to this worktree; review was not resent");
            }
            (saved.checkout.clone(), saved.external_id.clone())
        }
    };

    let delta = Delta::new(&thread, &status.thread_id, &producer);
    let resuming = pending.is_some();
    let mut watch = Watch::open(&delta, &binding.reference, resuming).await?;
    let saved = if let Some(saved) = pending {
        saved
    } else {
        let (exit, text) = watch
            .guard(async {
                ensure!(
                    delta.contains(&binding).await?,
                    "selected checkout is no longer bound to this worktree"
                );
                review(&binding.directory).await
            })
            .await?;
        let saved = Review::new(producer.clone(), binding.clone(), exit, &text)?;
        outbox.save(&saved)?;
        saved
    };
    let bound = watch
        .guard(delta.contains(&binding))
        .await
        .context("delivery paused; run `emery-delta resume --thread <thread>`")?;
    if !bound {
        outbox.clear()?;
        bail!("selected checkout is no longer bound to this worktree; review was not sent");
    }
    let delivery = delta
        .append(&saved.line)
        .await
        .context("unconfirmed delivery; run `emery-delta resume --thread <thread>`")?;
    outbox.clear()?;
    match delivery {
        Delivery::Confirmed => Ok(ExitCode::from(saved.exit)),
        Delivery::Refused(reason) => bail!("Delta refused the review: {reason}"),
    }
}

#[derive(Deserialize)]
struct Amendment {
    body: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Refusal {
    error: String,
    message: String,
    hint: Option<String>,
    exit_code: u8,
}

async fn review(cwd: &Path) -> Result<(u8, String)> {
    let result = Command::new("emery")
        .current_dir(cwd)
        .args(["show", "amendment", "--format", "json"])
        .kill_on_drop(true)
        .output()
        .await
        .context("running emery show amendment")?;
    if result.status.success() {
        let amendment: Amendment =
            serde_json::from_slice(&result.stdout).context("invalid Emery review envelope")?;
        return Ok((0, amendment.body));
    }
    let stderr = String::from_utf8_lossy(&result.stderr);
    let refusal: Refusal = stderr
        .match_indices('{')
        .rev()
        .filter(|&(i, _)| i == 0 || stderr.as_bytes()[i - 1] == b'\n')
        .find_map(|(i, _)| {
            Refusal::deserialize(&mut serde_json::Deserializer::from_str(&stderr[i..])).ok()
        })
        .context(
            "Emery failed without a recovery envelope; run the command locally for diagnostics",
        )?;
    ensure!(
        (1..=5).contains(&refusal.exit_code)
            && Some(i32::from(refusal.exit_code)) == result.status.code(),
        "Emery failure envelope disagrees with process status"
    );
    let mut text = format!("error[{}]: {}", refusal.error, refusal.message);
    if let Some(hint) = refusal.hint {
        text.push_str("\n  hint: ");
        text.push_str(&hint);
    }
    Ok((refusal.exit_code, text))
}
