use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use omnia_test::host::scratch;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::git::Repo;

const FIRST_SPEC: &[u8] = include_bytes!("../../design/order-export/proposed/spec.json");
const FIRST_DESIGN: &str = include_str!("../../design/order-export/proposed/design.json");

fn node(at: &Path, args: &[&str]) -> Vec<u8> {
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

pub fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("valid JSON")
}

// Compare the untouched record as written, not re-serialised with sorted keys.
fn permission(spec: &[u8]) -> &str {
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
    // #421 owns the public shape. Compare the review's obligations, including
    // both sides, independently of the result subsequently published by build.
    pub fn review(&self, output: &str) {
        let doc = &json(output.as_bytes())["document"];
        let edits = doc["changes"].as_array().expect("show amendment lists changes");
        assert_eq!(edits.len(), 3, "only the three changed IDs are work: {doc}");
        for (id, records, source, expected) in [
            ("REQ-001", "requirements", "spec/spec.json", FIRST_SPEC),
            ("REQ-002", "requirements", "spec/spec.json", FIRST_SPEC),
            ("ADR-001", "decisions", "spec/design.json", FIRST_DESIGN.as_bytes()),
        ] {
            let record = |bytes: &[u8]| {
                json(bytes)[records]
                    .as_array()
                    .expect("document records")
                    .iter()
                    .find(|r| r["id"] == id)
                    .cloned()
                    .unwrap_or(Value::Null)
            };
            let edit = edits
                .iter()
                .find(|edit| edit["id"] == id)
                .unwrap_or_else(|| panic!("missing {id}: {doc}"));
            assert_eq!(edit["before"], record(&self.file(&self.seed, source)), "{id} before");
            assert_eq!(edit["after"], record(expected), "{id} after");
        }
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
        let probe = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/journey/probe.mjs");
        let seen = json(&node(at, &[probe]));
        for (key, orders) in [("json", json!([{"id":"a"},{"id":"b"}])), ("zero", json!([]))] {
            let mut body = json!({"orders": orders});
            if let Some(field) = field {
                body[field] = orders.as_array().expect("order array").len().into();
            }
            assert_eq!(seen[key]["status"], 200, "{seen}");
            assert_eq!(seen[key]["type"], "application/json", "{seen}");
            assert_eq!(seen[key]["body"], body, "{seen}");
        }
        assert_eq!(seen["denied"]["status"], 403, "{seen}");
        assert_eq!(seen["denied"]["body"], "", "{seen}");
        assert_eq!(seen["denied"]["lookups"], json!([]), "{seen}");
        if field.is_none() {
            assert_eq!(seen["csv"]["status"], 200, "{seen}");
            assert_eq!(seen["csv"]["type"], "text/csv", "{seen}");
            assert_eq!(seen["csv"]["body"], "id\r\n\"a\"\r\n\"b\"\r\n", "{seen}");
            assert_eq!(seen["deniedCsv"]["status"], 403, "{seen}");
            assert_eq!(seen["deniedCsv"]["body"], "", "{seen}");
            assert_eq!(seen["deniedCsv"]["lookups"], json!([]), "{seen}");
        } else {
            assert_eq!(
                seen["csv"]["status"], 404,
                "retire the route, not the operator's permission: {seen}"
            );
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
        let diff = self.run(&["diff", "--name-only", base, tip]);
        if rename {
            assert_eq!(
                spec,
                self.file(base, "spec/spec.json"),
                "wire rename leaves behaviour verbatim"
            );
            assert_eq!(diff, "exports.mjs\nexports.test.mjs\nspec/design.json");
        } else {
            let seed = self.file(base, "spec/spec.json");
            assert_eq!(permission(&spec), permission(&seed), "REQ-003 is carried verbatim");
            assert_eq!(diff, "exports.mjs\nexports.test.mjs\nspec/design.json\nspec/spec.json");
        }
        assert_eq!(
            self.run(&["ls-tree", "-r", "--name-only", tip, "spec"]),
            "spec/design.json\nspec/spec.json"
        );
        self.service(tip, Some(field));
    }
}
