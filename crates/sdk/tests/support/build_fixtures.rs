//! Assignment fixtures for the build and verify suites.

use emery_sdk::spec::{Decision, Requirement, Scenario, Specification};
use emery_sdk::target::{Assignment, Item, Operation};

pub const VALID: &str =
    r#"{"covered":["REQ-001","REQ-002"],"written":["src/orders.rs","Cargo.toml"]}"#;

fn scenario(id: &str, name: &str, when: &str, then: &str) -> Scenario {
    Scenario {
        id: id.to_owned(),
        name: name.to_owned(),
        given: Vec::new(),
        when: when.to_owned(),
        then: vec![then.to_owned()],
    }
}

pub fn requirement(
    id: &str, subject: &str, statement: &str, when: &str, then: &str,
) -> Requirement {
    Requirement {
        id: id.to_owned(),
        subject: subject.to_owned(),
        statement: statement.to_owned(),
        scenarios: vec![scenario("SCN-001", subject, when, then)],
    }
}

fn add(id: &str) -> Operation {
    Operation::Add { id: id.to_owned() }
}

// Two requirements the proposal adds over a base commit.
pub fn assignment() -> Assignment {
    Assignment {
        proposal: "5e1fproposal".to_owned(),
        base: "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d".to_owned(),
        operations: vec![add("REQ-001"), add("REQ-002")],
        keep: Vec::new(),
        specification: Specification {
            requirements: vec![
                requirement(
                    "REQ-001",
                    "orders.create",
                    "Orders are created.",
                    "an order is placed",
                    "it is created",
                ),
                requirement(
                    "REQ-002",
                    "orders.list",
                    "Orders are listed.",
                    "the orders are asked for",
                    "each is listed",
                ),
            ],
            ..Specification::default()
        },
    }
}

fn csv() -> Requirement {
    requirement(
        "REQ-001",
        "orders.export-csv",
        "An authorised caller downloads the visible orders as CSV.",
        "the caller requests the CSV export",
        "the response is a CSV file of the visible orders",
    )
}

fn json(scenarios: &[(&str, &str)]) -> Requirement {
    Requirement {
        scenarios: (1..)
            .zip(scenarios)
            .map(|(number, (when, then))| {
                scenario(&format!("SCN-{number:03}"), "Export JSON", when, then)
            })
            .collect(),
        ..requirement("REQ-002", "orders.export-json", "An authorised caller exports JSON.", "", "")
    }
}

fn count_decision(decision: &str) -> Decision {
    Decision {
        id: "ADR-001".to_owned(),
        title: "JSON export response".to_owned(),
        context: "The JSON export answers the visible orders.".to_owned(),
        decision: decision.to_owned(),
        consequences: Vec::new(),
    }
}

// The order-export seed's first amendment, on the target's first build:
// CSV retired, JSON and its decision changed, the permission rule kept.
pub fn order_export() -> Assignment {
    let permission = requirement(
        "REQ-003",
        "orders.export-permission",
        "Only a caller allowed to read orders exports them.",
        "a caller without permission requests an export",
        "no orders are disclosed",
    );
    Assignment {
        proposal: "0rderexport".to_owned(),
        base: "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d".to_owned(),
        operations: vec![
            Operation::Retire {
                old: Item::Requirement(csv()),
            },
            Operation::Change {
                old: Item::Requirement(json(&[(
                    "the caller requests the JSON export",
                    "the response lists the visible orders",
                )])),
            },
            Operation::Change {
                old: Item::Decision(count_decision("Return `orders` as an array.")),
            },
        ],
        keep: vec!["REQ-003".to_owned()],
        specification: Specification {
            requirements: vec![
                json(&[
                    ("two orders are visible and the caller exports JSON", "the count is 2"),
                    ("no order is visible and the caller exports JSON", "the count is 0"),
                ]),
                permission,
            ],
            decisions: vec![count_decision("Return an integer `orderCount` beside `orders`.")],
            contracts: Vec::new(),
        },
    }
}
