//! Reads a recorded example: a contract whose content is one `emery-example/1` fence.
//!
//! An example states one stimulus and what must follow it, as a source
//! recorded or agreed it before any build. It names exactly one requirement.
//! Its contract id is its name. Any content whose first fence's info string
//! starts with `emery-example` is reserved: it is an example or it is
//! malformed, never a definition.
//!
//! # Examples
//!
//! ```
//! use emery_adapter::spec::{Contract, When};
//!
//! let contract = Contract {
//!     id: "CON-001".into(),
//!     name: "Count two".into(),
//!     description: "Two visible orders are counted.".into(),
//!     requirements: vec!["REQ-002".into()],
//!     content: "```emery-example/1\n{\"when\": {\"request\": {\"method\": \"GET\", \"path\": \"/orders\"}}, \"then\": {\"response\": {\"status\": 200, \"body\": {\"orderCount\": 2}}}}\n```".into(),
//! };
//! let example = contract.example()?.expect("an example");
//! assert!(matches!(example.when, When::Request(_)));
//! assert_eq!(example.then.response.map(|response| response.status), Some(200));
//! # Ok::<(), emery_adapter::spec::MalformedExample>(())
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error as StdError;
use std::fmt::{self, Display, Formatter};
use std::marker::PhantomData;

use fluent_uri::Uri;
use serde::de::value::MapAccessDeserializer;
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::Contract;

const EXAMPLE_INFO: &str = "emery-example/1";

// Every info string starting with this is a recorded example's, in some
// version, so a wrong version is refused rather than read as a definition.
const RESERVED: &str = "emery-example";

/// One recorded example: the state before, one stimulus, and what must follow.
///
/// Values compare as JSON. In JSON each field is named in kebab-case, and an
/// unknown field is refused. [`Contract::example`] applies every rule;
/// deserializing directly skips the cross-field rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Example {
    /// The state the service holds before the stimulus.
    #[serde(default, deserialize_with = "object")]
    pub given: Given,
    /// The one stimulus.
    pub when: When,
    /// What must follow the stimulus.
    #[serde(deserialize_with = "object")]
    pub then: Then,
}

/// The state a service holds before an example's stimulus.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Given {
    /// The records stored before the stimulus; empty when none.
    #[serde(default, deserialize_with = "objects", skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<Record>,
    /// The upstream replies the service receives to its outgoing HTTP requests; empty when none.
    ///
    /// One method and URL appear at most once. A request the service sends
    /// to a method and URL no reply names has no recorded answer.
    #[serde(default, deserialize_with = "objects", skip_serializing_if = "Vec::is_empty")]
    pub http: Vec<Reply>,
}

/// An upstream reply: the response the service receives when it sends a request to a URL.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Reply {
    /// The method of the request, one nonempty word of uppercase ASCII letters: `GET`.
    pub method: String,
    /// The absolute `http` or `https` URL the request is sent to.
    pub url: String,
    /// The response the service receives.
    #[serde(deserialize_with = "object")]
    pub response: Response,
}

/// One stored record: a value under a key in a named store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Record {
    /// The store's name, as the service names it.
    pub store: String,
    /// The record's key within the store.
    pub key: String,
    /// The record's value.
    pub value: Value,
}

/// The one stimulus of an example: a request or a delivered message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum When {
    /// A request the service answers.
    Request(#[serde(deserialize_with = "object")] Request),
    /// A message delivered to the service.
    Message(#[serde(deserialize_with = "object")] Message),
}

/// A request an example sends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Request {
    /// The method, one nonempty word of uppercase ASCII letters: `GET`.
    pub method: String,
    /// The path and any query, led by `/`.
    pub path: String,
    /// The headers sent, by name.
    #[serde(default, deserialize_with = "headers", skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// The JSON body sent, absent when none.
    #[serde(default, deserialize_with = "body", skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
}

/// A message: a payload under a topic.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Message {
    /// The topic it is delivered or published under.
    pub topic: String,
    /// The JSON payload.
    pub payload: Value,
}

/// What must follow an example's stimulus.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Then {
    /// The response a request is answered with; required for a request,
    /// refused for a message.
    #[serde(default, deserialize_with = "response", skip_serializing_if = "Option::is_none")]
    pub response: Option<Response>,
    /// Records that must be stored afterwards; empty when none is named.
    #[serde(default, deserialize_with = "objects", skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<Record>,
    /// The exact ordered list of messages sent, absent when they are not
    /// part of the example. An empty list means none is sent.
    #[serde(default, deserialize_with = "messages", skip_serializing_if = "Option::is_none")]
    pub messages: Option<Vec<Message>>,
}

