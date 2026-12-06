//! Assignment fixtures for the build and verify suites.

use emery_sdk::target::{Assignment, Decision, Item, Operation, Requirement, Scenario};
use emery_sdk::{Route, Trigger};

pub const VALID: &str =
    r#"{"covered":["REQ-001","REQ-002"],"written":["src/orders.rs","Cargo.toml"]}"#;

pub fn requirement(
    id: &str, subject: &str, statement: &str, when: &str, then: &str,
) -> Requirement {
    Requirement {
        id: id.to_owned(),
        subject: subject.to_owned(),
        statement: statement.to_owned(),
        trigger: None,
        scenarios: vec![Scenario {
            given: Vec::new(),
            when: when.to_owned(),
            then: then.to_owned(),
        }],
    }
}

fn add(id: &str) -> Operation {
    Operation::Add { id: id.to_owned() }
}

// Two requirements the proposal adds over a base commit.
pub fn assignment() -> Assignment {
    Assignment {
        proposal: "5e1fproposal".to_owned(),
        base: Some("1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d".to_owned()),
        operations: vec![add("REQ-001"), add("REQ-002")],
        keep: Vec::new(),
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
        decisions: Vec::new(),
    }
}

fn csv() -> Requirement {
    Requirement {
        trigger: Some(Trigger::Http(Route {
            method: "GET".to_owned(),
            path: "/orders/export/csv".to_owned(),
        })),
        ..requirement(
            "REQ-001",
            "orders.export-csv",
            "An authorised caller downloads the visible orders as CSV.",
            "the caller requests the CSV export",
            "the response is a CSV file of the visible orders",
        )
    }
}

fn json(scenarios: &[(&str, &str)]) -> Requirement {
    Requirement {
        trigger: Some(Trigger::Http(Route {
            method: "GET".to_owned(),
            path: "/orders/export".to_owned(),
        })),
        scenarios: scenarios
            .iter()
            .map(|(when, then)| Scenario {
                given: Vec::new(),
                when: (*when).to_owned(),
                then: (*then).to_owned(),
            })
            .collect(),
        ..requirement("REQ-002", "orders.export-json", "An authorised caller exports JSON.", "", "")
    }
}

fn count_decision(decision: &str) -> Decision {
    Decision {
        id: "ADR-001".to_owned(),
        title: "JSON export response".to_owned(),
        requirements: vec!["REQ-002".to_owned()],
        context: "The JSON export answers the visible orders.".to_owned(),
        decision: decision.to_owned(),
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
        base: Some("1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d".to_owned()),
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
        requirements: vec![
            json(&[
                ("two orders are visible and the caller exports JSON", "the count is 2"),
                ("no order is visible and the caller exports JSON", "the count is 0"),
            ]),
            permission,
        ],
        decisions: vec![count_decision("Return an integer `orderCount` beside `orders`.")],
    }
}
