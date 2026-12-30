//! Parses `namespace:name@version` adapter references and loads components.
//!
//! Resolves each reference through the deployment plugin loader, verifies its
//! exported [`Axis`] interface and metadata version, and enforces digest pins.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt::{self, Display, Formatter};
use std::str::FromStr;

use anyhow::Context;
use emery_adapter::source::{self as source_adapter, SourceMetadata};
use emery_adapter::target::{self as target_adapter, TargetMetadata};
use emery_adapter::{ADAPTER_FAILURE, is_kebab};
use futures::future;
use omnia_sdk::plugins::{self, Release, Source};
use omnia_sdk::{Error, bad_request, server_error};
use serde::{Deserialize, Serialize};

/// The two kinds of adapter a run loads, each by the interface it exports.
///
/// A loaded component is held to its axis before any dispatch: one that does
/// not export the axis's interface is refused typed rather than trapping at
/// the first call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::Display)]
#[strum(serialize_all = "lowercase")]
pub enum Axis {
    /// A source adapter, exporting `emery:adapter/source`.
    Source,
    /// A target adapter, exporting `emery:adapter/target`.
    Target,
}

impl Axis {
    /// The interface each axis's component exports, source first.
    pub const INTERFACES: [&'static str; 2] =
        ["emery:adapter/source@0.1.0", "emery:adapter/target@0.1.0"];
    /// The words an `unsupported-version` refusal holds when an adapter was built for an older contract.
    ///
    /// [`require`](Self::require) raises it, so a caller can key a recovery
    /// hint on it.
    pub const OUTDATED: &'static str = "built for an older contract than";

    /// Returns the interface a component of this axis exports.
    #[must_use]
    pub const fn interface(self) -> &'static str {
        match self {
            Self::Source => Self::INTERFACES[0],
            Self::Target => Self::INTERFACES[1],
        }
    }

    /// Holds a loaded adapter's `exports` to this axis.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::BadRequest`]:
    ///
    /// - with code `unsupported-version` when `exports` names the axis's
    ///   interface at another version, naming the reference, both versions,
    ///   and [`OUTDATED`](Self::OUTDATED) when the adapter's is the older;
    /// - otherwise when `exports` lacks the axis's
    ///   [`interface`](Self::interface), naming the reference and the
    ///   interface it lacks.
    pub fn require(self, reference: &AdapterRef, exports: &[String]) -> Result<(), Error> {
        let interface = self.interface();
        if exports.iter().any(|export| export == interface) {
            return Ok(());
        }
        if let Some((exported, older)) = other_version(interface, exports) {
            let relation = if older { Self::OUTDATED } else { "built for a newer contract than" };
            return Err(Error::bad_request(
                "unsupported-version",
                format!(
                    "adapter `{reference}` exports `{exported}`, {relation} the `{interface}` this \
                     emery binds"
                ),
            ));
        }
        Err(bad_request!(
            "adapter `{reference}` is not a {self} adapter: it exports no `{interface}`"
        ))
    }
}

// The export naming `interface` at another version, and whether that version
// is older than `interface`'s.
fn other_version<'a>(interface: &str, exports: &'a [String]) -> Option<(&'a str, bool)> {
    let (name, ours) = interface.rsplit_once('@')?;
    let ours = semver::Version::parse(ours).ok()?;
    exports.iter().find_map(|export| {
        let version = export.strip_prefix(name)?.strip_prefix('@')?;
        let version = semver::Version::parse(version).ok()?;
        Some((export.as_str(), version < ours))
    })
}

