//! Verifies `emery apply` and `emery specify --apply` over scripted storage and version control.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use emery_engine::amend::PartClass;
use emery_engine::vcs::{PartSummary, REVISION, RevisionMessage, Summary};
use emery_engine::{STAGED_CONTAINER, STAGED_KEY};
use omnia_wasi_vcs::{Change, ChangeKind, Error};
use serde_json::{Value, json};
use support::files::document;
use support::provider::{Provider, cli};
use support::storage::staged;
use support::store::{bind, revision, seed, stage, stage_amendment, written};
use support::vcs::{HEAD, entry};
use support::{cli_ok, fail};

// The one-source reference `specify` names; the scripted loader lands any
// exact package reference.
const SOURCE: &str = "acme:source@1.0.0";
// The target every amendment seals through, into the project checkout.
const PROJECT_CONFIG: &str = "tests/build/project.toml";
// The target adapter reference the created-repository scenarios name.
const BUILDER: &str = "acme:builder@2.1.0";
const TARGET_REPO: &str = "./.emery/vcs/repos/builder";
// The result branch of the target, `builder` after its adapter.
const BRANCH: &str = "emery/builder";
// The tip of a result branch that has moved since an item was staged.
const MOVED: &str = "e1f2a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4";

const SPEC_ANSWER: &str = include_str!("specify/spec-draft.json");
const DESIGN_ANSWER: &str = include_str!("specify/design-draft.json");

const SPEC: &[u8] = include_bytes!("build/spec.json");
const DESIGN: &[u8] = include_bytes!("build/design.json");
const PLAN: &[u8] = include_bytes!("build/plan.json");
const WIDE_PLAN: &[u8] = include_bytes!("build/wide-plan.json");
// `SPEC` with `orders.cancel` held in conflict between `docs` and `wiki`.
const CONFLICTED_SPEC: &[u8] = include_bytes!("amend/conflicted-spec.json");
// The grammar 11 pair the RFC 0001 journey seeds its target with.
const PAIR_SPEC: &[u8] = include_bytes!("../design/order-export/current/spec/spec.json");
const PAIR_DESIGN: &[u8] = include_bytes!("../design/order-export/current/spec/design.json");

// A config naming a target with no repository, which the engine creates on
// its first seal; the repository does not exist yet.
fn created(provider: &Provider) -> String {
    for _ in 0..8 {
        provider.vcs.heads.script(TARGET_REPO, Err(Error::NotARepository));
    }
    provider
        .write_project("tests/apply/created.toml", format!("[target]\nadapter = \"{BUILDER}\"\n"))
}

// Where the last seal moved a result branch: the repository, the branch,
// and the commit, as the `label` call recorded them.
fn sealed_branch(provider: &Provider) -> Option<(String, String, String)> {
    provider.vcs.calls().iter().rev().find_map(|call| {
        let mut words = call.strip_prefix("label ")?.split(' ');
        Some((words.next()?.to_owned(), words.next()?.to_owned(), words.next()?.to_owned()))
    })
}

// A staged candidate bootstraps a new target: the repository the engine
// creates is created now, the three documents sealed as its root commit
// under a `Revision` message with no parent, and the target's result branch
// pointed at it; the staged slot is cleared and its documents pruned.
#[tokio::test]
async fn staged_candidate() {
    let provider = Provider::idle();
    let config = created(&provider);
    let id = stage(&provider.storage, SPEC, DESIGN, PLAN).await;

    let resp = cli_ok(&provider, &["emery", "apply", "--config", &config]).await;

    assert_eq!(
        String::from_utf8_lossy(&resp.stdout),
        format!("sealed revision {id} on {BRANCH} at Revision\n  repository {TARGET_REPO}\n")
    );
    provider.vcs.assert_subsequence(
        &[
            format!("init {TARGET_REPO}"),
            format!("pending {TARGET_REPO}"),
            format!("commit {TARGET_REPO} Revision {id}"),
            format!("label {TARGET_REPO} {BRANCH} Revision-commit"),
        ],
        "found absent, created, the revision sealed as its root commit, the branch moved",
    );
    let calls = provider.vcs.calls();
    let first = |prefix: &str| calls.iter().position(|call| call.starts_with(prefix));
    assert!(
        first("labelled ") > first(&format!("commit {TARGET_REPO}")),
        "an absent repository has no branch to read: {calls:?}"
    );
    for (name, body) in [("spec", SPEC), ("design", DESIGN), ("plan", PLAN)] {
        assert_eq!(provider.files.read_at(TARGET_REPO, &document(name)), body, "{name}.json");
    }
    let message = RevisionMessage::parse(&provider.vcs.messages()[0]).expect("a revision message");
    assert_eq!(
        message,
        RevisionMessage {
            revision: id.clone(),
            parent: None,
            base: None,
            summary: None,
        }
    );
    assert!(provider.storage.state(STAGED_KEY).await.is_none(), "the staged slot is cleared");
    assert!(staged_pruned(&provider.storage).await, "the candidate is pruned");
    fail(&provider, &["emery", "show", "plan", "--staged"], 2, "nothing-staged").await;
    fail(&provider, &["emery", "apply", "--config", &config], 2, "nothing-staged").await;

    // the envelope names the commit, the branch, and the kind sealed
    let provider = Provider::idle();
    let config = created(&provider);
    stage(&provider.storage, SPEC, DESIGN, PLAN).await;
    let resp =
        cli_ok(&provider, &["emery", "--format", "json", "apply", "--config", &config]).await;
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["revision"], id, "{envelope}");
    assert!(envelope.get("parent").is_none(), "a bootstrap names no parent: {envelope}");
    assert_eq!(envelope["commit"], "Revision-commit", "{envelope}");
    assert_eq!(envelope["branch"], BRANCH, "{envelope}");
    assert_eq!(envelope["repository"], TARGET_REPO, "{envelope}");
    assert_eq!(envelope["kind"], "revision", "{envelope}");
    assert!(envelope.get("diff").is_none(), "a bootstrap displaces nothing: {envelope}");
}

