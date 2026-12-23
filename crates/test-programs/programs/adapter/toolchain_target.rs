//! Target adapter that runs programs of its toolchain through the host at every call, and reports each run.
//!
//! An init tries one program, which the host refuses. A build runs
//! programs that exit with a code and output, see its metadata grant, write
//! the lent tree, overflow the output cap, outrun their time bound, read the
//! project outside the lend, and list their environment; then it asks for
//! a grant the sandbox refuses, one at a time. A verification runs one
//! program and passes every check with its exit. Each call puts its report
//! to the model as one turn.

#![cfg(target_arch = "wasm32")]

use std::time::Duration;

use emery_sdk::spec::Specification;
use emery_sdk::target::{
    Assignment, BuildContext, Command, Grant, Metadata, Outcome, Report, TargetAdapter, Task,
};
use emery_sdk::{Error, server_error};
use omnia_sdk::model::{Message, Request, Role};
use test_programs::script::passing;
use test_programs::toolchain::{GRANTED, WITHHELD, line};

struct Adapter;

impl TargetAdapter for Adapter {
    fn metadata() -> Metadata {
        Metadata {
            grants: vec![Grant::new().env([GRANTED])],
        }
    }

    async fn run(task: Task) -> Result<Outcome, Error> {
        match task {
            Task::Init(ctx) => {
                // the init holds no build context, so it borrows one to ask
                let borrowed = BuildContext::new(ctx.adapter_id, ctx.workspace, empty());
                let ran = borrowed.run(&Command::new("true")).await;
                reported(&["task init".to_owned(), line("init", &ran)]).await?;
                Ok(Outcome::Initialised)
            }
            Task::Build(ctx) => {
                let mut lines = vec!["task build".to_owned()];
                lines.push(line("exit", &ctx.run(&sh("printf out; printf err >&2; exit 3")).await));
                lines.push(line("granted", &ctx.run(&sh("printf %s \"$PROBE_GRANTED\"")).await));
                let wrote = ctx.run(&sh("mkdir -p probe && printf ran > probe/ran.txt")).await;
                lines.push(line("write", &wrote));
                lines.push(format!(
                    "read back: {:?}",
                    std::fs::read_to_string(format!("{}/probe/ran.txt", ctx.workspace))
                        .map_err(|err| err.kind())
                ));
                let long = sh("yes a | head -c 16777212; printf keptlost");
                lines.push(match ctx.run(&long).await {
                    Ok(exit) => format!(
                        "bounded: {} bytes, truncated {}, ends at capture limit {}",
                        exit.stdout.len(),
                        exit.truncated,
                        exit.stdout.ends_with("kept")
                    ),
                    Err(error) => format!("bounded: refused {}", error.code()),
                });
                let binary =
                    sh(r"head -c 32768 /dev/zero | LC_ALL=C tr '\000' '\377' >&2; printf ! >&2");
                lines.push(match ctx.run(&binary).await {
                    Ok(exit) => format!(
                        "binary: {} bytes, truncated {}, kept end {}",
                        exit.stderr.len(),
                        exit.truncated,
                        exit.stderr.ends_with('!')
                    ),
                    Err(error) => format!("binary: refused {}", error.code()),
                });
                let slow = sh("sleep 5").timeout(Duration::from_millis(200));
                lines.push(line("slow", &ctx.run(&slow).await));
                lines.push(project("project", &ctx.run(&project_read()).await));
                lines.push(match ctx.run(&Command::new("env")).await {
                    Ok(exit) => {
                        let seen: Vec<&str> = exit
                            .stdout
                            .lines()
                            .filter_map(|pair| pair.split_once('=').map(|(name, _)| name))
                            .filter(|name| WITHHELD.iter().any(|held| name.starts_with(held)))
                            .collect();
                        format!("withheld seen: {seen:?}")
                    }
                    Err(error) => format!("withheld: refused {}", error.code()),
                });

                // grants the sandbox refuses, and a time bound out of range
                for (label, grant) in [
                    ("credential store", Grant::new().read(["~/.ssh"])),
                    ("sandbox variable", Grant::new().env([("HOME", "/")])),
                    ("loader variable", Grant::new().env([("LD_PRELOAD", "x")])),
                    ("repository variable", Grant::new().env([("GIT_DIR", "x")])),
                    ("model credential", Grant::new().env([("CURSOR_API_KEY", "x")])),
                    ("provider credential", Grant::new().env([("ANTHROPIC_API_KEY", "x")])),
                    ("worker setting", Grant::new().env([("NODE_EXTRA_CA_CERTS", "x")])),
                    ("shared setting", Grant::new().env([("SSL_CERT_DIR", "x")])),
                    ("GitHub credential", Grant::new().env([("GITHUB_TOKEN", "x")])),
                ] {
                    let asked = ctx.clone().with_grants(vec![grant]);
                    lines.push(line(label, &asked.run(&Command::new("true")).await));
                }
                let unbounded = Command::new("true").timeout(Duration::ZERO);
                lines.push(line("no time", &ctx.run(&unbounded).await));

                reported(&lines).await?;
                Ok(Outcome::Built(Report {
                    covered: ctx.assignment.obligations().map(str::to_owned).collect(),
                    written: vec!["probe/ran.txt".to_owned()],
                }))
            }
            Task::Verify(ctx) => {
                let verified = ctx.run(&sh("printf verified")).await;
                let lines = [
                    "task verify".to_owned(),
                    line("verify", &verified),
                    project("project", &ctx.run(&project_read()).await),
                ];
                reported(&lines).await?;
                let mut verdict = passing(&ctx.assignment);
                for check in &mut verdict.checks {
                    "sh -c 'printf verified'".clone_into(&mut check.command);
                    check.output = line("verify", &verified);
                }
                Ok(Outcome::Verified(verdict))
            }
        }
    }
}

fn sh(script: &str) -> Command {
    Command::new("sh").args(["-c", script])
}

// Reads the project's own `emery.toml`, four directories above a working
// copy under `.emery/vcs/worktrees/`.
fn project_read() -> Command {
    Command::new("cat").args(["../../../../emery.toml"])
}

// Whether the program could read what it ran over: the kernel refuses the
// read, so it exits with a failure, whatever text its platform prints.
fn project(label: &str, ran: &Result<emery_sdk::target::Exit, Error>) -> String {
    match ran {
        Ok(exit) if exit.success() => format!("{label}: read"),
        Ok(_) => format!("{label}: unread"),
        Err(error) => format!("{label}: refused {}", error.code()),
    }
}

fn empty() -> Assignment {
    Assignment {
        proposal: String::new(),
        base: String::new(),
        operations: Vec::new(),
        keep: Vec::new(),
        specification: Specification::default(),
    }
}

// Puts the report to the model as one turn.
async fn reported(lines: &[String]) -> Result<(), Error> {
    Request::builder()
        .messages(vec![Message {
            role: Role::User,
            content: lines.join("\n"),
        }])
        .build()
        .complete()
        .await?
        .map_err(|exhausted| server_error!("{exhausted:?}"))?;
    Ok(())
}

emery_sdk::export_target!(Adapter);
