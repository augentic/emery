use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use omnia_test::host::scratch;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::git::{Refs, Repo};
use crate::proposal::{FIRST_CONTRACTS, FIRST_DESIGN, FIRST_SPEC, json};

pub fn node(at: &Path, args: &[&str]) -> Vec<u8> {
    let output =
        Command::new("node").current_dir(at).args(args).output().expect("Node 22+ on PATH");
    assert!(
        output.status.success(),
        "node {args:?}\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

// Compare the untouched record as written, not re-serialised with sorted keys.
pub fn permission(spec: &[u8]) -> &str {
    let doc: BTreeMap<&str, &RawValue> = serde_json::from_slice(spec).expect("spec document");
    let records: Vec<&RawValue> =
        serde_json::from_str(doc["requirements"].get()).expect("requirements");
    records
        .into_iter()
        .map(RawValue::get)
        .find(|r| json(r.as_bytes())["id"] == "REQ-003")
        .expect("standing permission requirement")
}

impl Repo {
    // The candidate commit a build's output names, resolved whole in the
    // target repository: after the word `candidate` in a refusal, or as the
    // commit a publication moved the result branch to.
    pub fn candidate(&self, output: &str) -> String {
        let words: Vec<&str> = output.split_whitespace().collect();
        let refused = words.windows(2).find(|pair| pair[0] == "candidate").map(|pair| pair[1]);
        let published = || {
            output.lines().find_map(|line| {
                line.trim().strip_prefix("result branch ")?.split_once(" at ").map(|(_, at)| at)
            })
        };
        let named = refused
            .or_else(published)
            .unwrap_or_else(|| panic!("the output names no candidate: {output}"))
            .trim_matches(['`', ',', '.']);
        self.run(&["rev-parse", "--verify", &format!("{named}^{{commit}}")])
    }

    // The checkout is the target (`.`). Validate the printed operands,
    // never execute a command supplied by the guest.
    pub fn receipt(&self, stdout: &str, name: &str, base: &str, tip: &str) {
        let branch = name.strip_prefix("refs/heads/").expect("a local result branch");
        assert!(
            stdout
                .split_whitespace()
                .map(|w| w.trim_matches('`'))
                .any(|w| w == branch || w == name),
            "missing the published ref {name}: {stdout}"
        );
        for line in stdout.lines() {
            let words: Vec<_> = line
                .split_whitespace()
                .map(|w| w.trim_matches('`'))
                .skip_while(|w| *w != "git")
                .collect();
            if let ["git", "diff", from, to] | ["git", "-C", "." | "./", "diff", from, to] =
                words.as_slice()
                && self.names_commit(from, base)
                && self.names_commit(to, tip)
            {
                return;
            }
        }
        panic!("missing a git diff of {base} to {tip} in the target repository: {stdout}");
    }

    pub fn published(
        &self, before: &Refs, base: &str, established: Option<&str>,
    ) -> (String, String) {
        let mut after = self.refs();
        let names: Vec<_> =
            after.keys().filter(|name| before.get(*name) != after.get(*name)).cloned().collect();
        let [name] = names.as_slice() else { panic!("expected one published ref, got {names:?}") };
        let history = after.remove(name).expect("changed ref");
        let mut rest = before.clone();
        let old = rest.remove(name);
        assert_eq!(after, rest, "no other ref created, updated or deleted");
        assert_eq!(old.as_ref().map(|_| name.as_str()), established, "same result ref");
        let result = &history[0];
        assert_eq!(history[1], *result, "publication recorded in Git");
        assert_eq!(
            &history[2..],
            old.as_ref().map_or(&[][..], |entries| &entries[1..]),
            "published once"
        );
        assert_eq!(
            self.run(&["show", "-s", "--format=%P", result]),
            base,
            "one child of the verified base"
        );
        (name.clone(), result.clone())
    }

    // What the probe observes of the handler `commit` holds, served alone:
    // its tests are not run, so a candidate whose tests fail can be probed.
    pub fn probe(&self, commit: &str) -> Value {
        let snapshot = scratch();
        snapshot.write("exports.mjs", self.file(commit, "exports.mjs"));
        let probe = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/journey/probe.mjs");
        json(&node(snapshot.path(), &[probe]))
    }

    // The negative control's candidate, probed over HTTP: JSON reports the
    // count under `field` and denial holds, but the retired CSV route still
    // answers the owner.
    pub fn csv_live(&self, commit: &str, field: &str) {
        let seen = self.probe(commit);
        assert_eq!(seen["csv"]["status"], 200, "CSV is still live: {seen}");
        assert_eq!(seen["csv"]["type"], "text/csv", "{seen}");
        assert_eq!(seen["json"]["body"][field], 2, "{seen}");
        assert_eq!(seen["zero"]["body"][field], 0, "{seen}");
        assert_eq!(seen["denied"]["status"], 403, "{seen}");
        assert_eq!(seen["denied"]["lookups"], json!([]), "{seen}");
    }

    // The wrong-count control's candidate: its own committed tests pass, yet
    // over HTTP JSON reports one order for the owner's two, while the zero
    // count and denial hold.
    pub fn wrong_count(&self, commit: &str, field: &str) {
        let snapshot = scratch();
        for file in ["exports.mjs", "exports.test.mjs"] {
            snapshot.write(file, self.file(commit, file));
        }
        node(snapshot.path(), &["--test", "exports.test.mjs"]);
        let seen = self.probe(commit);
        assert_eq!(seen["json"]["body"]["orders"], json!([{"id": "a"}, {"id": "b"}]), "{seen}");
        assert_eq!(seen["json"]["body"][field], 1, "the count is wrong: {seen}");
        assert_eq!(seen["zero"]["body"][field], 0, "{seen}");
        assert_eq!(seen["denied"]["status"], 403, "{seen}");
        assert_eq!(seen["csv"]["status"], 404, "{seen}");
    }

    // The denial control's candidate, probed over HTTP: JSON counts under
    // `field` and CSV is gone, but a caller with no permission is answered
    // 200 and their orders looked up.
    pub fn denial_open(&self, commit: &str, field: &str) {
        let seen = self.probe(commit);
        assert_eq!(seen["json"]["body"][field], 2, "{seen}");
        assert_eq!(seen["zero"]["body"][field], 0, "{seen}");
        assert_eq!(seen["csv"]["status"], 404, "{seen}");
        assert_eq!(seen["denied"]["status"], 200, "denial no longer holds: {seen}");
        assert_ne!(seen["denied"]["lookups"], json!([]), "{seen}");
    }

    pub fn service(&self, commit: &str, field: Option<&str>) {
        // Serve the committed handler without ever checking it out over the operator's files.
        let snapshot = scratch();
        for file in ["exports.mjs", "exports.test.mjs"] {
            snapshot.write(file, self.file(commit, file));
        }
        let at = snapshot.path();
        node(
            at,
            &[
                "-e",
                "if (+process.versions.node.split('.')[0] < 22) throw Error('Node 22+ required')",
            ],
        );
        node(at, &["--test", "exports.test.mjs"]);
        let seen = self.probe(commit);
        for (key, operator, orders) in
            [("json", "owner", json!([{"id":"a"},{"id":"b"}])), ("zero", "other", json!([]))]
        {
            let mut body = json!({"orders": orders});
            if let Some(field) = field {
                body[field] = orders.as_array().expect("order array").len().into();
            }
            assert_eq!(seen[key]["status"], 200, "{seen}");
            assert_eq!(seen[key]["type"], "application/json", "{seen}");
            assert_eq!(seen[key]["body"], body, "{seen}");
            let lookups = seen[key]["lookups"].as_array().expect("order lookups");
            assert!(!lookups.is_empty() && lookups.iter().all(|who| who == operator), "{seen}");
        }
        assert_eq!(seen["denied"]["status"], 403, "{seen}");
        assert_eq!(seen["denied"]["body"], "", "{seen}");
        assert_eq!(seen["denied"]["lookups"], json!([]), "{seen}");
        if field.is_none() {
            assert_eq!(seen["csv"]["status"], 200, "{seen}");
            assert_eq!(seen["csv"]["type"], "text/csv", "{seen}");
            assert_eq!(seen["csv"]["body"], "id\r\n\"a\"\r\n\"b\"\r\n", "{seen}");
            assert_eq!(seen["csv"]["lookups"], json!(["owner"]), "{seen}");
            assert_eq!(seen["deniedCsv"]["status"], 403, "{seen}");
            assert_eq!(seen["deniedCsv"]["body"], "", "{seen}");
            assert_eq!(seen["deniedCsv"]["lookups"], json!([]), "{seen}");
        } else {
            assert_eq!(
                seen["csv"]["status"], 404,
                "retire the route, not the operator's permission: {seen}"
            );
            for key in ["csv", "deniedCsv"] {
                assert_ne!(seen[key]["type"], "text/csv", "{seen}");
                assert_eq!(seen[key]["lookups"], json!([]), "retired route read orders: {seen}");
            }
            assert!(matches!(seen["deniedCsv"]["status"].as_u64(), Some(403 | 404)), "{seen}");
        }
    }

    pub fn result(&self, base: &str, tip: &str, field: &str, rename: bool) {
        let spec = self.file(tip, "spec/spec.json");
        let design = self.file(tip, "spec/design.json");
        assert_eq!(json(&spec), json(FIRST_SPEC), "the complete behavioural document");
        assert_eq!(
            json(&design),
            json(FIRST_DESIGN.replace("orderCount", field).as_bytes()),
            "the complete decision under the original ADR ID"
        );
        assert_eq!(
            json(&self.file(tip, "spec/contracts.json")),
            json(FIRST_CONTRACTS.replace("orderCount", field).as_bytes()),
            "the recorded examples, the counts under the decision's field"
        );
        let diff = self.run(&["diff", "--name-only", base, tip]);
        if rename {
            assert_eq!(
                spec,
                self.file(base, "spec/spec.json"),
                "wire rename leaves behaviour verbatim"
            );
            assert_eq!(
                diff,
                "exports.mjs\nexports.test.mjs\nspec/contracts.json\nspec/design.json"
            );
        } else {
            let seed = self.file(base, "spec/spec.json");
            assert_eq!(permission(&spec), permission(&seed), "REQ-003 is carried verbatim");
            assert_eq!(
                diff,
                "exports.mjs\nexports.test.mjs\nspec/contracts.json\nspec/design.json\nspec/spec.json"
            );
        }
        assert_eq!(
            self.run(&["ls-tree", "-r", "--name-only", tip, "spec"]),
            "spec/contracts.json\nspec/design.json\nspec/spec.json"
        );
        self.service(tip, Some(field));
    }
}