// A candidate drafted from the sources alone bootstraps a new target only:
// over a target holding code and no pair, a grammar 10 revision, or a
// grammar 11 pair it is refused before anything is written, the branch is
// not moved, and the candidate stays staged.
#[tokio::test]
async fn candidate_not_new() {
    for (code, seeded) in
        [("target-unmanaged", "code"), ("spec-legacy", "grammar 10"), ("", "pair")]
    {
        let provider = Provider::idle();
        let candidate = stage(&provider.storage, SPEC, DESIGN, WIDE_PLAN).await;
        match seeded {
            "grammar 10" => {
                seed(&provider.files, SPEC, DESIGN, PLAN);
            }
            "pair" => {
                provider.files.holds_bytes(REVISION, "spec/spec.json", PAIR_SPEC);
                provider.files.holds_bytes(REVISION, "spec/design.json", PAIR_DESIGN);
            }
            _ => {}
        }

        let resp =
            cli(&provider, &["emery", "--format", "json", "apply", "--config", PROJECT_CONFIG])
                .await;

        assert_eq!(resp.exit, 1, "{seeded}: {}", String::from_utf8_lossy(&resp.stderr));
        let envelope: Value =
            serde_json::from_slice(support::envelope_bytes(&resp.stderr)).expect("one envelope");
        let message = envelope["message"].as_str().expect("a message");
        if code.is_empty() {
            assert_eq!(envelope["error"], "bad_request", "{seeded}: {envelope}");
            assert!(message.contains("holds a grammar 11 specification pair"), "{envelope}");
        } else {
            assert_eq!(envelope["error"], code, "{seeded}: {envelope}");
        }
        if code == "spec-legacy" {
            assert!(
                envelope["hint"]
                    .as_str()
                    .is_some_and(|hint| hint.contains("once the candidate is sealed")),
                "{envelope}"
            );
        }
        assert!(
            message.contains(&format!("result branch `{BRANCH}` absent")),
            "{seeded}: {envelope}"
        );
        assert!(provider.files.writes().is_empty(), "{seeded}: nothing is written");
        assert!(provider.vcs.messages().is_empty(), "{seeded}: nothing is sealed");
        assert_eq!(sealed_branch(&provider), None, "{seeded}: no branch moves");
        assert_eq!(staged(&provider.storage).await, candidate, "{seeded}: it stays staged");
    }
}

// A staged item seals only onto the target it was drafted for, as it stood
// then: a candidate bound to another target, or to this one before its
// repository moved, is refused `proposal-stale` naming both, and stays
// staged.
#[tokio::test]
async fn proposal_stale() {
    // drafted for another target
    let provider = Provider::idle();
    let config = created(&provider);
    let candidate = stage(&provider.storage, SPEC, DESIGN, WIDE_PLAN).await;
    bind(&provider.storage, "shop", None, None).await;
    let envelope =
        fail(&provider, &["emery", "apply", "--config", &config], 1, "proposal-stale").await;
    assert_eq!(
        envelope["message"],
        format!(
            "candidate `{candidate}` was drafted for target `shop` with no commit, no result \
             branch, and the target now stands as target `builder` with no commit, no result \
             branch"
        ),
        "{envelope}"
    );
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("for a new target")),
        "{envelope}"
    );
    assert_eq!(sealed_branch(&provider), None, "no branch moves");
    assert_eq!(staged(&provider.storage).await, candidate, "the candidate stays staged");

    // drafted for this target while it was new, sealed since
    let provider = Provider::idle();
    let candidate = stage(&provider.storage, SPEC, DESIGN, WIDE_PLAN).await;
    bind(&provider.storage, "builder", None, None).await;
    seed(&provider.files, SPEC, DESIGN, PLAN);
    provider.vcs.history(".", MOVED, HEAD, &[entry(MOVED, "sealed since")]);
    provider.vcs.labelleds.script(".", Ok(MOVED.to_owned()));
    let envelope =
        fail(&provider, &["emery", "apply", "--config", PROJECT_CONFIG], 1, "proposal-stale").await;
    assert!(
        envelope["message"].as_str().is_some_and(|message| message.ends_with(&format!(
            "the target now stands as target `builder` at commit `{MOVED}`, result `{MOVED}`"
        ))),
        "{envelope}"
    );
    assert!(provider.files.writes().is_empty(), "nothing is written");
    assert_eq!(staged(&provider.storage).await, candidate, "the candidate stays staged");
}

// The root commit a seal of `candidate` over a new target makes.
fn root_seal(candidate: &str) -> String {
    RevisionMessage {
        revision: candidate.to_owned(),
        parent: None,
        base: None,
        summary: None,
    }
    .to_string()
}

// A seal interrupted after its commit and before its branch moved leaves
// the created repository's head at the candidate's root seal with no
// branch: `apply` again seals nothing more and moves the branch there, but
// only for the target the candidate was drafted for while it was new.
#[tokio::test]
async fn seal_interrupted() {
    let provider = Provider::idle();
    let config = created(&provider);
    let candidate = stage(&provider.storage, SPEC, DESIGN, PLAN).await;
    provider.vcs.labels.script(TARGET_REPO, Err(Error::Access("index.lock held".to_owned())));
    provider.vcs.commits.script(TARGET_REPO, Ok(Some(HEAD.to_owned())));

    let resp = cli(&provider, &["emery", "--format", "json", "apply", "--config", &config]).await;

    assert_eq!(resp.exit, 4, "{}", String::from_utf8_lossy(&resp.stderr));
    assert_eq!(staged(&provider.storage).await, candidate, "the candidate stands staged");
    let record = provider.storage.state(STAGED_KEY).await.expect("the claimed slot");
    let slot: Value = serde_json::from_slice(&record).expect("a staged record");
    assert_eq!(slot["binding"], json!({"target": "builder"}));
    assert_eq!(provider.vcs.messages(), [root_seal(&candidate)], "the root seal was committed");

    // the head now holds what the interrupted seal committed; a candidate
    // drafted for another target is no resumed seal of this one
    seed(&provider.files, SPEC, DESIGN, PLAN);
    bind(&provider.storage, "shop", None, None).await;
    let moves = || provider.vcs.calls().iter().filter(|call| call.starts_with("label ")).count();
    let before = moves();
    let envelope =
        fail(&provider, &["emery", "apply", "--config", &config], 1, "proposal-stale").await;
    assert!(
        envelope["message"].as_str().is_some_and(|message| message.contains("target `shop`")),
        "{envelope}"
    );
    assert_eq!(moves(), before, "no branch moves");
    assert_eq!(staged(&provider.storage).await, candidate, "the candidate stays staged");

    // drafted for this target while it was new, the seal resumes
    bind(&provider.storage, "builder", None, None).await;
    provider.vcs.commits.script(REVISION, Ok(None));
    let resp = cli_ok(&provider, &["emery", "apply", "--config", &config]).await;
    assert_eq!(
        String::from_utf8_lossy(&resp.stdout),
        format!(
            "sealed revision {candidate} on {BRANCH} at 9f8e7d6c\n  repository {TARGET_REPO}\n  \
             diff vs {candidate}: none (byte-stable)\n"
        )
    );
    assert_eq!(
        sealed_branch(&provider),
        Some((TARGET_REPO.to_owned(), BRANCH.to_owned(), HEAD.to_owned())),
        "the branch moves to the commit holding the revision"
    );
    assert!(provider.storage.state(STAGED_KEY).await.is_none(), "the staged slot is cleared");
}

