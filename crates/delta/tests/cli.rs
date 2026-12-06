//! Exercises the companion through its executable and the two CLI process boundaries.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
#[expect(clippy::disallowed_types, reason = "the test drives a native companion executable")]
use std::process::Command;

use serde_json::Value;
use tempfile::TempDir;

struct Case(TempDir);

impl Case {
    fn new() -> Self {
        let case = Self(tempfile::tempdir().unwrap());
        fs::create_dir(case.path("bin")).unwrap();
        for name in ["delta", "emery"] {
            let path = case.path(&format!("bin/{name}"));
            fs::write(&path, include_str!("commands.py")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        for checkout in ["first", "second"] {
            fs::create_dir(case.path(checkout)).unwrap();
        }
        case
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn invoke(&self, args: &[&str], scenario: &str, code: i32) -> String {
        #[expect(
            clippy::disallowed_types,
            reason = "invoke the companion at its native process boundary"
        )]
        let output = Command::new(env!("CARGO_BIN_EXE_emery-delta"))
            .args(args)
            .args(["--thread", "thread-link"])
            .env(
                "PATH",
                format!("{}:{}", self.path("bin").display(), std::env::var("PATH").unwrap()),
            )
            .env("CASE", self.0.path().canonicalize().unwrap())
            .env("SCENARIO", scenario)
            .env("XDG_STATE_HOME", self.path("state"))
            .current_dir(self.path("first"))
            .output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(code), "{stderr}");
        stderr
    }

    fn result(&self) -> Value {
        let appends = fs::read_to_string(self.path("appends")).unwrap();
        let producer = appends.lines().last().unwrap();
        serde_json::from_slice(&fs::read(self.path(&format!("record-{producer}"))).unwrap())
            .unwrap()
    }
}

const SHOW: &[&str] = &["show", "amendment"];

#[test]
fn two_checkouts() {
    let case = Case::new();
    assert!(case.invoke(SHOW, "multiple", 1).contains("--checkout"));
    assert!(!case.path("calls").exists());
    case.invoke(&["show", "amendment", "--checkout", "../second"], "multiple", 0);
    assert_eq!(case.result()["update"]["content"][0]["text"], "review for second");
    assert_eq!(fs::read_to_string(case.path("calls")).unwrap(), "second\n");
}

#[test]
fn nothing_staged() {
    let case = Case::new();
    case.invoke(SHOW, "nothing-staged", 2);
    assert_eq!(
        case.result()["update"]["content"][0]["text"],
        "error[nothing-staged]: no proposal\n  hint: run specify"
    );
}

#[test]
fn lost_receipt() {
    let case = Case::new();
    assert!(case.invoke(SHOW, "lost", 1).contains("disconnected"));
    assert!(case.invoke(SHOW, "lost", 1).contains("resume"));
    assert!(case.invoke(&["resume"], "no-checkouts", 1).contains("could not inspect"));
    case.invoke(&["resume"], "lost", 0);
    case.invoke(&["resume"], "lost", 0);
    let appends = fs::read_to_string(case.path("appends")).unwrap();
    let attempts: Vec<_> = appends.lines().collect();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0], attempts[1]);
    assert_eq!(fs::read_to_string(case.path("calls")).unwrap(), "first\n");
}

#[test]
fn interrupted_before_send() {
    let case = Case::new();
    assert!(case.invoke(SHOW, "unavailable-after-read", 1).contains("resume"));
    assert!(!case.path("appends").exists());
    case.invoke(&["resume"], "normal", 0);
    assert_eq!(case.result()["update"]["content"][0]["text"], "review for first");
    assert_eq!(fs::read_to_string(case.path("calls")).unwrap(), "first\n");
}

#[test]
fn rebound_before_resume() {
    let case = Case::new();
    case.invoke(SHOW, "lost", 1);
    assert!(case.invoke(&["resume"], "replaced", 1).contains("no longer bound"));
    case.invoke(&["resume"], "lost", 0);
    assert_eq!(fs::read_to_string(case.path("appends")).unwrap().lines().count(), 1);
    assert_eq!(fs::read_to_string(case.path("calls")).unwrap(), "first\n");
    case.invoke(SHOW, "normal", 0);
}

#[test]
fn preflight() {
    for (scenario, reason) in [
        ("contract", "contract 8"),
        ("denied", "access"),
        ("wrong-path", "checkout"),
        ("busy", "busy"),
        ("takeover-before-read", "busy"),
        ("detached-before-live", "no longer attached"),
    ] {
        let case = Case::new();
        assert!(case.invoke(SHOW, scenario, 1).contains(reason));
        assert!(!case.path("calls").exists());
        assert!(!case.path("appends").exists());
    }
}

#[test]
fn delivery_refusals() {
    for (scenario, reason) in [("fence", "fenced"), ("refused", "invalid_record")] {
        let case = Case::new();
        let message = case.invoke(SHOW, scenario, 1);
        assert!(message.contains(reason) && !message.contains("resume"), "{message}");
        case.invoke(&["resume"], scenario, 0);
        assert_eq!(fs::read_to_string(case.path("appends")).unwrap().lines().count(), 1);
        case.invoke(SHOW, "normal", 0);
    }
}

#[test]
fn oversize_record() {
    let case = Case::new();
    assert!(case.invoke(SHOW, "oversize", 1).contains("16 MiB"));
    case.invoke(&["resume"], "oversize", 0);
    assert!(!case.path("appends").exists());
    case.invoke(SHOW, "normal", 0);
}

#[test]
fn thread_changes_during_review() {
    for (scenario, reason) in [
        ("takeover", "busy"),
        ("detached-during-read", "no longer attached"),
        ("rebound-after-read", "no longer bound"),
    ] {
        let case = Case::new();
        assert!(case.invoke(SHOW, scenario, 1).contains(reason));
        case.invoke(&["resume"], scenario, 0);
        assert!(!case.path("appends").exists());
        assert_eq!(fs::read_to_string(case.path("calls")).unwrap(), "first\n");
    }
}
