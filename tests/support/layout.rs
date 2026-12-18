//! Lays out specification documents as Emery writes them.

use emery_adapter::spec::{Contract, Decision, Requirement};
use serde_json::Value;

// `document` in the one layout Emery reads and writes: each record's fields
// in the format's order, pretty printed, with one final newline. A document
// whose records the format does not read, or reads only from another shape
// such as an array of a record's fields, is returned compact, for a
// scenario the record rules refuse first.
pub fn laid_out(document: &Value) -> Vec<u8> {
    let compact = || document.to_string().into_bytes();
    let Some(fields) = document.as_object().filter(|fields| fields.len() == 1) else {
        return compact();
    };
    let (list, records) = fields.iter().next().expect("one field");
    let written = match list.as_str() {
        "requirements" => serde_json::from_value::<Vec<Requirement>>(records.clone())
            .map(|typed| (serde_json::to_value(&typed), serde_json::to_string_pretty(&typed))),
        "decisions" => serde_json::from_value::<Vec<Decision>>(records.clone())
            .map(|typed| (serde_json::to_value(&typed), serde_json::to_string_pretty(&typed))),
        "contracts" => serde_json::from_value::<Vec<Contract>>(records.clone())
            .map(|typed| (serde_json::to_value(&typed), serde_json::to_string_pretty(&typed))),
        _ => return compact(),
    };
    let Ok((Ok(read_back), Ok(pretty))) = written else {
        return compact();
    };
    if read_back != *records {
        return compact();
    }
    let records = pretty.replace('\n', "\n  ");
    format!("{{\n  \"{list}\": {records}\n}}\n").into_bytes()
}