// A seal that moved its branch and failed only to clear the slot leaves
// the result branch's tip holding the candidate, whether it stands at the
// seal or a build has moved it on since: `apply` again seals nothing, the
// branch stays where it stands, and the slot clears. A candidate drafted
// for another target is refused.
#[tokio::test]
async fn seal_cleared_interrupted() {
    for tip in [HEAD, MOVED] {
        let provider = Provider::idle();
        let config = created(&provider);
        let candidate = stage(&provider.storage, SPEC, DESIGN, PLAN).await;
        bind(&provider.storage, "builder", None, None).await;
        provider.vcs.mark_ready(TARGET_REPO);
        seed(&provider.files, SPEC, DESIGN, PLAN);
        if tip != HEAD {
            provider.vcs.history(TARGET_REPO, tip, HEAD, &[entry(tip, "built")]);
        }
        provider.vcs.labelleds.script(TARGET_REPO, Ok(tip.to_owned()));
        provider.vcs.commits.script(REVISION, Ok(None));

        let resp = cli_ok(&provider, &["emery", "apply", "--config", &config]).await;

        assert_eq!(
            String::from_utf8_lossy(&resp.stdout),
            format!(
                "sealed revision {candidate} on {BRANCH} at {}\n  repository {TARGET_REPO}\n  \
                 diff vs {candidate}: none (byte-stable)\n",
                &tip[..8]
            )
        );
        assert_eq!(
            sealed_branch(&provider),
            Some((TARGET_REPO.to_owned(), BRANCH.to_owned(), tip.to_owned())),
            "{tip}: the branch stays where it stands"
        );
        assert!(provider.storage.state(STAGED_KEY).await.is_none(), "{tip}: the slot is cleared");
    }

    // drafted for another target
    let provider = Provider::idle();
    let config = created(&provider);
    let candidate = stage(&provider.storage, SPEC, DESIGN, PLAN).await;
    bind(&provider.storage, "shop", None, None).await;
    provider.vcs.mark_ready(TARGET_REPO);
    seed(&provider.files, SPEC, DESIGN, PLAN);
    provider.vcs.labelleds.script(TARGET_REPO, Ok(HEAD.to_owned()));
    fail(&provider, &["emery", "apply", "--config", &config], 1, "proposal-stale").await;
    assert_eq!(sealed_branch(&provider), None, "no branch moves");
    assert_eq!(staged(&provider.storage).await, candidate, "the candidate stays staged");
}

// A head holding the candidate with no result branch is adopted only as a
// root seal of it in the created repository. A head there with a parent,
// or the project checkout's head, is a target that is not new: a bound
// candidate is `proposal-stale`, an unbound one `spec-legacy`, no branch
// moves, and it stays staged. Only a bound candidate can resume a root seal.
#[tokio::test]
async fn head_holds_candidate() {
    for bound in [true, false] {
        let provider = Provider::idle();
        let config = created(&provider);
        provider.vcs.heads.clear(TARGET_REPO);
        let candidate = stage(&provider.storage, SPEC, DESIGN, PLAN).await;
        if bound {
            bind(&provider.storage, "builder", None, None).await;
        }
        provider.vcs.mark_ready(TARGET_REPO);
        seed(&provider.files, SPEC, DESIGN, PLAN);
        provider.vcs.history(TARGET_REPO, HEAD, MOVED, &[entry(HEAD, "not a root seal")]);
        let code = if bound { "proposal-stale" } else { "spec-legacy" };

        fail(&provider, &["emery", "apply", "--config", &config], 1, code).await;

        assert_eq!(sealed_branch(&provider), None, "bound {bound}: no branch moves");
        assert!(provider.vcs.messages().is_empty(), "bound {bound}: nothing is sealed");
        assert_eq!(staged(&provider.storage).await, candidate, "bound {bound}: staged");
        provider.vcs.assert_exhausted();
    }

    // the project checkout, whose history no seal of a new target began
    let provider = Provider::idle();
    let candidate = stage(&provider.storage, SPEC, DESIGN, PLAN).await;
    seed(&provider.files, SPEC, DESIGN, PLAN);
    fail(&provider, &["emery", "apply", "--config", PROJECT_CONFIG], 1, "spec-legacy").await;
    assert_eq!(sealed_branch(&provider), None, "the project: no branch moves");
    assert!(
        !provider.vcs.calls().iter().any(|call| call.starts_with("resolve ")),
        "the project's history is never read: {:?}",
        provider.vcs.calls()
    );
    assert_eq!(staged(&provider.storage).await, candidate, "the project: staged");

    // identical documents do not identify the destination of an unbound draft
    for has_branch in [false, true] {
        let provider = Provider::idle();
        let config = created(&provider);
        let id = stage(&provider.storage, SPEC, DESIGN, PLAN).await;
        provider.vcs.mark_ready(TARGET_REPO);
        seed(&provider.files, SPEC, DESIGN, PLAN);
        if has_branch {
            provider.vcs.labelleds.script(TARGET_REPO, Ok(HEAD.to_owned()));
        }
        fail(&provider, &["emery", "apply", "--config", &config], 1, "spec-legacy").await;
        assert_eq!(sealed_branch(&provider), None);
        assert_eq!(staged(&provider.storage).await, id);
    }
}

