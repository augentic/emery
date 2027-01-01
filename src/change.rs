//! The engine's host capability for opening and using a change store.
//!
//! The host serves `local`, over the deployment's key-value and blob
//! storage, and `github`, over a native GitHub client whose writes it
//! journals in that key-value storage. Any other name is unavailable, and
//! no store falls back to another.
//!
//! The shipped runtime opens the `github` store to read alone: writing to
//! GitHub, a build's completion included, waits until a fine-grained token
//! with Issues read access is shown to read an issue's edit history, which
//! every write's check reads.

use std::sync::Arc;

use emery_change_github::{Github, Https};
use emery_change_host::Handle;
use emery_change_host::store::{
    self, Access, Delivery, Entry, Failure, Id, Milestone, Page, Request, Version,
};
use omnia::futures::future::BoxFuture;
use omnia::wasmtime::component::{Accessor, HasData, Linker, Resource, ResourceTable};
use omnia::{Grants, Host, HostCtx, Provides, StoreCtx};
use omnia_filesystem::Client;
use omnia_wasi_blobstore::BlobStoreClient;
use omnia_wasi_keyvalue::KeyValueClient;

/// The change stores supplied by the deployment.
pub trait ChangeClient: Send + Sync {
    /// Opens the store `name` names for one run, as [`open`] does.
    fn open(
        &self, name: String, destination: Option<String>, access: Access,
    ) -> BoxFuture<'static, Result<Handle, Failure>>;
}

// Why the shipped runtime refuses to write to the `github` store.
const WRITES_DISABLED: &str = "this build of Emery reads change requests from GitHub but does \
     not write them yet; keep changes you edit or build in the `local` store";

impl ChangeClient for Client {
    fn open(
        &self, name: String, destination: Option<String>, access: Access,
    ) -> BoxFuture<'static, Result<Handle, Failure>> {
        if name == "github" && !matches!(access, Access::Read) {
            return Box::pin(std::future::ready(Err(Failure::Invalid(WRITES_DISABLED.into()))));
        }
        let client = self.clone();
        let github = Github::from_env(Https);
        Box::pin(
            async move { open(&client, client.clone(), github, &name, destination, access).await },
        )
    }
}

/// Opens the store `name` names over the deployment's storage and GitHub client.
///
/// # Errors
///
/// - [`Failure::Unavailable`] for a name the host serves no store for.
/// - [`Failure::Invalid`] for `local` with a destination, or `github`
///   without one.
/// - Each [`Failure`] the store's own opening returns.
pub async fn open(
    keys: &dyn KeyValueClient, blobs: impl BlobStoreClient + 'static, github: Github, name: &str,
    destination: Option<String>, access: Access,
) -> Result<Handle, Failure> {
    match (name, destination) {
        ("local", None) => Ok(Handle::new(emery_change_local::Store::open(keys, blobs).await?)),
        ("local", Some(_)) => Err(Failure::Invalid("the local store takes no repository".into())),
        ("github", Some(destination)) => {
            let journal = keys
                .open_bucket("default".into())
                .await
                .map_err(|_storage| Failure::Unavailable)?;
            let store =
                emery_change_github::Store::open(github, journal, &destination, access).await?;
            Ok(Handle::new(store))
        }
        ("github", None) => Err(Failure::Invalid(
            "the github store needs a repository, as `[change] repository`".into(),
        )),
        _ => Err(Failure::Unavailable),
    }
}

/// The native host for `emery:change/store`.
pub struct WasiChange;

/// One guest's access to the change store and its open handles.
pub struct View<'a> {
    client: &'a dyn ChangeClient,
    table: &'a mut ResourceTable,
}

impl HasData for WasiChange {
    type Data<'a> = View<'a>;
}

impl HostCtx for WasiChange {
    type Borrow<'a> = &'a dyn ChangeClient;

    fn view<'a>(
        client: Self::Borrow<'a>, table: &'a mut ResourceTable, _grants: &'a Arc<Grants>,
    ) -> Self::Data<'a> {
        View { client, table }
    }
}

impl<B: Provides<Self>> Host<B> for WasiChange {
    fn packages() -> &'static [&'static str] {
        &["emery:change"]
    }

    fn add_to_linker(linker: &mut Linker<StoreCtx<B>>) -> omnia::anyhow::Result<()> {
        Ok(store::add_to_linker::<_, Self>(linker, StoreCtx::view::<Self>)?)
    }
}

impl store::Host for View<'_> {}

impl store::HostStore for View<'_> {
    fn conditional_update(&mut self, handle: Resource<Handle>) -> bool {
        self.table.get(&handle).is_ok_and(|store| store.backend().conditional_update())
    }

    fn drop(&mut self, handle: Resource<Handle>) -> omnia::wasmtime::Result<()> {
        self.table.delete(handle)?;
        Ok(())
    }
}

impl<T> store::HostWithStore<T> for WasiChange {
    async fn open(
        accessor: &Accessor<T, Self>, name: String, destination: Option<String>, access: Access,
    ) -> Result<Resource<Handle>, Failure> {
        let opening = accessor.with(|mut view| view.get().client.open(name, destination, access));
        let store = opening.await?;
        accessor.with(|mut view| view.get().table.push(store)).map_err(|_full| Failure::Unavailable)
    }
}

fn lookup<T>(
    accessor: &Accessor<T, WasiChange>, handle: &Resource<Handle>,
) -> Result<Handle, Failure> {
    accessor
        .with(|mut access| access.get().table.get(handle).cloned())
        .map_err(|_invalid| Failure::Denied)
}

impl<T> store::HostStoreWithStore<T> for WasiChange {
    async fn create(
        accessor: &Accessor<T, Self>, handle: Resource<Handle>, request: Request, digest: String,
        milestone_of: Option<Id>,
    ) -> Result<Entry, Failure> {
        lookup(accessor, &handle)?.backend().create(request, digest, milestone_of).await
    }

    async fn read(
        accessor: &Accessor<T, Self>, handle: Resource<Handle>, id: Id,
    ) -> Result<Entry, Failure> {
        lookup(accessor, &handle)?.backend().read(id).await
    }

    async fn milestones(
        accessor: &Accessor<T, Self>, handle: Resource<Handle>, id: Id,
    ) -> Result<Vec<Milestone>, Failure> {
        lookup(accessor, &handle)?.backend().milestones(id).await
    }

    async fn list(
        accessor: &Accessor<T, Self>, handle: Resource<Handle>, target: String,
        cursor: Option<String>, limit: u32,
    ) -> Result<Page, Failure> {
        lookup(accessor, &handle)?.backend().list(&target, cursor.as_deref(), limit).await
    }

    async fn update(
        accessor: &Accessor<T, Self>, handle: Resource<Handle>, id: Id, expected: Version,
        request: Request, digest: String,
    ) -> Result<Entry, Failure> {
        lookup(accessor, &handle)?.backend().update(id, &expected, request, digest).await
    }

    async fn abandon(
        accessor: &Accessor<T, Self>, handle: Resource<Handle>, id: Id, expected: Version,
    ) -> Result<(), Failure> {
        lookup(accessor, &handle)?.backend().abandon(id, &expected).await
    }

    async fn complete(
        accessor: &Accessor<T, Self>, handle: Resource<Handle>, built: Delivery, expected: Version,
    ) -> Result<(), Failure> {
        lookup(accessor, &handle)?.backend().complete(built, &expected).await
    }
}
