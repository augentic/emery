//! Defines source-adapter inputs, outputs, and the host import surface.
//!
//! [`SourceInput`] identifies the source to read. An adapter returns
//! [`Evidence`], whose claims are validated by [`Evidence::findings`].
//! The engine guest invokes loaded adapters through [`metadata`] and
//! [`extract`].
//!
//! On WebAssembly targets, `export` contains the guest interface implemented
//! by an adapter.

#[cfg(target_arch = "wasm32")]
mod bindings;
mod capability;
mod evidence;
#[cfg(not(target_arch = "wasm32"))]
mod unlinked;

#[cfg(target_arch = "wasm32")]
pub use bindings::export;
#[cfg(target_arch = "wasm32")]
pub(crate) use bindings::types;
pub use capability::{SourceContent, SourceInput, SourceMetadata};
pub use evidence::{
    Anchor, BadAnchor, CLAIM_ID_REGEX, Claim, ClaimKind, Evidence, SourceKind, UnclearWithdrawal,
};
use omnia_sdk::Error;

#[cfg(target_arch = "wasm32")]
use self::bindings as host;
#[cfg(not(target_arch = "wasm32"))]
use self::unlinked as host;

/// Returns the metadata the adapter registered as `id` declares.
///
/// # Panics
///
/// Panics when called off `wasm32`, where the host import is not linked.
#[must_use]
pub fn metadata(id: &str) -> SourceMetadata {
    host::metadata(id)
}

/// Extracts evidence from `input` using the adapter registered as `id`.
///
/// An input refusal is [`omnia_sdk::ErrorKind::BadRequest`]; any other adapter failure is
/// [`omnia_sdk::ErrorKind::BadGateway`].
///
/// # Errors
///
/// Returns [`Error`] when the adapter refuses the call or the answer fails
/// validation.
///
/// # Panics
///
/// Panics when called off `wasm32`, where the host import is not linked.
pub async fn extract(id: &str, input: &SourceInput) -> Result<Evidence, Error> {
    host::extract(id, input).await
}