/// An adapter reference: an exact package, `namespace:name@version`.
///
/// Parsing accepts that one form and nothing else — no default namespace, no
/// latest, no path, no bare name. [`Display`] is the reference as spelled,
/// which config serialises and a run dedupes loads by; [`name`] is the
/// package name, which a run binds a source under when the operator gives
/// none; [`guest`] is the name the adapter loads and dispatches as, the
/// reference without its version. A malformed reference parses as
/// [`omnia_sdk::ErrorKind::BadRequest`] with code `adapter-reference`.
///
/// [`name`]: Self::name
/// [`guest`]: Self::guest
///
/// # Examples
///
/// ```
/// use emery_engine::AdapterRef;
///
/// let adapter: AdapterRef = "emery:intent@1.0.0".parse()?;
/// assert_eq!(adapter.to_string(), "emery:intent@1.0.0");
/// assert_eq!(adapter.name(), "intent");
/// assert_eq!(adapter.guest(), "emery:intent");
///
/// assert!("intent@1.0.0".parse::<AdapterRef>().is_err());
/// assert!("emery:intent".parse::<AdapterRef>().is_err());
/// assert!("./intent.wasm".parse::<AdapterRef>().is_err());
/// # Ok::<(), omnia_sdk::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AdapterRef {
    /// The namespace the deployment routes to a registry, `emery` for a
    /// first-party adapter.
    pub namespace: String,
    /// The package name, the [`name`](Self::name) a run binds a source under.
    pub name: String,
    /// The exact version the store holds or the registry serves.
    pub version: semver::Version,
}

impl AdapterRef {
    /// Returns the package name, which a run binds a source under when the
    /// operator gives none.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the guest name this adapter loads and dispatches as: the
    /// reference without its version.
    #[must_use]
    pub fn guest(&self) -> String {
        format!("{}:{}", self.namespace, self.name)
    }

    /// Returns the loader source this reference loads at.
    ///
    /// The source names no registry: the deployment's store answers a
    /// release it holds, its routing of the namespace one it lacks, or the
    /// load is refused.
    #[must_use]
    pub fn source(&self, pin: Option<String>) -> Source {
        Source::Release(Release {
            reference: self.to_string(),
            registry: None,
            pin,
        })
    }
}

impl Display for AdapterRef {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}@{}", self.namespace, self.name, self.version)
    }
}

impl FromStr for AdapterRef {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Error> {
        let value = value.trim();
        if value.is_empty() {
            return Err(malformed("adapter reference is empty"));
        }
        if value.starts_with("https://github.com/") {
            return Err(malformed(format!("adapter `{value}`: GitHub URLs are not supported")));
        }
        let Some((package, version)) = value.rsplit_once('@') else {
            return Err(malformed(format!("adapter `{value}` names no version")));
        };
        let Some((namespace, name)) = package.split_once(':') else {
            return Err(malformed(format!("adapter `{value}` names no namespace")));
        };
        if !is_kebab(namespace) || !is_kebab(name) {
            return Err(malformed(format!("adapter `{value}` is not `namespace:name@version`")));
        }
        let version = semver::Version::parse(version).map_err(|err| {
            malformed(format!("adapter `{value}` has an invalid version `{version}`: {err}"))
        })?;

        Ok(Self {
            namespace: namespace.to_owned(),
            name: name.to_owned(),
            version,
        })
    }
}

// Every malformed reference shares one recovery: spell an exact package.
fn malformed(description: impl Into<String>) -> Error {
    Error::bad_request("adapter-reference", description)
}

// A decoder reports the refusal at the offending field, where the error's
// class and code would be noise.
impl TryFrom<String> for AdapterRef {
    type Error = String;

    fn try_from(value: String) -> Result<Self, String> {
        value.parse().map_err(|err: Error| err.description().to_owned())
    }
}

impl From<AdapterRef> for String {
    fn from(adapter: AdapterRef) -> Self {
        adapter.to_string()
    }
}

// What one adapter loaded as: the loader's dispatch id and the axis metadata.
#[derive(Debug, Clone)]
pub struct Loaded<M> {
    pub id: String,
    pub metadata: M,
}

// One release per guest name, under at most one digest per release.
pub struct SourceAdapters<'a>(BTreeMap<&'a AdapterRef, Option<&'a str>>);

impl<'a> SourceAdapters<'a> {
    pub fn new(
        adapters: impl IntoIterator<Item = (&'a AdapterRef, Option<&'a str>)>,
    ) -> Result<Self, Error> {
        let pins = distinct(adapters)?;
        let mut names = BTreeMap::new();
        for &adapter in pins.keys() {
            let guest = adapter.guest();
            if let Some(first) = names.insert(guest.clone(), adapter) {
                return Err(bad_request!(
                    "adapters `{first}` and `{adapter}` would both register as `{guest}`; a run loads \
                     one adapter per guest name"
                ));
            }
        }
        Ok(Self(pins))
    }

