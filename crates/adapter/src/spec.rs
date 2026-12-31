//! Binds the `emery:spec` records that requirements, decisions and contracts are written in.
//!
//! One set of Rust types stands for each record of `wit/spec/spec.wit`, on
//! native and `wasm32` targets alike, for the engine and every adapter. The
//! records are data only: binding them imports no WIT interface.
//!
//! In JSON, each field is named as in the WIT, by `rename_all = "kebab-case"`.
//! A record with an unknown field is refused.
//!
//! WIT cannot express every rule a specification keeps, such as the
//! identifier formats, so a consumer checks the rules each record's docs
//! state.
//!
//! # Examples
//!
//! A requirement with an unknown field is refused:
//!
//! ```
//! use emery_adapter::spec::Requirement;
//! use serde_json::{from_value, json};
//!
//! let mut record = json!({
//!     "id": "REQ-001",
//!     "subject": "delivery.quote",
//!     "statement": "Quote a delivery.",
//!     "scenarios": [{
//!         "id": "SCN-001",
//!         "name": "Quote",
//!         "given": [],
//!         "when": "A quote is asked for",
//!         "then": ["A price is answered"]
//!     }]
//! });
//! let requirement: Requirement = from_value(record.clone())?;
//! assert_eq!(requirement.scenarios[0].id, "SCN-001");
//!
//! record["trigger"] = json!(null);
//! assert!(from_value::<Requirement>(record).is_err());
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! A contract whose content is one `emery-example/1` fence is a recorded
//! [`Example`] of the one requirement it names, read by [`Contract::example`].
//! [`Example::mismatches`] compares what a replay [`Observed`] with it.

mod example;

pub use self::example::{
    Example, Given, MalformedExample, Message, Observed, Record, Reply, Request, Response, Then,
    When,
};

mod generated {
    #![allow(
        missing_docs,
        unsafe_code,
        clippy::pedantic,
        clippy::nursery,
        reason = "wit-bindgen generated bindings are not hand-maintained; the generated code cannot carry this workspace's lint posture"
    )]

    wit_bindgen::generate!({
        inline: "
            package emery:records;

            world records {
                import emery:spec/types@0.1.0;
            }
        ",
        path: "../../wit/spec",
        world: "emery:records/records",
        generate_all,
        // no function of the world uses the records, so each is generated
        // by request
        generate_unused_types: true,
        additional_derives: [PartialEq, Eq, serde::Serialize, serde::Deserialize],
        // only an empty specification is one: an empty requirement,
        // scenario, decision or contract breaks the rules each keeps
        additional_type_attributes: {
            "emery:spec/types@0.1.0/scenario": [#[serde(rename_all = "kebab-case", deny_unknown_fields)]],
            "emery:spec/types@0.1.0/requirement": [#[serde(rename_all = "kebab-case", deny_unknown_fields)]],
            "emery:spec/types@0.1.0/decision": [#[serde(rename_all = "kebab-case", deny_unknown_fields)]],
            "emery:spec/types@0.1.0/contract": [#[serde(rename_all = "kebab-case", deny_unknown_fields)]],
            "emery:spec/types@0.1.0/specification": [#[derive(Default)] #[serde(rename_all = "kebab-case", deny_unknown_fields)]],
        },
    });
}

// The generated interface, which the target axis binds its records through.
#[cfg(target_arch = "wasm32")]
pub(crate) use self::generated::emery::spec::types as wit;
pub use self::generated::emery::spec::types::{
    Contract, ContractId, Decision, DecisionId, Requirement, RequirementId, Scenario, ScenarioId,
    Specification,
};