/// A response: the one a request must be answered with, one observed, or an upstream reply.
///
/// Header names compare case-insensitively, and a header the response
/// carries that the example does not name is no mismatch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Response {
    /// The status code.
    pub status: u16,
    /// The headers it must carry, by name.
    #[serde(default, deserialize_with = "headers", skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// The JSON body it must carry, absent when the body is not part of the example.
    #[serde(default, deserialize_with = "body", skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
}

/// What followed one replay of an example, as the adapter's code observed it.
///
/// The adapter starts the service from the example's `given` state, sends
/// its `when`, and records what followed. [`Example::mismatches`] compares
/// it with the example's `then`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Observed {
    /// The response the request was answered with; absent for a message,
    /// or where none came.
    #[serde(default, deserialize_with = "response", skip_serializing_if = "Option::is_none")]
    pub response: Option<Response>,
    /// The records read back afterwards: at least each one the example
    /// names.
    #[serde(default, deserialize_with = "objects", skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<Record>,
    /// Every message sent, in order; absent where the adapter did not
    /// capture them.
    #[serde(default, deserialize_with = "messages", skip_serializing_if = "Option::is_none")]
    pub messages: Option<Vec<Message>>,
}

/// Why a contract reserved for a recorded example is not one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MalformedExample(String);

impl Display for MalformedExample {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl StdError for MalformedExample {}

impl Contract {
    /// Returns whether the content is reserved for a recorded example, well formed or not.
    ///
    /// It is when the info string of its first fence starts with
    /// `emery-example`. A reserved contract is never a definition.
    #[must_use]
    pub fn is_example(&self) -> bool {
        self.content.lines().find_map(fence).is_some_and(|(_, info)| info.starts_with(RESERVED))
    }

