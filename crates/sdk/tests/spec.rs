//! Tests the shared specification records the SDK re-exports.

use emery_sdk::serde_json::{from_value, json, to_value};
use emery_sdk::spec::Specification;

#[test]
fn shared_records() {
    let sent = json!({
        "requirements": [{
            "id": "REQ-001",
            "subject": "delivery.quote",
            "statement": "Quote a delivery.",
            "scenarios": [{
                "id": "SCN-001",
                "name": "Quote",
                "given": [],
                "when": "A quote is asked for",
                "then": ["A price is answered"]
            }]
        }],
        "decisions": [{
            "id": "ADR-001",
            "title": "Currency",
            "context": "We settle in pounds.",
            "decision": "Store pence.",
            "consequences": []
        }],
        "contracts": [{
            "id": "CON-001",
            "name": "Tariffs",
            "description": "Delivery rates.",
            "requirements": ["REQ-001"],
            "content": "| Zone A | £5 |"
        }]
    });

    // a specification is written as it was read
    let specification: Specification = from_value(sent.clone()).expect("a specification");
    assert_eq!(to_value(&specification).expect("a specification serialises"), sent);

    // an unknown field is refused at every record
    for pointer in
        ["", "/requirements/0", "/requirements/0/scenarios/0", "/decisions/0", "/contracts/0"]
    {
        let mut unknown = sent.clone();
        unknown.pointer_mut(pointer).expect("a record")["extra"] = json!(null);
        let refused = from_value::<Specification>(unknown).expect_err(pointer);
        assert!(refused.to_string().contains("unknown field `extra`"), "{pointer}: {refused}");
    }
}