// Another run that creates the repository and seals into it after this
// seal read it with no commit leaves the head where it stands: the root
// seal is refused `proposal-stale` before anything is written to the
// checkout, and the candidate stays staged.
#[tokio::test]
async fn created_meanwhile() {
    let provider = Provider::idle();
    let config = created(&provider);
    provider.vcs.heads.clear(TARGET_REPO);
    provider.vcs.occupy(TARGET_REPO);
    provider.vcs.heads.script(TARGET_REPO, Err(Error::NotARepository));
    provider.vcs.heads.script(TARGET_REPO, Ok(MOVED.to_owned()));
    provider.vcs.heads.script(TARGET_REPO, Ok(MOVED.to_owned()));
    provider.vcs.inits.script(TARGET_REPO, Err(Error::Exists(TARGET_REPO.to_owned())));
    let candidate = stage(&provider.storage, SPEC, DESIGN, PLAN).await;
    bind(&provider.storage, "builder", None, None).await;

    let envelope =
        fail(&provider, &["emery", "apply", "--config", &config], 1, "proposal-stale").await;

    assert_eq!(
        envelope["message"],
        format!(
            "`{TARGET_REPO}` stands at commit `{MOVED}`, though this run read it with no commit; \
             nothing was sealed"
        ),
        "{envelope}"
    );
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("another run moved")),
        "{envelope}"
    );
    assert!(provider.files.writes().is_empty(), "nothing is written to the checkout");
    assert!(provider.vcs.messages().is_empty(), "nothing is sealed");
    assert_eq!(sealed_branch(&provider), None, "no branch moves");
    assert_eq!(staged(&provider.storage).await, candidate, "the candidate stays staged");
    provider.vcs.assert_exhausted();
}

// A result branch another run moved after this run read it is left where
// it stands: the seal is refused `proposal-stale`, naming where the branch
// stands and where this run read it, and the candidate stays staged.
#[tokio::test]
async fn branch_moved() {
    let provider = Provider::idle();
    let config = created(&provider);
    let candidate = stage(&provider.storage, SPEC, DESIGN, PLAN).await;
    bind(&provider.storage, "builder", None, None).await;
    provider.vcs.labelleds.script(TARGET_REPO, Ok(MOVED.to_owned()));

    let envelope =
        fail(&provider, &["emery", "apply", "--config", &config], 1, "proposal-stale").await;

    assert!(
        envelope["message"].as_str().is_some_and(|message| message.starts_with(&format!(
            "the result branch `{BRANCH}` stands at `{MOVED}`, though this run read it absent"
        ))),
        "{envelope}"
    );
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("another run moved")),
        "{envelope}"
    );
    assert_eq!(sealed_branch(&provider), None, "no branch moves");
    assert_eq!(staged(&provider.storage).await, candidate, "the candidate stays staged");
}

// An amendment prepared against `base` at `commit`, as `emery amend` stages
// one over `SPEC`, `DESIGN`, and `PLAN`: the timeout revised under its id,
// the cancellation retired and leaving its part, a refund added under the
// next id into the part of its stem, the rest as the base holds it.
fn amendment_over(base: &str, commit: &str) -> Vec<u8> {
    let mut spec: Value = serde_json::from_slice(SPEC).expect("spec.json is JSON");
    let mut design: Value = serde_json::from_slice(DESIGN).expect("design.json is JSON");
    let mut plan: Value = serde_json::from_slice(PLAN).expect("plan.json is JSON");
    let before = "Sessions expire after an hour of inactivity.";
    let after = "Sessions expire after 30 minutes of inactivity.";
    let refund = "A signed-in user requests a refund of a delivered order.";

    spec["parent"] = json!(base);
    let requirements = spec["requirements"].as_array_mut().expect("requirements");
    requirements[1]["body"] = json!([after]);
    let mut added = requirements.remove(3);
    added["id"] = json!("REQ-005");
    added["subject"] = json!("orders.refund");
    added["body"] = json!([refund]);
    requirements.push(added);
    design["parent"] = json!(base);
    plan["parent"] = json!(base);
    plan["parts"][1]["requirements"] = json!(["REQ-003", "REQ-005"]);

    let change = |id: &str, subject: &str, class: &str, before: Value, after: Value| {
        json!({
            "id": id, "subject": subject, "class": class, "before": before, "after": after,
            "sources": [], "scope": null,
        })
    };
    let amendment = json!({
        "emery": 10,
        "base": {"revision": base, "commit": commit},
        "changes": [
            change("REQ-001", "auth.login", "unchanged",
                json!("Users sign in with a credential."), json!("Users sign in with a credential.")),
            change("REQ-002", "session.timeout", "changed", json!(before), json!(after)),
            change("REQ-003", "orders.create", "unchanged",
                json!("A signed-in user places an order."), json!("A signed-in user places an order.")),
            change("REQ-004", "orders.cancel", "retired",
                json!("A signed-in user cancels an open order."), Value::Null),
            change("REQ-005", "orders.refund", "added", Value::Null, json!(refund)),
        ],
        "spec": spec,
        "design": design,
        "plan": plan,
        "sections": {"preamble": false, "added": [], "removed": [], "changed": []},
        "parts": [{"id": "PART-002", "name": "orders", "class": "changed", "brief": "kept"}],
    });
    serde_json::to_vec_pretty(&amendment).expect("the amendment serialises")
}

