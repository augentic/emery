//! The order export's response contract and the delivery tariff, which the stored-change journeys and the change-store parity test seed and edit.

use serde_json::json;

use crate::layout::laid_out;

// The order export's JSON response contract `CON-003`: as a seed holds it,
// and counted.
pub const RESPONSE: &str = "A JSON object with an `orders` array.\n";
pub const COUNTED: &str =
    "A JSON object with an `orders` array and an integer `orderCount` equal to its length.\n";

// The delivery target's seed: quotation, charge and refund, an integer
// charges decision, and `CON-001`, a tariff applying to all three.
pub const DELIVERY_SPEC: &[u8] = include_bytes!("delivery/spec/spec.json");
pub const DELIVERY_DESIGN: &[u8] = include_bytes!("delivery/spec/design.json");
pub const DELIVERY_CONTRACTS: &str = include_str!("delivery/spec/contracts.json");
// The tariff's zone A row for a parcel up to 2 kg, as the seed holds it and raised.
pub const ROW: &str = "| A | 2 | 500 | GBP |";
pub const RAISED_ROW: &str = "| A | 2 | 525 | GBP |";

// `spec/contracts.json` holding the response contract `CON-003` over the
// JSON export, defined by `content`, laid out as Emery writes it.
pub fn response(content: &str) -> Vec<u8> {
    laid_out(&json!({"contracts": [{"id": "CON-003", "name": "Order export response",
        "description": "The JSON body clients require.", "requirements": ["REQ-002"],
        "content": content}]}))
}

// The delivery target's `spec/contracts.json` with `CON-001` raised from the
// seed's 500 to 525 minor units in zone A.
pub fn raised() -> String {
    DELIVERY_CONTRACTS.replace(ROW, RAISED_ROW)
}
