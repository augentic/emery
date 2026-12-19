//! Verifies CLI argument parsing, help output, and shell completions.

#![cfg(not(target_arch = "wasm32"))]

mod support;
#[path = "support/verbs.rs"]
mod verbs;

use omnia_sdk::command::USAGE_EXIT;
use support::provider::{Provider, cli};
use support::{cli_ok, fail};

// The target naming the project checkout as the repository the revision lives in.
const PROJECT_CONFIG: &str = "tests/build/project.toml";
// A target naming no repository: absent, a new target, until the first seal.
const CREATED_CONFIG: &str = "tests/build/created.toml";
use verbs::verbs;

// A usage error exits `USAGE_EXIT`, so exit 2 always means a `NotFound` envelope.
#[tokio::test]
async fn route_budget() {
    let provider = Provider::idle();

    for removed in [
        &["emery", "init"][..],
        &["emery", "plan", "status"][..],
        &["emery", "plan", "author"][..],
        &["emery", "plan", "refine"][..],
        &["emery", "plan", "execute"][..],
        &["emery", "plan", "archive"][..],
        &["emery", "slice", "list"][..],
        &["emery", "slice", "validate"][..],
        &["emery", "source", "survey"][..],
        &["emery", "source", "extract"][..],
        &["emery", "source", "resolve"][..],
        &["emery", "target", "resolve"][..],
        &["emery", "system", "survey"][..],
        &["emery", "system", "plan"][..],
        &["emery", "system", "review"][..],
        &["emery", "system", "status"][..],
        &["emery", "adapter", "add"][..],
        &["emery", "adapter", "upgrade"][..],
        &["emery", "archive", "prune"][..],
        &["emery", "journal", "show"][..],
        &["emery", "debt"][..],
    ] {
        assert_eq!(cli(&provider, removed).await.exit, USAGE_EXIT, "{removed:?}");
    }

    let help = cli(&provider, &["emery", "--help"]).await;
    assert_eq!(help.exit, 0);
    let help = String::from_utf8_lossy(&help.stdout);
    assert_eq!(verbs(&help), ["build", "completions", "help", "show", "specify"]);
    for gone in ["init", "plan", "slice", "system", "journal", "debt", "adapter", "apply", "amend"]
    {
        assert!(
            !help.lines().any(|line| line.trim_start().starts_with(gone)),
            "help must not list `{gone}`: {help}"
        );
    }
}

// The CWD move is hermetic under nextest's process-per-test isolation.
#[tokio::test]
async fn no_sources() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    std::env::set_current_dir(dir.path()).expect("enter empty project");
    let provider = Provider::idle();

    let response = cli(&provider, &["emery", "specify"]).await;
    assert_eq!(response.exit, 1);
    let stderr = String::from_utf8_lossy(&response.stderr);
    assert!(stderr.contains("no sources"), "{stderr}");

    fail(&provider, &["emery", "specify"], 1, "specify-source-required").await;
}

// A bare `--config` names the project-relative `emery.toml` explicitly, so a
// missing file is a read error, never a discovery miss.
#[tokio::test]
async fn default_config() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    std::env::set_current_dir(dir.path()).expect("enter empty project");
    let provider = Provider::idle();

    let envelope = fail(&provider, &["emery", "specify", "--config"], 3, "server_error").await;
    assert!(
        envelope["message"].as_str().is_some_and(|message| message.contains("emery.toml")),
        "{envelope}"
    );
}

// A repeated key is refused whichever carrier repeats it.
#[tokio::test]
async fn duplicate() {
    let provider = Provider::idle();
    for argv in [
        &["emery", "specify", "acme:docs@1.0.0", "acme:docs@1.0.0"][..],
        &["emery", "specify", "acme:docs@1.0.0", "--description", "acme:docs@1.0.0=inline text"][..],
    ] {
        fail(&provider, argv, 1, "bad_request").await;
    }
}

#[tokio::test]
async fn bad_description() {
    let provider = Provider::idle();
    fail(&provider, &["emery", "specify", "--description", "no-equals"], 1, "bad_request").await;
}

