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

fn by_id<'a>(records: &'a Value, id: &str) -> Option<&'a Value> {
    records.as_array().expect("document records").iter().find(|record| record["id"] == id)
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
    // In today's show envelope, requirement changes carry statements. Design
    // edits are classified separately and their text lives in the amended design.
    pub fn review(&self, output: &str) {
        let doc = &json(output.as_bytes())["document"];
        assert_eq!(doc["base"]["commit"], self.seed, "review of the seed commit");
        let base = json(&self.file(&self.seed, "spec/spec.json"));
        let proposed = json(FIRST_SPEC);
        let edits = doc["changes"].as_array().expect("requirement changes");
        assert_eq!(edits.len(), 3, "every seed requirement is accounted for: {edits:?}");
        for (id, class) in
            [("REQ-001", "retired"), ("REQ-002", "changed"), ("REQ-003", "unchanged")]
        {
            let edit = edits
                .iter()
                .find(|edit| edit["id"] == id)
                .unwrap_or_else(|| panic!("missing {id}: {doc}"));
            let before = by_id(&base["requirements"], id).expect("seed requirement");
            let after = by_id(&proposed["requirements"], id);
            assert_eq!(edit["class"], class, "{id}");
            assert_eq!(edit["subject"], before["subject"], "{id} subject");
            assert_eq!(edit["before"], before["statement"], "{id} before");
            assert_eq!(
                edit.get("after"),
                Some(after.map_or(&Value::Null, |r| &r["statement"])),
                "{id} after"
            );
        }
        assert_eq!(
            doc["sections"],
            json!({"preamble": false, "added": [], "changed": ["apis"], "removed": []}),
            "only the existing API decision is revised"
        );
        let decision = &json(FIRST_DESIGN.as_bytes());
        let expected =
            &by_id(&decision["decisions"], "ADR-001").expect("wire decision")["decision"];
        let apis = doc["design"]["sections"]
            .as_array()
            .expect("design sections")
            .iter()
            .find(|s| s["kind"] == "apis")
            .expect("amended API section");
        assert!(
            apis["blocks"].as_array().expect("API blocks").iter().any(|b| b["text"] == *expected),
            "review must show the revised response format: {apis}"
        );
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