// A staged amendment seals as a revision over its base: what is current is
// read, the amendment's three documents are written under `spec/` in a
// working copy cut at the commit the base was read at, sealed as one commit
// whose message names the base as parent and carries the counts and the
// parts changed, and the result branch moved to it; the slot is cleared and
// the amendment pruned, and the output names the sealed revision, the base
// it amends, and the diff within one history, the withdrawn cancellation
// retired rather than removed.
#[tokio::test]
async fn apply_amendment() {
    let provider = Provider::idle();
    let outgoing = seed(&provider.files, SPEC, DESIGN, PLAN);
    let amendment = stage_amendment(&provider.storage, &amendment_over(&outgoing, HEAD)).await;

    let resp =
        cli_ok(&provider, &["emery", "--format", "json", "apply", "--config", PROJECT_CONFIG])
            .await;

    let sealed = revision(
        &written(&provider.files, "spec"),
        &written(&provider.files, "design"),
        &written(&provider.files, "plan"),
    );
    assert_ne!(sealed, outgoing);
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["revision"], sealed, "{envelope}");
    assert_eq!(envelope["parent"], outgoing, "{envelope}");
    assert_eq!(envelope["commit"], "Revision-commit", "{envelope}");
    assert_eq!(envelope["branch"], BRANCH, "{envelope}");
    assert_eq!(envelope["kind"], "amendment", "{envelope}");
    assert_eq!(envelope["amendment"], amendment, "{envelope}");
    assert_eq!(envelope["diff"]["from"], outgoing, "{envelope}");
    assert_eq!(
        envelope["diff"]["spec"]["retired"],
        json!([{
            "id": "REQ-004",
            "subject": "orders.cancel",
            "statement": "A signed-in user cancels an open order.",
        }]),
        "one history, so what the amendment leaves out is retired: {envelope}"
    );
    assert_eq!(
        envelope["diff"]["spec"]["added"],
        json!([{"id": "REQ-005", "subject": "orders.refund"}]),
        "{envelope}"
    );
    provider.vcs.assert_subsequence(
        &[
            "head .".to_owned(),
            format!("labelled . {BRANCH}"),
            format!("add . {REVISION} {HEAD}"),
            format!("remove {REVISION}"),
            format!("add . {REVISION} {HEAD}"),
            format!("pending {REVISION}"),
            format!("commit {REVISION} Revision {sealed}"),
            format!("remove {REVISION}"),
            format!("label . {BRANCH} Revision-commit"),
        ],
        "read, then sealed in a working copy cut at the base's commit, the branch moved",
    );
    let spec: Value = serde_json::from_slice(&written(&provider.files, "spec")).expect("JSON");
    assert_eq!(spec["parent"], outgoing, "the amendment's documents are what is sealed");
    assert_eq!(spec["requirements"][3]["id"], "REQ-005", "{spec}");
    let message = RevisionMessage::parse(&provider.vcs.messages()[0]).expect("a revision message");
    assert_eq!(
        message,
        RevisionMessage {
            revision: sealed.clone(),
            parent: Some(outgoing.clone()),
            base: Some(HEAD.to_owned()),
            summary: Some(Summary {
                added: 1,
                changed: 1,
                retired: 1,
                parts: vec![PartSummary {
                    id: "PART-002".parse().expect("a part id"),
                    name: "orders".to_owned(),
                    class: PartClass::Changed,
                }],
            }),
        }
    );
    assert!(provider.storage.state(STAGED_KEY).await.is_none(), "the staged slot is cleared");
    assert!(staged_pruned(&provider.storage).await, "the amendment is pruned");
    let labels: Vec<String> =
        provider.vcs.calls().into_iter().filter(|call| call.starts_with("label ")).collect();
    assert_eq!(labels, [format!("label . {BRANCH} Revision-commit")], "one branch moves once");

    // nothing is staged now
    provider.vcs.history(
        ".",
        "Revision-commit",
        HEAD,
        &[entry("Revision-commit", &message.to_string())],
    );
    fail(&provider, &["emery", "show", "amendment"], 2, "nothing-staged").await;
    fail(&provider, &["emery", "apply", "--config", PROJECT_CONFIG], 2, "nothing-staged").await;

    // the text render names the base the revision amends
    let provider = Provider::idle();
    seed(&provider.files, SPEC, DESIGN, PLAN);
    stage_amendment(&provider.storage, &amendment_over(&outgoing, HEAD)).await;
    let resp = cli_ok(&provider, &["emery", "apply", "--config", PROJECT_CONFIG]).await;
    assert_eq!(
        String::from_utf8_lossy(&resp.stdout),
        format!(
            "sealed revision {sealed} on {BRANCH} at Revision\n  amends {outgoing}\n  diff vs \
             {outgoing}: spec +1 -0 ~1 retired 1, design +0 -0 ~0, plan +0 -0 ~1\n"
        )
    );
}

#[tokio::test]
async fn amendment_retry_binding() {
    let provider = Provider::idle();
    let outgoing = seed(&provider.files, SPEC, DESIGN, PLAN);
    let body = amendment_over(&outgoing, HEAD);
    let argv = &["emery", "apply", "--config", PROJECT_CONFIG];
    stage_amendment(&provider.storage, &body).await;
    cli_ok(&provider, argv).await;
    provider.vcs.history(".", "Revision-commit", HEAD, &[entry("Revision-commit", "seal")]);

    // a historical unbound record, distinct from a retry on the bound target
    let id = stage_amendment(&provider.storage, &body).await;
    fail(&provider, argv, 1, "proposal-stale").await;
    let record = provider.storage.state(STAGED_KEY).await.expect("amendment retained");
    let slot: Value = serde_json::from_slice(&record).expect("a staged record");
    assert_eq!(slot["id"], id);
    bind(&provider.storage, "builder", Some(HEAD), None).await;
    provider.vcs.commits.script(REVISION, Ok(None));
    cli_ok(&provider, argv).await;
    assert!(provider.storage.state(STAGED_KEY).await.is_none());
}