    /// Returns the recorded example the contract holds, `None` for a definition.
    ///
    /// # Errors
    ///
    /// Returns [`MalformedExample`] when the contract
    /// [`is_example`](Self::is_example) but its content is not exactly one
    /// `emery-example/1` fence holding one [`Example`] as JSON, the example
    /// breaks a rule its fields' docs state, or the contract does not name
    /// exactly one requirement.
    pub fn example(&self) -> Result<Option<Example>, MalformedExample> {
        if !self.is_example() {
            return Ok(None);
        }
        let refuse = |reason: String| MalformedExample(format!("`{}` {reason}", self.id));
        let body = fenced(&self.content).map_err(refuse)?;
        let Object(example): Object<Example> = serde_json::from_str(body)
            .map_err(|err| refuse(format!("is not a recorded example: {err}")))?;
        example
            .validate()
            .map_err(|reason| refuse(format!("is not a recorded example: {reason}")))?;
        if self.requirements.len() != 1 {
            return Err(refuse(format!(
                "is a recorded example naming {} requirements; it names exactly one",
                self.requirements.len()
            )));
        }
        Ok(Some(example))
    }
}

impl Example {
    /// Returns each way `observed` departs from what must follow, one line each; empty when it matches.
    ///
    /// - A request needs an observed response with the same status, each
    ///   header the example names, its name matched case-insensitively and
    ///   its value exactly, and the same JSON body where the example names
    ///   one, an explicit `null` included.
    /// - Each record the example names must be read back under its store
    ///   and key with the same JSON value.
    /// - Where the example lists messages, exactly those must be sent, in
    ///   order.
    ///
    /// What the example does not name is not compared.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::spec::{Contract, Observed, Response};
    /// use serde_json::json;
    ///
    /// let contract = Contract {
    ///     id: "CON-001".into(),
    ///     name: "Count two".into(),
    ///     description: "Two visible orders are counted.".into(),
    ///     requirements: vec!["REQ-002".into()],
    ///     content: "```emery-example/1\n{\"when\": {\"request\": {\"method\": \"GET\", \"path\": \"/orders\"}}, \"then\": {\"response\": {\"status\": 200, \"body\": {\"orderCount\": 2}}}}\n```".into(),
    /// };
    /// let example = contract.example()?.expect("an example");
    /// let observed = Observed {
    ///     response: Some(Response {
    ///         status: 200,
    ///         headers: Default::default(),
    ///         body: Some(json!({"orderCount": 1})),
    ///     }),
    ///     ..Observed::default()
    /// };
    /// assert_eq!(
    ///     example.mismatches(&observed),
    ///     [r#"response body: expected {"orderCount":2}, observed {"orderCount":1}"#]
    /// );
    /// # Ok::<(), emery_adapter::spec::MalformedExample>(())
    /// ```
    #[must_use]
    pub fn mismatches(&self, observed: &Observed) -> Vec<String> {
        let mut mismatches = Vec::new();

        // the response a request is answered with
        if let (When::Request(_), Some(expected)) = (&self.when, &self.then.response) {
            match &observed.response {
                None => mismatches.push("no response was observed".to_owned()),
                Some(response) => {
                    if response.status != expected.status {
                        mismatches.push(format!(
                            "response status: expected {}, observed {}",
                            expected.status, response.status
                        ));
                    }
                    for (name, value) in &expected.headers {
                        let held = response
                            .headers
                            .iter()
                            .find(|(held, _)| held.eq_ignore_ascii_case(name))
                            .map(|(_, held)| held);
                        match held {
                            None => mismatches.push(format!(
                                "response header `{name}`: expected {value:?}, observed none"
                            )),
                            Some(held) if held != value => mismatches.push(format!(
                                "response header `{name}`: expected {value:?}, observed {held:?}"
                            )),
                            Some(_) => {}
                        }
                    }
                    if let Some(body) = &expected.body
                        && response.body.as_ref() != Some(body)
                    {
                        mismatches.push(format!(
                            "response body: expected {body}, observed {}",
                            response
                                .body
                                .as_ref()
                                .map_or_else(|| "none".to_owned(), ToString::to_string)
                        ));
                    }
                }
            }
        }

        // the records that must be stored afterwards
        for record in &self.then.records {
            let held = observed
                .records
                .iter()
                .find(|held| held.store == record.store && held.key == record.key);
            match held {
                None => mismatches.push(format!(
                    "record `{}` in `{}`: expected {}, observed none",
                    record.key, record.store, record.value
                )),
                Some(held) if held.value != record.value => mismatches.push(format!(
                    "record `{}` in `{}`: expected {}, observed {}",
                    record.key, record.store, record.value, held.value
                )),
                Some(_) => {}
            }
        }

        // the exact ordered messages sent
        if let Some(expected) = &self.then.messages {
            let listed = |messages: &[Message]| {
                serde_json::to_string(messages).unwrap_or_else(|err| format!("<{err}>"))
            };
            match &observed.messages {
                None => mismatches.push(format!(
                    "messages: expected {}, observed none: the messages sent were not captured",
                    listed(expected)
                )),
                Some(sent) if sent != expected => mismatches.push(format!(
                    "messages: expected {}, observed {}",
                    listed(expected),
                    listed(sent)
                )),
                Some(_) => {}
            }
        }
        mismatches
    }

    // The rules serde cannot express.
    fn validate(&self) -> Result<(), String> {
        for record in self.given.records.iter().chain(&self.then.records) {
            record.validate()?;
        }
        let mut replied = BTreeSet::new();
        for reply in &self.given.http {
            reply.validate()?;
            if !replied.insert((reply.method.as_str(), reply.url.as_str())) {
                return Err(format!(
                    "the reply to `{} {}` is recorded more than once",
                    reply.method, reply.url
                ));
            }
        }
        match &self.when {
            When::Request(request) => {
                method(&request.method)?;
                if !request.path.starts_with('/') {
                    return Err(format!("path `{}` is not led by `/`", request.path));
                }
                let Some(response) = &self.then.response else {
                    return Err("a request states no `then.response`".to_owned());
                };
                status(response.status)?;
            }
            When::Message(message) => {
                message.validate()?;
                if self.then.response.is_some() {
                    return Err(
                        "a delivered message is answered with no `then.response`".to_owned()
                    );
                }
            }
        }
        for message in self.then.messages.iter().flatten() {
            message.validate()?;
        }
        Ok(())
    }
}

impl Record {
    fn validate(&self) -> Result<(), String> {
        if self.store.trim().is_empty() || self.key.trim().is_empty() {
            return Err("a record names an empty `store` or `key`".to_owned());
        }
        Ok(())
    }
}

impl Message {
    fn validate(&self) -> Result<(), String> {
        if self.topic.trim().is_empty() {
            return Err("a message names an empty `topic`".to_owned());
        }
        Ok(())
    }
}

impl Reply {
    fn validate(&self) -> Result<(), String> {
        method(&self.method)?;
        let absolute = Uri::parse(self.url.as_str()).is_ok_and(|uri| {
            ["http", "https"]
                .iter()
                .any(|scheme| uri.scheme().as_str().eq_ignore_ascii_case(scheme))
                && uri.authority().is_some_and(|authority| !authority.host().is_empty())
        });
        if !absolute {
            return Err(format!(
                "upstream URL `{}` is not an absolute `http` or `https` URL",
                self.url
            ));
        }
        status(self.response.status)
    }
}

fn method(method: &str) -> Result<(), String> {
    if method.is_empty() || !method.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Err(format!("method `{method}` is not one upper-case word"));
    }
    Ok(())
}