// Superseded spellings are gone from the grammar, not aliased: the
// amendment and seal verbs and their flags, the slice build's `--budget` and
// `--jobs`, and the plan and schedule views among them; a `[target] budget`
// is no key of the file.
#[tokio::test]
async fn old_flags() {
    let provider = Provider::idle();
    for argv in [
        &["emery", "amend"][..],
        &["emery", "apply"][..],
        &["emery", "specify", "--apply"][..],
        &["emery", "specify", "--fresh"][..],
        &["emery", "show", "plan"][..],
        &["emery", "show", "schedule"][..],
        &["emery", "build", "--budget", "1"][..],
        &["emery", "build", "--jobs", "1"][..],
        &["emery", "specify", "--sources", "emery.toml"][..],
        &["emery", "specify", "--value", "intent=text"][..],
        &["emery", "build", "acme:builder@1.0.0", "--budget", "4"][..],
        &["emery", "build", "acme:builder@1.0.0", "-b", "4"][..],
        &["emery", "build", "acme:builder@1.0.0", "--jobs", "2"][..],
        &["emery", "build", "acme:builder@1.0.0", "-j", "2"][..],
        &["emery", "show", "schedule", "--config", PROJECT_CONFIG][..],
        &["emery", "show", "plan", "--config", PROJECT_CONFIG, "--budget", "4"][..],
    ] {
        assert_eq!(cli(&provider, argv).await.exit, USAGE_EXIT, "{argv:?}");
    }

    let config = provider.write_project(
        "tests/build/budgeted.toml",
        "[target]\nadapter = \"acme:builder@2.1.0\"\nbudget = 6\n",
    );
    let envelope =
        fail(&provider, &["emery", "build", "--config", &config], 1, "bad_request").await;
    assert!(
        envelope["message"].as_str().is_some_and(|message| message.contains("budget")),
        "{envelope}"
    );
}