// An amendment whose change sources disagree over a requirement seals as a
// specify's conflict would: the written specification holds the
// requirement in conflict with the competing statements among its notes,
// the message counts it under neither added nor changed, and nothing
// refuses the seal, since the conflict is the operator's to reconcile in
// the next change.
#[tokio::test]
async fn apply_amendment_conflict() {
    let provider = Provider::idle();
    let outgoing = seed(&provider.files, SPEC, DESIGN, PLAN);
    let mut amendment: Value =
        serde_json::from_slice(&amendment_over(&outgoing, HEAD)).expect("the amendment is JSON");
    let contested: Value = serde_json::from_slice(CONFLICTED_SPEC).expect("the spec is JSON");
    let cancel = &contested["requirements"][3];
    let open = "A signed-in user cancels an open order.";
    let within = "A signed-in user cancels an order within an hour of placing it.";
    amendment["changes"][3] = json!({
        "id": "REQ-004", "subject": "orders.cancel", "class": "conflict",
        "before": open, "after": Value::Null,
        "sources": cancel["sources"], "scope": Value::Null,
    });
    amendment["spec"]["requirements"]
        .as_array_mut()
        .expect("requirements")
        .insert(3, cancel.clone());
    amendment["plan"]["parts"][1]["requirements"] = json!(["REQ-003", "REQ-004", "REQ-005"]);
    let body = serde_json::to_vec_pretty(&amendment).expect("the amendment serialises");
    stage_amendment(&provider.storage, &body).await;

    let resp = cli_ok(&provider, &["emery", "apply", "--config", PROJECT_CONFIG]).await;

    let sealed = revision(
        &written(&provider.files, "spec"),
        &written(&provider.files, "design"),
        &written(&provider.files, "plan"),
    );
    assert_eq!(
        String::from_utf8_lossy(&resp.stdout),
        format!(
            "sealed revision {sealed} on {BRANCH} at Revision\n  amends {outgoing}\n  diff vs \
             {outgoing}: spec +1 -0 ~2, design +0 -0 ~0, plan +0 -0 ~1\n"
        )
    );
    let spec: Value = serde_json::from_slice(&written(&provider.files, "spec")).expect("JSON");
    assert_eq!(
        spec["requirements"][3], *cancel,
        "the conflict is sealed as the amendment holds it"
    );
    assert_eq!(spec["requirements"][3]["status"], "conflict", "{spec}");
    assert_eq!(spec["requirements"][3]["losers"][0]["statement"], open, "{spec}");
    assert_eq!(spec["requirements"][3]["losers"][1]["statement"], within, "{spec}");
    let message = RevisionMessage::parse(&provider.vcs.messages()[0]).expect("a revision message");
    assert_eq!(
        message.summary,
        Some(Summary {
            added: 1,
            changed: 1,
            retired: 0,
            parts: vec![PartSummary {
                id: "PART-002".parse().expect("a part id"),
                name: "orders".to_owned(),
                class: PartClass::Changed,
            }],
        }),
        "a conflict is counted under no trailer: {message:?}"
    );
    assert!(provider.storage.state(STAGED_KEY).await.is_none(), "the staged slot is cleared");
}

// An amendment prepared against a revision, or a commit, other than the one
// the target now holds as current is stale: the seal is refused before
// anything is written, naming both, and the amendment stays staged for
// `emery amend` to prepare it again.
#[tokio::test]
async fn apply_amendment_stale() {
    let other = "0000000000000000000000000000000000000000000000000000000000000000";

    // the base revision is not the current one
    let provider = Provider::idle();
    let current = seed(&provider.files, SPEC, DESIGN, PLAN);
    let amendment = stage_amendment(&provider.storage, &amendment_over(other, HEAD)).await;
    let envelope =
        fail(&provider, &["emery", "apply", "--config", PROJECT_CONFIG], 1, "proposal-stale").await;
    let message = envelope["message"].as_str().expect("a message");
    assert!(
        message.contains(&format!("against revision `{other}` at commit `{HEAD}`")),
        "{envelope}"
    );
    assert!(
        message.contains(&format!("holds revision `{current}` at commit `{HEAD}`")),
        "{envelope}"
    );
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("emery amend")),
        "{envelope}"
    );
    provider.vcs.assert_subsequence(
        &[
            "head .".to_owned(),
            format!("labelled . {BRANCH}"),
            format!("add . {REVISION} {HEAD}"),
            format!("remove {REVISION}"),
        ],
        "read, and nothing sealed",
    );
    assert!(provider.files.writes().is_empty(), "nothing is written");
    assert_eq!(sealed_branch(&provider), None, "no branch moves");
    assert!(
        provider
            .storage
            .object(STAGED_CONTAINER, &format!("{amendment}/amendment.json"))
            .await
            .is_some(),
        "the amendment stays staged"
    );

    // the base commit is not the one the revision now stands at
    let provider = Provider::idle();
    let current = seed(&provider.files, SPEC, DESIGN, PLAN);
    stage_amendment(&provider.storage, &amendment_over(&current, "1234567890abcdef")).await;
    let envelope =
        fail(&provider, &["emery", "apply", "--config", PROJECT_CONFIG], 1, "proposal-stale").await;
    let message = envelope["message"].as_str().expect("a message");
    assert!(message.contains("at commit `1234567890abcdef`"), "{envelope}");
    assert!(
        message.contains(&format!("holds revision `{current}` at commit `{HEAD}`")),
        "{envelope}"
    );
    assert!(provider.vcs.messages().is_empty(), "nothing is sealed");

    // no revision stands where the base was read
    let provider = Provider::idle();
    stage_amendment(&provider.storage, &amendment_over(other, HEAD)).await;
    provider.files.lists(REVISION, ".", &[]);
    let envelope =
        fail(&provider, &["emery", "apply", "--config", PROJECT_CONFIG], 1, "proposal-stale").await;
    assert!(
        envelope["message"].as_str().is_some_and(|message| message.ends_with("holds no revision")),
        "{envelope}"
    );
    assert!(provider.vcs.messages().is_empty(), "nothing is sealed");

    // the amendment was prepared before the result branch moved
    let provider = Provider::idle();
    let current = seed(&provider.files, SPEC, DESIGN, PLAN);
    stage_amendment(&provider.storage, &amendment_over(&current, HEAD)).await;
    bind(&provider.storage, "builder", Some(HEAD), None).await;
    provider.vcs.history(".", MOVED, HEAD, &[entry(MOVED, "built since")]);
    provider.vcs.labelleds.script(".", Ok(MOVED.to_owned()));
    let envelope =
        fail(&provider, &["emery", "apply", "--config", PROJECT_CONFIG], 1, "proposal-stale").await;
    assert!(
        envelope["message"].as_str().is_some_and(|message| message.contains(&format!(
            "was drafted for target `builder` at commit `{HEAD}`, no result branch, and the \
             target now stands as target `builder` at commit `{MOVED}`, result `{MOVED}`"
        ))),
        "{envelope}"
    );
    assert!(provider.vcs.messages().is_empty(), "nothing is sealed");
}