fn status(status: u16) -> Result<(), String> {
    if !(100..=599).contains(&status) {
        return Err(format!("status `{status}` is no HTTP status"));
    }
    Ok(())
}

// Serde also accepts positional arrays for named structs. Only payloads,
// bodies and record values can have arbitrary JSON shapes.
#[derive(Deserialize)]
#[serde(transparent, bound(deserialize = "T: Deserialize<'de>"))]
struct Object<T>(#[serde(deserialize_with = "object")] T);

fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(input: D) -> Result<T, D::Error> {
    struct Fields<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Fields<T> {
        type Value = T;

        fn expecting(&self, f: &mut Formatter<'_>) -> fmt::Result {
            f.write_str("a JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    input.deserialize_map(Fields(PhantomData))
}

fn objects<'de, D: Deserializer<'de>, T: Deserialize<'de>>(input: D) -> Result<Vec<T>, D::Error> {
    let items = Vec::<Object<T>>::deserialize(input)?;
    Ok(items.into_iter().map(|Object(item)| item).collect())
}

// Only an omitted field takes the default `None`. A JSON null is a body,
// but neither a response nor a list of messages.
fn body<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(input).map(Some)
}

fn response<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Response>, D::Error> {
    object(input).map(Some)
}

fn messages<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Vec<Message>>, D::Error> {
    objects(input).map(Some)
}

// Check names before a map can replace a repeated key.
fn headers<'de, D: Deserializer<'de>>(input: D) -> Result<BTreeMap<String, String>, D::Error> {
    struct Headers;

    impl<'de> Visitor<'de> for Headers {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, f: &mut Formatter<'_>) -> fmt::Result {
            f.write_str("an object of header names and values")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut seen = BTreeSet::new();
            let mut headers = BTreeMap::new();
            while let Some(name) = map.next_key::<String>()? {
                if name.trim().is_empty() {
                    return Err(de::Error::custom("a header has an empty name"));
                }
                if !seen.insert(name.to_ascii_lowercase()) {
                    return Err(de::Error::custom(format!(
                        "header `{name}` is named more than once"
                    )));
                }
                headers.insert(name, map.next_value()?);
            }
            Ok(headers)
        }
    }

    input.deserialize_map(Headers)
}

fn fence(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start();
    let marker = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = line.trim_start_matches(marker);
    let width = line.len() - rest.len();
    (width >= 3).then(|| (&line[..width], rest.trim()))
}

// The body of the content's one fence, which must be all of it.
fn fenced(content: &str) -> Result<&str, String> {
    let content = content.trim();
    let Some((opening, rest)) = content.split_once('\n') else {
        return Err("is a recorded example with no body".to_owned());
    };
    let Some((marker, info)) = fence(opening) else {
        return Err("holds text before its recorded example's fence".to_owned());
    };
    if info != EXAMPLE_INFO {
        return Err(format!(
            "is reserved for a recorded example, but `{info}` is not `{EXAMPLE_INFO}`"
        ));
    }
    let Some((body, _)) = rest.rsplit_once('\n').filter(|(_, closing)| {
        fence(closing).is_some_and(|(end, info)| end.starts_with(marker) && info.is_empty())
    }) else {
        return Err(
            "holds text after its recorded example's fence, or leaves it unclosed".to_owned()
        );
    };
    if body.lines().any(|line| fence(line).is_some()) {
        return Err("holds more than one fence; a recorded example is exactly one".to_owned());
    }
    Ok(body)
}