// The publisher is gone from the grammar, not aliased or kept as a mode, and
// a run that names it reaches no model, storage, or version control.
#[tokio::test]
async fn roadmap_removed() {
    let provider = Provider::idle();
    let before = provider.storage.snapshot().await;
    for argv in [
        &["emery", "roadmap"][..],
        &["emery", "roadmap", "--config", PROJECT_CONFIG][..],
        &["emery", "roadmap", "--feedback", "split the CSV work"][..],
        &["emery", "show", "amendment", "--feedback", "split"][..],
    ] {
        let response = cli(&provider, argv).await;
        assert_eq!(response.exit, USAGE_EXIT, "{argv:?}");
        assert!(response.stdout.is_empty(), "{argv:?}");
        let stderr = String::from_utf8_lossy(&response.stderr);
        assert!(!stderr.trim_start().starts_with('{'), "no envelope: {stderr}");
    }
    assert_eq!(provider.storage.snapshot().await, before);
    assert!(provider.model.seen().is_empty(), "{:?}", provider.model.seen());
    assert!(provider.source.calls().is_empty(), "{:?}", provider.source.calls());
    assert!(provider.target.calls().is_empty(), "{:?}", provider.target.calls());
    assert!(provider.vcs.calls().is_empty(), "{:?}", provider.vcs.calls());

    let help = cli_ok(&provider, &["emery", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(!help.contains("roadmap") && !help.contains("--feedback"), "{help}");
    let completions = cli_ok(&provider, &["emery", "completions", "zsh"]).await;
    let completions = String::from_utf8_lossy(&completions.stdout);
    for gone in ["roadmap", "--feedback"] {
        assert!(!completions.contains(gone), "{gone}: {completions}");
    }
}

// The runtime reads the verbosity flags from argv before the guest runs, so the
// grammar declares them and the run is otherwise the bare run.
#[tokio::test]
async fn verbosity_flags() {
    let provider = Provider::idle();
    for argv in [
        &["emery", "-v", "show", "amendment", "--config", PROJECT_CONFIG][..],
        &["emery", "-vv", "show", "amendment", "--config", PROJECT_CONFIG][..],
        &["emery", "--verbose", "show", "amendment", "--config", PROJECT_CONFIG][..],
        &["emery", "show", "amendment", "--config", PROJECT_CONFIG, "-v"][..],
        &["emery", "-q", "show", "amendment", "--config", PROJECT_CONFIG][..],
        &["emery", "-qq", "show", "amendment", "--config", PROJECT_CONFIG][..],
        &["emery", "show", "amendment", "--config", PROJECT_CONFIG, "--quiet"][..],
    ] {
        fail(&provider, argv, 2, "nothing-staged").await;
    }

    assert_eq!(
        cli(&provider, &["emery", "-v", "-q", "show", "amendment", "--config", PROJECT_CONFIG])
            .await
            .exit,
        USAGE_EXIT
    );

    let help = cli_ok(&provider, &["emery", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("-v, --verbose"), "{help}");
    assert!(help.contains("-q, --quiet"), "{help}");

    // the flattened flags bring none of their own docs into the about text
    let short = cli_ok(&provider, &["emery", "-h"]).await;
    let short = String::from_utf8_lossy(&short.stdout);
    assert_eq!(help.lines().next(), short.lines().next(), "{help}");
}

// A target holding no revision refuses every reader of the current
// revision typed, under the target naming the repository: a new one
// `spec-not-generated`, a checkout of code with no `spec/` `target-unmanaged`.
#[tokio::test]
async fn no_revision() {
    let provider = Provider::idle();

    let response = cli(&provider, &["emery", "show", "spec", "--config", CREATED_CONFIG]).await;
    assert_eq!(response.exit, 2);
    let stderr = String::from_utf8_lossy(&response.stderr);
    assert!(stderr.contains("spec-not-generated"), "{stderr}");
    fail(
        &provider,
        &["emery", "show", "design", "--config", CREATED_CONFIG],
        2,
        "spec-not-generated",
    )
    .await;
    fail(&provider, &["emery", "build", "acme:builder@1.0.0"], 2, "nothing-staged").await;
    for artifact in ["spec", "design"] {
        fail(
            &provider,
            &["emery", "show", artifact, "--config", PROJECT_CONFIG],
            1,
            "target-unmanaged",
        )
        .await;
    }

    // nothing staged for the target is the proposal's refusal
    fail(
        &provider,
        &["emery", "show", "amendment", "--config", PROJECT_CONFIG],
        2,
        "nothing-staged",
    )
    .await;
}

// `--staged` and `show --repository` are deleted from the grammar,
// not aliased; `show` takes the `--config` naming the target, and its help
// names the proposal it reads.
#[tokio::test]
async fn cutover_grammar() {
    let provider = Provider::idle();
    for argv in [
        &["emery", "show", "spec", "--staged"][..],
        &["emery", "build", "--staged"][..],
        &["emery", "show", "spec", "--repository", "."][..],
        &["emery", "show"][..],
        &["emery", "show", "change"][..],
        &["emery", "show", "change", "one"][..],
        &["emery", "show", "spec", "1"][..],
    ] {
        assert_eq!(cli(&provider, argv).await.exit, USAGE_EXIT, "{argv:?}");
    }

    let help = cli_ok(&provider, &["emery", "show", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("--config") && help.contains("amendment"), "{help}");
    assert!(help.contains("change"), "{help}");
    let help = cli_ok(&provider, &["emery", "show", "change", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("<NUMBER>") && help.contains("--config"), "{help}");
    assert!(!help.contains("--staged"), "{help}");
    let help = cli_ok(&provider, &["emery", "specify", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("proposal-unresolved") && !help.contains("--apply"), "{help}");

    let completions = cli_ok(&provider, &["emery", "completions", "zsh"]).await;
    let completions = String::from_utf8_lossy(&completions.stdout);
    for gone in ["'apply:", "'amend:", "--staged", "--apply"] {
        assert!(!completions.contains(gone), "{gone}: {completions}");
    }
    assert!(completions.contains("--repository"), "build keeps its own: {completions}");
    assert!(completions.contains("'change:"), "show reviews a change: {completions}");
}

// A run naming no target on the command line or in a file is refused typed.
// The CWD move is hermetic under nextest's process-per-test isolation.
#[tokio::test]
async fn no_target() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    std::env::set_current_dir(dir.path()).expect("enter empty project");
    let provider = Provider::idle();

    let response = cli(&provider, &["emery", "build"]).await;
    assert_eq!(response.exit, 1);
    let stderr = String::from_utf8_lossy(&response.stderr);
    assert!(stderr.contains("no target adapter"), "{stderr}");

    let envelope = fail(&provider, &["emery", "build"], 1, "build-target-required").await;
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("[target]")),
        "the hint names the way out: {envelope}"
    );
}

#[tokio::test]
async fn completions() {
    let provider = Provider::idle();

    let completions = cli_ok(&provider, &["emery", "completions", "zsh"]).await;
    assert_ne!(completions.stdout, [] as [u8; 0]);
    let help = cli_ok(&provider, &["emery", "completions", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("Pipe into your shell's completion directory"));
    assert!(help.contains("emery completions zsh > ~/.zsh/_emery"));
}

// Adapters version independently, so the binary reports its own SemVer.
#[tokio::test]
async fn host_semver() {
    let provider = Provider::idle();
    let response = cli_ok(&provider, &["emery", "--version"]).await;
    let stdout = String::from_utf8_lossy(&response.stdout);
    let expected = format!("emery {}", env!("CARGO_PKG_VERSION"));
    assert!(stdout.trim_end().ends_with(&expected), "{stdout}");
}

// Omnia forwards raw argv; a routed-id argv[0] renders as `emery`.
#[tokio::test]
async fn routed_argv_zero() {
    let provider = Provider::idle();
    let expected = cli(&provider, &["emery", "specify", "--no-such-flag"]).await;
    let forwarded = cli(&provider, &["emery:engine@0.1.0", "specify", "--no-such-flag"]).await;

    assert_eq!(expected.exit, USAGE_EXIT);
    assert_eq!(forwarded.exit, expected.exit);
    assert_eq!(forwarded.stderr, expected.stderr);
    let stderr = String::from_utf8_lossy(&forwarded.stderr);
    assert!(stderr.contains("Usage: emery specify"), "{stderr}");
    assert!(!stderr.contains("emery:engine@0.1.0"));
}
