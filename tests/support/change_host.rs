//! Links the engine guest's change store over a test deployment's own keyvalue and blobstore, as `src/main.rs` does.

use emery_change_github::{Github, HeaderValue, Transport};
use emery_change_host::Handle;
use emery_change_host::store::{Access, Failure};
use omnia::futures::future::BoxFuture;
use omnia::{HostCtx, Provides};
use omnia_test::host::Backends;
use omnia_wasi_blobstore::BlobStoreClient;
use omnia_wasi_keyvalue::KeyValueClient;

#[path = "../../src/change.rs"]
mod change;

pub use change::{ChangeClient, WasiChange};

impl<M, K, B, D, S, V, G, I, O, C> ChangeClient for Backends<M, K, B, D, S, V, G, I, O, C>
where
    K: KeyValueClient + Clone,
    B: BlobStoreClient + Clone,
    Self: omnia::Backends,
{
    fn open(
        &self, name: String, destination: Option<String>, access: Access,
    ) -> BoxFuture<'static, Result<Handle, Failure>> {
        let keys = self.keyvalue.clone();
        let blobs = self.blobstore.clone();
        let github = Github::new(Offline, None);
        Box::pin(
            async move { change::open(&keys, blobs, github, &name, destination, access).await },
        )
    }
}

// These suites script no GitHub exchange, and their client holds no
// credential, so a run that opens the GitHub store is denied before it
// sends anything.
struct Offline;

impl Transport for Offline {
    fn send(
        &self, _authorization: HeaderValue, _request: serde_json::Value,
    ) -> BoxFuture<'_, Result<(u16, serde_json::Value), Failure>> {
        Box::pin(std::future::ready(Err(Failure::Unavailable)))
    }
}

impl<M, K, B, D, S, V, G, I, O, C> Provides<WasiChange> for Backends<M, K, B, D, S, V, G, I, O, C>
where
    Self: ChangeClient + omnia::Backends,
{
    fn borrow(&mut self) -> <WasiChange as HostCtx>::Borrow<'_> {
        self
    }
}
