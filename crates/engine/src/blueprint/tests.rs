//! Checks canonical Git bytes, which the read-only CLI never exposes.

use super::{Blueprint, Contracts, Design, Documents, Part, Requirements};
use crate::document::canonical;

#[test]
fn canonical_documents() {
    let expected = [
        r#"{
  "emery": 12,
  "requirements": [
    {
      "id": "REQ-007",
      "subject": "delivery.refund",
      "statement": "Refund cancelled orders.",
      "scenarios": [
        {
          "id": "SCN-002",
          "name": "Cancel",
          "given": [],
          "when": "The order is cancelled",
          "then": [
            "The charge is refunded",
            "A receipt is issued"
          ]
        }
      ]
    }
  ]
}
"#,
        r#"{
  "emery": 12,
  "decisions": [
    {
      "id": "ADR-001",
      "title": "Currency",
      "context": "We settle in pounds.",
      "decision": "Store pence.",
      "consequences": []
    }
  ]
}
"#,
        r#"{
  "emery": 12,
  "contracts": [
    {
      "id": "CON-002",
      "name": "Tariffs",
      "description": "Delivery rates.",
      "requirements": [
        "REQ-007"
      ],
      "content": "| Zone A | £5 |  \n"
    },
    {
      "id": "CON-001",
      "name": "Currencies",
      "description": "Allowed currencies.",
      "requirements": [],
      "content": "```json\n[\"GBP\"]\n```"
    }
  ]
}
"#,
    ];
    let [spec, design, contracts] = expected.map(|text| Some(text.trim_end().as_bytes().to_vec()));
    let blueprint = Blueprint::read(&Documents {
        spec,
        design,
        contracts,
    })
    .expect("valid documents")
    .expect("grammar 12");
    let actual = [
        canonical(&blueprint.requirements, Requirements::NAME).unwrap(),
        canonical(&blueprint.design, Design::NAME).unwrap(),
        canonical(&blueprint.contracts, Contracts::NAME).unwrap(),
    ];
    assert_eq!(actual, expected);
}