    pub async fn load(self) -> Result<BTreeMap<AdapterRef, Loaded<SourceMetadata>>, Error> {
        load_axis(Axis::Source, self.0, source_adapter::metadata).await
    }
}

pub async fn load_target(
    adapter: &AdapterRef, digest: Option<&str>,
) -> Result<Loaded<TargetMetadata>, Error> {
    let loaded = load_axis(Axis::Target, [(adapter, digest)], target_adapter::metadata).await?;
    loaded.into_values().next().ok_or_else(|| server_error!("adapter `{adapter}` was not loaded"))
}

// The metadata an axis declares, gated alike: each carries the minimum
// `emery` version the adapter requires.
trait Declared {
    fn emery_version(&self) -> Option<&str>;
}

impl Declared for SourceMetadata {
    fn emery_version(&self) -> Option<&str> {
        self.emery_version.as_deref()
    }
}

impl Declared for TargetMetadata {
    fn emery_version(&self) -> Option<&str> {
        self.emery_version.as_deref()
    }
}

async fn load_axis<'a, M: Declared>(
    axis: Axis, adapters: impl IntoIterator<Item = (&'a AdapterRef, Option<&'a str>)>,
    metadata: impl Fn(&str) -> M,
) -> Result<BTreeMap<AdapterRef, Loaded<M>>, Error> {
    // load all adapters in parallel
    let loaders = adapters.into_iter().map(|(adapter, pin)| async move {
        let plugin = acquire(adapter, pin).await?;
        Ok::<_, Error>((adapter, plugin))
    });
    let handles = future::try_join_all(loaders).await?;

    let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
        .with_context(|| format!("issue with emery version `{}`", env!("CARGO_PKG_VERSION")))?;

    // hold each adapter to its axis, gate its version, and record what it loaded as
    let mut loaded = BTreeMap::new();
    for (adapter, plugin) in handles {
        axis.require(adapter, &plugin.exports)?;
        let id = plugin.name;
        let metadata = metadata(&id);
        if let Some(declared) = metadata.emery_version() {
            require_version(&id, declared, &version)?;
        }

        tracing::debug!(%adapter, %id, "adapter loaded");

        loaded.insert(adapter.clone(), Loaded { id, metadata });
    }

    Ok(loaded)
}

async fn acquire(adapter: &AdapterRef, pin: Option<&str>) -> Result<plugins::Plugin, Error> {
    let source = adapter.source(pin.map(str::to_owned));
    plugins::load(source)
        .await
        .and_then(|outcome| {
            outcome.map_err(|conflict| Error::bad_request("refused", conflict.to_string()))
        })
        .map_err(|error| at_adapter(&error, adapter))
}

// One load per distinct reference, under one pin, every entry checked.
fn distinct<'a>(
    adapters: impl IntoIterator<Item = (&'a AdapterRef, Option<&'a str>)>,
) -> Result<BTreeMap<&'a AdapterRef, Option<&'a str>>, Error> {
    let mut pins: BTreeMap<&'a AdapterRef, Option<&'a str>> = BTreeMap::new();
    for (adapter, digest) in adapters {
        match pins.entry(adapter) {
            Entry::Vacant(slot) => {
                slot.insert(digest);
            }
            Entry::Occupied(mut slot) => {
                if let Some(again) = digest
                    && *slot.get_mut().get_or_insert(again) != again
                {
                    return Err(bad_request!("adapter `{adapter}` is pinned to two digests"));
                }
            }
        }
    }
    Ok(pins)
}

// The loader's refusal, as the entry that failed: class and code kept, the
// adapter named.
fn at_adapter(error: &Error, adapter: &AdapterRef) -> Error {
    crate::describe(error, |description| format!("{ADAPTER_FAILURE}{adapter}`: {description}"))
}

fn require_version(id: &str, declared: &str, running: &semver::Version) -> Result<(), Error> {
    let minimum = semver::Version::parse(declared).map_err(|err| {
        bad_request!("adapter `{id}` has an invalid `emery-version` `{declared}`: {err}")
    })?;

    if *running < minimum {
        return Err(Error::bad_request(
            "unsupported-version",
            format!("adapter `{id}` requires emery {minimum} or newer"),
        ));
    }

    Ok(())
}