// A checkout holding commits the result branch lacks is never sealed over:
// `apply` is refused `checkout-ahead` naming both refs and commits before
// anything is written, and the amendment stays staged.
#[tokio::test]
async fn apply_ahead() {
    let provider = Provider::idle();
    let current = seed(&provider.files, SPEC, DESIGN, PLAN);
    let amendment = stage_amendment(&provider.storage, &amendment_over(&current, MOVED)).await;
    provider.vcs.labelleds.script(".", Ok(MOVED.to_owned()));
    provider.vcs.history(".", HEAD, MOVED, &[entry(HEAD, "checkout ahead")]);

    let envelope =
        fail(&provider, &["emery", "apply", "--config", PROJECT_CONFIG], 1, "checkout-ahead").await;

    assert_eq!(
        envelope["message"],
        format!(
            "`HEAD` of `.` is at `{HEAD}`, which holds commits it lacks: result branch `{BRANCH}` \
             is at `{MOVED}`; nothing was changed"
        ),
        "{envelope}"
    );
    assert!(provider.files.writes().is_empty(), "nothing is written");
    assert_eq!(sealed_branch(&provider), None, "no branch moves");
    assert!(
        provider
            .storage
            .object(STAGED_CONTAINER, &format!("{amendment}/amendment.json"))
            .await
            .is_some(),
        "the amendment stays staged"
    );
}

// The seal is refused, and nothing sealed, where the specification cannot
// live in the repository: a `spec/` of the operator's own at the head, a
// project checkout that is no repository or has no commit, and a credential
// among what the seal would commit.
#[tokio::test]
async fn unsealable_project() {
    // the operator's own `spec/`
    let provider = Provider::idle();
    stage(&provider.storage, SPEC, DESIGN, PLAN).await;
    provider.write_project(&format!("{REVISION}/spec/openapi.yaml"), b"");
    let envelope =
        fail(&provider, &["emery", "apply", "--config", PROJECT_CONFIG], 1, "spec-ambiguous").await;
    assert_eq!(
        envelope["message"],
        format!("`spec/` at commit `{HEAD}` holds `openapi.yaml` and no specification pair"),
        "{envelope}"
    );
    assert!(provider.vcs.messages().is_empty(), "nothing is sealed");
    assert!(provider.files.writes().is_empty(), "nothing is written");

    // a project directory that is no repository
    let provider = Provider::idle();
    stage(&provider.storage, SPEC, DESIGN, PLAN).await;
    provider.vcs.heads.script(".", Err(Error::NotARepository));
    let envelope =
        fail(&provider, &["emery", "apply", "--config", PROJECT_CONFIG], 1, "repository-required")
            .await;
    assert_eq!(envelope["message"], "the project directory is not a repository", "{envelope}");

    // a project repository with no commit: the engine never initialises it
    let provider = Provider::idle();
    stage(&provider.storage, SPEC, DESIGN, PLAN).await;
    for _ in 0..8 {
        provider.vcs.heads.script(".", Err(Error::NotFound("HEAD".to_owned())));
    }
    let envelope =
        fail(&provider, &["emery", "apply", "--config", PROJECT_CONFIG], 1, "base-not-sealed")
            .await;
    assert_eq!(
        envelope["message"], "the project repository has no commit to hold the specification",
        "{envelope}"
    );
    assert!(provider.vcs.messages().is_empty(), "nothing is sealed");

    // a credential the seal would commit
    let provider = Provider::idle();
    let config = created(&provider);
    stage(&provider.storage, SPEC, DESIGN, PLAN).await;
    bind(&provider.storage, "builder", None, None).await;
    provider.vcs.pending.script(
        TARGET_REPO,
        Ok(vec![Change {
            path: ".npmrc".to_owned(),
            kind: ChangeKind::Added,
        }]),
    );
    provider.files.holds(
        TARGET_REPO,
        ".npmrc",
        "//registry.npmjs.org/:_authToken=npm_0123456789abcdefghijklmnopqrstuvwxyzAB\n",
    );
    let envelope =
        fail(&provider, &["emery", "apply", "--config", &config], 1, "secret-detected").await;
    assert!(
        envelope["message"].as_str().is_some_and(|message| message.starts_with(
            "what the seal wrote carries a credential, so none of it is sealed:\n- .npmrc"
        )),
        "{envelope}"
    );
    assert!(provider.vcs.messages().is_empty(), "nothing is sealed");
    assert_eq!(sealed_branch(&provider), None, "no branch moves");
}

// The verbs that read or seal the current revision need the repository it
// lives in: `apply`, `show`, and `specify --apply` are refused typed where
// no `[target]` names one, before anything is read, while `show --staged`
// and a bare `specify` need none.
#[tokio::test]
async fn apply_target_required() {
    let provider = Provider::answering([SPEC_ANSWER, DESIGN_ANSWER]);
    let config = provider.write_project(
        "emery.toml",
        "[[source]]\nname = \"source\"\nadapter = \"acme:source@1.0.0\"\n",
    );
    stage(&provider.storage, SPEC, DESIGN, PLAN).await;

    for argv in [
        vec!["emery", "apply", "--config", config.as_str()],
        vec!["emery", "apply"],
        vec!["emery", "show", "spec", "--config", config.as_str()],
        vec!["emery", "show", "spec"],
        vec!["emery", "specify", "--apply", "--config", config.as_str()],
        vec!["emery", "specify", SOURCE, "--apply"],
    ] {
        let envelope = fail(&provider, &argv, 1, "build-target-required").await;
        assert!(
            envelope["message"]
                .as_str()
                .is_some_and(|message| message.contains("has no repository to live in")),
            "{argv:?}: {envelope}"
        );
        assert!(
            envelope["hint"].as_str().is_some_and(|hint| hint.contains("[target]")),
            "{argv:?}: {envelope}"
        );
    }
    assert!(provider.vcs.calls().is_empty(), "nothing is asked of version control");
    assert!(provider.source.calls().is_empty(), "no source is extracted");

    cli_ok(&provider, &["emery", "show", "spec", "--staged"]).await;
    cli_ok(&provider, &["emery", "specify", "--config", &config]).await;
    assert!(provider.vcs.calls().is_empty(), "a run with no target reads no repository");
    provider.model.assert_exhausted();
}

