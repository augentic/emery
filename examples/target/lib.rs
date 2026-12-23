//! Minimal example target adapter.
//!
//! Initialises the workspace with `build/README.md`, then builds each
//! assignment and verifies it through [`emery_sdk::target`]. Its Markdown
//! layout serves no requests, so its code skips each replay, naming why, and
//! leaves every other check to the model's reading.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::Path;

use emery_sdk::target::{Decided, InitContext, Outcome, TargetAdapter, Task, VerifyContext};
use emery_sdk::{Doc, Error, server_error};

/// The adapter implementation.
pub struct Adapter;

impl TargetAdapter for Adapter {
    async fn run(task: Task) -> Result<Outcome, Error> {
        match task {
            Task::Init(ctx) => init(&ctx).map(|()| Outcome::Initialised),
            Task::Build(ctx) => {
                emery_sdk::target::build(&ctx, PROSE, |_| Ok(Vec::new())).await.map(Outcome::Built)
            }
            Task::Verify(ctx) => {
                emery_sdk::target::verify(&ctx, PROSE, unreplayed(&ctx), |_| Ok(Vec::new()))
                    .await
                    .map(Outcome::Verified)
            }
        }
    }
}

// Each replay the assignment needs, skipped: Markdown cannot answer a
// request or take a message.
fn unreplayed(ctx: &VerifyContext) -> Decided {
    ctx.replays().iter().fold(Decided::new(), |decided, replay| {
        decided.skipped(
            &replay.contract.id,
            "replay not run",
            "the Markdown layout serves no requests and takes no messages",
        )
    })
}

/// The build prompt and the verify prompt embedded in the adapter.
pub static PROSE: &[Doc] = emery_sdk::prose!["prose/build.md", "prose/verify.md"];

// The layout's one root file, scaffolded when a new target is initialised
// and found by every build.
const FILES: &[(&str, &str)] = &[(
    "build/README.md",
    "# Build\n\nAn `index.md` naming the requirements the tree implements, and one file per \
     requirement.\n",
)];

// Scaffolds each file of the layout the tree lacks; one the tree holds stands.
fn init(ctx: &InitContext) -> Result<(), Error> {
    let root = Path::new(&ctx.workspace);
    for (path, content) in FILES {
        let file = root.join(path);
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir).map_err(|err| {
                server_error!("scaffolding `{path}`: creating its directory: {err}")
            })?;
        }
        match OpenOptions::new().write(true).create_new(true).open(&file) {
            Ok(mut file) => file
                .write_all(content.as_bytes())
                .map_err(|err| server_error!("scaffolding `{path}`: {err}"))?,
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(server_error!("scaffolding `{path}`: {err}")),
        }
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
emery_sdk::export_target!(Adapter);
