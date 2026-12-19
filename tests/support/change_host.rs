//! Links the engine guest's change store over a test deployment's own keyvalue and blobstore, as `src/main.rs` does.

use emery_change_local::Store;
use emery_change_local::store::Failure;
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
    fn open(&self) -> BoxFuture<'static, Result<Store, Failure>> {
        let keys = self.keyvalue.clone();
        let blobs = self.blobstore.clone();
        Box::pin(async move { Store::open(&keys, &blobs).await })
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