// `specify --apply` stages the candidate bound to the new target and seals
// it in one run: the output carries both lines, the envelope says the
// candidate is no longer staged and names what was sealed, and the slot and
// the repository stand as after `apply`. Run again over the target it
// sealed, the target is no longer new and the run is refused before any
// source is extracted.
#[tokio::test]
async fn specify_apply() {
    let provider = Provider::answering([SPEC_ANSWER, DESIGN_ANSWER]);
    let config = created(&provider);

    let resp = cli_ok(
        &provider,
        &["emery", "--format", "json", "specify", SOURCE, "--apply", "--config", &config],
    )
    .await;

    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    let id = envelope["revision"].as_str().expect("a revision id").to_owned();
    assert_eq!(envelope["staged"], false, "{envelope}");
    assert_eq!(envelope["applied"]["revision"], id, "{envelope}");
    assert!(envelope["applied"].get("parent").is_none(), "{envelope}");
    assert_eq!(envelope["applied"]["commit"], "Revision-commit", "{envelope}");
    assert_eq!(envelope["applied"]["branch"], BRANCH, "{envelope}");
    assert_eq!(envelope["applied"]["kind"], "revision", "{envelope}");
    assert!(provider.storage.state(STAGED_KEY).await.is_none(), "the staged slot is cleared");
    assert!(staged_pruned(&provider.storage).await, "the candidate is pruned");
    assert_eq!(provider.vcs.messages().len(), 1, "one revision commit");
    assert_eq!(
        sealed_branch(&provider),
        Some((TARGET_REPO.to_owned(), BRANCH.to_owned(), "Revision-commit".to_owned()))
    );
    provider.model.assert_exhausted();

    // the text render
    let provider = Provider::answering([SPEC_ANSWER, DESIGN_ANSWER]);
    let config = created(&provider);
    let resp =
        cli_ok(&provider, &["emery", "specify", SOURCE, "--apply", "--config", &config]).await;
    assert_eq!(
        String::from_utf8_lossy(&resp.stdout),
        format!(
            "staged candidate {id}\n  plan: 1 part in 1 wave, widest 1\n  sealed revision {id} \
             on {BRANCH} at Revision\n"
        )
    );

    // the target holds the revision now, on its result branch
    seed(
        &provider.files,
        &provider.files.read_at(TARGET_REPO, &document("spec")),
        &provider.files.read_at(TARGET_REPO, &document("design")),
        &provider.files.read_at(TARGET_REPO, &document("plan")),
    );
    provider.vcs.labelleds.script(TARGET_REPO, Ok("Revision-commit".to_owned()));
    let envelope = fail(
        &provider,
        &["emery", "specify", SOURCE, "--apply", "--config", &config],
        1,
        "spec-legacy",
    )
    .await;
    assert!(
        envelope["message"].as_str().is_some_and(|message| message.starts_with(&format!(
            "result branch `{BRANCH}` at `Revision-commit` holds grammar 10 revision `{id}`"
        ))),
        "{envelope}"
    );
    assert_eq!(provider.source.calls().len(), 1, "no source is extracted the second time");
}

// A target that gains a commit while the candidate is drafted is no longer
// the new target the candidate is bound to: `specify --apply` stages it,
// the seal reads the target again and refuses `proposal-stale`, nothing is
// sealed, and the candidate stays staged.
#[tokio::test]
async fn moved_while_drafting() {
    let provider = Provider::answering([SPEC_ANSWER, DESIGN_ANSWER]);
    let config = created(&provider);
    provider.vcs.heads.clear(TARGET_REPO);
    provider.vcs.occupy(TARGET_REPO);
    provider.vcs.heads.script(TARGET_REPO, Err(Error::NotARepository));
    provider.vcs.heads.script(TARGET_REPO, Ok(MOVED.to_owned()));
    provider.vcs.heads.script(TARGET_REPO, Ok(MOVED.to_owned()));

    let resp = cli(
        &provider,
        &["emery", "--format", "json", "specify", SOURCE, "--apply", "--config", &config],
    )
    .await;

    assert_eq!(resp.exit, 1, "{}", String::from_utf8_lossy(&resp.stderr));
    let envelope: Value =
        serde_json::from_slice(support::envelope_bytes(&resp.stderr)).expect("one envelope");
    assert_eq!(envelope["error"], "proposal-stale", "{envelope}");

    assert!(
        envelope["message"].as_str().is_some_and(|message| message.ends_with(&format!(
            "was drafted for target `builder` with no commit, no result branch, and the target \
             now stands as target `builder` at commit `{MOVED}`, no result branch"
        ))),
        "{envelope}"
    );
    assert!(provider.vcs.messages().is_empty(), "nothing is sealed");
    assert_eq!(sealed_branch(&provider), None, "no branch moves");
    assert!(provider.storage.state(STAGED_KEY).await.is_some(), "the candidate stays staged");
    provider.model.assert_exhausted();
    provider.vcs.assert_exhausted();
}

// `--apply` with no source is refused as a bare `specify` is, before any
// load, and nothing is staged or sealed.
#[tokio::test]
async fn specify_apply_no_source() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    std::env::set_current_dir(dir.path()).expect("enter empty project");
    let provider = Provider::idle();

    fail(&provider, &["emery", "specify", "--apply"], 1, "specify-source-required").await;
    assert!(provider.source.calls().is_empty(), "no source is extracted");
    assert!(provider.storage.state(STAGED_KEY).await.is_none());
    assert!(provider.vcs.calls().is_empty(), "nothing is asked of version control");
}

async fn staged_pruned(storage: &support::storage::Storage) -> bool {
    storage.snapshot().await.objects.is_empty()
}
