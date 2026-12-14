//! Scripted target adapter: reads outcomes from the `script` mount.

#![cfg(target_arch = "wasm32")]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use emery_adapter::target::{Outcome, Task};
use emery_adapter::{beneath, standing, write_whole};
use emery_sdk::target::export::{self, Guest};
use test_programs::script::{CombinedScript, ScriptCall};
use test_programs::script_io::{
    append_call, claim_build_attempt, claim_verify_attempt, read_state,
};

struct Adapter;

impl Guest for Adapter {
    fn metadata(id: export::AdapterId) -> export::TargetMetadata {
        // Metadata is sync on the host poll; reading the script mount here traps on wasip3.
        let mut metadata = emery_sdk::target::metadata();
        metadata.emery_version = scripted_emery_version(&id);
        export::TargetMetadata::from(metadata)
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the generated trait is async; the scripted target answers at once"
    )]
    async fn run(
        id: export::AdapterId, workspace: String, task: export::Task,
    ) -> Result<export::Outcome, export::Error> {
        dispatch(&id, &workspace, task)
    }
}

fn scripted_emery_version(id: &str) -> Option<String> {
    (id == "acme:builderv100").then(|| "100.0.0".to_owned())
}

// Writes `files` whole beneath `workspace`, returning each path written.
fn write(workspace: &str, files: &BTreeMap<String, String>) -> Vec<String> {
    let root = Path::new(workspace);
    files
        .iter()
        .map(|(path, contents)| {
            let file = beneath(path).expect("a writable fixture path");
            let found = standing(root, &file).expect("no symbolic links");
            write_whole(root, &file, found, contents.as_bytes()).expect("scripted write");
            file
        })
        .collect()
}

// Each file and link beneath `dir`, relative to `root` and sorted; a
// worktree's `.git` is version control's, not the tree's.
fn held(root: &Path, dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else { return files };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_name() == ".git" {
            continue;
        }
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => files.extend(held(root, &path)),
            Ok(_) => files.push(path.strip_prefix(root).unwrap_or(&path).display().to_string()),
            Err(_) => {}
        }
    }
    files.sort();
    files
}

fn dispatch(
    id: &str, workspace: &str, task: export::Task,
) -> Result<export::Outcome, export::Error> {
    let combined = read_state::<CombinedScript>();
    let task = Task::from(task);
    let attempt = match &task {
        Task::Init => {
            append_call(&ScriptCall::TargetInit {
                id: id.to_owned(),
                workspace: workspace.to_owned(),
            });
            0
        }
        Task::Build { assignment, failures } => {
            append_call(&ScriptCall::TargetBuild {
                id: id.to_owned(),
                workspace: workspace.to_owned(),
                assignment: Box::new(assignment.clone()),
                failures: failures.clone(),
                held: held(Path::new(workspace), Path::new(workspace)),
            });
            claim_build_attempt()
        }
        Task::Verify(assignment) => {
            append_call(&ScriptCall::TargetVerify {
                id: id.to_owned(),
                workspace: workspace.to_owned(),
                assignment: Box::new(assignment.clone()),
            });
            claim_verify_attempt()
        }
    };

    Ok(match combined.target.run_at(&task, attempt)? {
        Outcome::Initialised => export::Outcome::Initialised,
        Outcome::Built(mut report) => {
            if !combined.target.writes.is_empty() {
                report.written = write(workspace, &combined.target.writes);
            }
            export::Outcome::Built(report.into())
        }
        Outcome::Verified(verdict) => {
            write(workspace, &combined.target.verify_writes);
            export::Outcome::Verified(verdict.into())
        }
    })
}

emery_sdk::target::export::export!(Adapter with_types_in emery_sdk::target::export);
