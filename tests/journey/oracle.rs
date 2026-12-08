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
    // The review lists exactly what the first proposal changes in the seed,
    // each record whole as each side holds it, and carries the complete
    // proposed pair. The fixture's proposed pair is the oracle, never input.
    pub fn review(&self, output: &str) {
        let doc = &json(output.as_bytes())["document"];
        assert_eq!(doc["base"]["commit"], self.seed, "review of the seed commit");
        let seed_spec = json(&self.file(&self.seed, "spec/spec.json"));
        let seed_design = json(&self.file(&self.seed, "spec/design.json"));
        let (spec, design) = (json(FIRST_SPEC), json(FIRST_DESIGN.as_bytes()));
        let record = |document: &Value, key: &str, id: &str| {
            by_id(&document[key], id).cloned().unwrap_or_else(|| panic!("no {id} in {document}"))
        };

        let changes = doc["changes"].as_array().expect("the change list");
        let listed: Vec<(&str, &str)> = changes
            .iter()
            .map(|change| {
                (change["operation"].as_str().unwrap_or(""), change["id"].as_str().unwrap_or(""))
            })
            .collect();
        assert_eq!(
            listed,
            [("retire", "REQ-001"), ("change", "REQ-002"), ("change", "ADR-001")],
            "three operations, REQ-003 among none: {doc}"
        );

        // the retired route and its successful download, which the proposal no longer states
        let csv = &changes[0];
        assert_eq!(csv["old"], record(&seed_spec, "requirements", "REQ-001"));
        assert!(csv.get("new").is_none(), "{csv}");
        assert_eq!(
            csv["old"]["trigger"],
            json!({"http": {"method": "GET", "path": "/orders/export/csv"}})
        );
        assert_eq!(csv["old"]["scenarios"][0]["then"], "they receive their visible orders as CSV");

        // the JSON behaviour before and after, its count for two orders and for none
        let export = &changes[1];
        assert_eq!(export["old"], record(&seed_spec, "requirements", "REQ-002"));
        assert_eq!(export["new"], record(&spec, "requirements", "REQ-002"));
        let outcomes: Vec<&Value> = export["new"]["scenarios"]
            .as_array()
            .expect("scenarios")
            .iter()
            .map(|s| &s["then"])
            .collect();
        for count in ["reports a count of 2", "reports a count of 0"] {
            assert!(
                outcomes.iter().any(|then| then.as_str().is_some_and(|t| t.contains(count))),
                "{outcomes:?}"
            );
        }

        // the response decision, its integer count named
        let response = &changes[2];
        assert_eq!(response["old"], record(&seed_design, "decisions", "ADR-001"));
        assert_eq!(response["new"], record(&design, "decisions", "ADR-001"));
        assert!(
            response["new"]["decision"]
                .as_str()
                .is_some_and(|text| text.contains("integer orderCount")),
            "{response}"
        );

        assert_eq!(
            record(&doc["spec"], "requirements", "REQ-003"),
            record(&seed_spec, "requirements", "REQ-003"),
            "the permission rule stands in the proposed pair, unchanged"
        );
        assert_eq!(doc["spec"], spec, "the complete proposed specification");
        assert_eq!(
            doc["design"], design,
            "the complete proposed design: ADR-001 revised, nothing added"
        );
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
