//! The engine's host capability for opening and using a change store.

use std::sync::Arc;

use emery_change_local::Store;
use emery_change_local::store::{self, Delivery, Entry, Failure, Id, Page, Request, Version};
use omnia::futures::future::BoxFuture;
use omnia::wasmtime::component::{Accessor, HasData, Linker, Resource, ResourceTable};
use omnia::{Grants, Host, HostCtx, Provides, StoreCtx};
use omnia_filesystem::Client;

/// The change store supplied by the deployment.
pub trait ChangeClient: Send + Sync {
    /// Opens the local store for one run.
    fn open(&self) -> BoxFuture<'static, Result<Store, Failure>>;
}

impl ChangeClient for Client {
    fn open(&self) -> BoxFuture<'static, Result<Store, Failure>> {
        let client = self.clone();
        Box::pin(async move { Store::open(&client, client.clone()).await })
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
    fn drop(&mut self, handle: Resource<Store>) -> omnia::wasmtime::Result<()> {
        self.table.delete(handle)?;
        Ok(())
    }
}

impl<T> store::HostWithStore<T> for WasiChange {
    async fn open(accessor: &Accessor<T, Self>, name: String) -> Result<Resource<Store>, Failure> {
        if name != "local" {
            return Err(Failure::Unavailable);
        }
        let opening = accessor.with(|mut access| access.get().client.open());
        let store = opening.await?;
        accessor
            .with(|mut access| access.get().table.push(store))
            .map_err(|_full| Failure::Unavailable)
    }
}

fn lookup<T>(
    accessor: &Accessor<T, WasiChange>, handle: &Resource<Store>,
) -> Result<Store, Failure> {
    accessor
        .with(|mut access| access.get().table.get(handle).cloned())
        .map_err(|_invalid| Failure::Denied)
}

impl<T> store::HostStoreWithStore<T> for WasiChange {
    async fn create(
        accessor: &Accessor<T, Self>, handle: Resource<Store>, request: Request, digest: String,
    ) -> Result<Entry, Failure> {
        lookup(accessor, &handle)?.create(request, digest).await
    }

    async fn read(
        accessor: &Accessor<T, Self>, handle: Resource<Store>, id: Id,
    ) -> Result<Entry, Failure> {
        lookup(accessor, &handle)?.read(id).await
    }

    async fn list(
        accessor: &Accessor<T, Self>, handle: Resource<Store>, target: String,
        cursor: Option<String>, limit: u32,
    ) -> Result<Page, Failure> {
        lookup(accessor, &handle)?.list(&target, cursor.as_deref(), limit).await
    }

    async fn update(
        accessor: &Accessor<T, Self>, handle: Resource<Store>, id: Id, expected: Version,
        request: Request, digest: String,
    ) -> Result<Entry, Failure> {
        lookup(accessor, &handle)?.update(id, &expected, request, digest).await
    }

    async fn abandon(
        accessor: &Accessor<T, Self>, handle: Resource<Store>, id: Id, expected: Version,
    ) -> Result<(), Failure> {
        lookup(accessor, &handle)?.abandon(id, &expected).await
    }

    async fn complete(
        accessor: &Accessor<T, Self>, handle: Resource<Store>, built: Delivery, expected: Version,
    ) -> Result<(), Failure> {
        lookup(accessor, &handle)?.complete(built, &expected).await
    }
}
