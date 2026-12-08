//! In-memory staging through the same keyvalue and blobstore handles the engine uses.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use emery_engine::{STAGED_CONTAINER, STAGED_KEY};
use omnia::futures::FutureExt;
use omnia_test::host::{Backends, STATE_BUCKET};
use omnia_wasi_blobstore::{BlobStoreClient, BlobStoreDefault, Container, FutureResult};
use omnia_wasi_keyvalue::{KeyValueClient, KeyValueDefault, Lifetime};
use serde_json::Value;

const ADAPTERS_CONTAINER: &str = "adapters";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub state: BTreeMap<String, Vec<u8>>,
    containers: BTreeSet<String>,
    pub objects: BTreeMap<String, Vec<u8>>,
}

#[derive(Clone, Debug)]
pub struct TrackedBlobStore {
    inner: BlobStoreDefault,
    containers: Arc<Mutex<BTreeSet<String>>>,
}

impl TrackedBlobStore {
    fn new(inner: BlobStoreDefault) -> Self {
        Self {
            inner,
            containers: Arc::default(),
        }
    }

    fn containers(&self) -> BTreeSet<String> {
        self.containers.lock().expect("containers").clone()
    }
}

impl BlobStoreClient for TrackedBlobStore {
    fn create_container(&self, name: String) -> FutureResult<Arc<dyn Container>> {
        let inner = self.inner.clone();
        let containers = Arc::clone(&self.containers);
        async move {
            let container = inner.create_container(name.clone()).await?;
            containers.lock().expect("containers").insert(name);
            Ok(container)
        }
        .boxed()
    }

    fn get_container(&self, name: String) -> FutureResult<Arc<dyn Container>> {
        self.inner.get_container(name)
    }

    fn delete_container(&self, name: String) -> FutureResult<()> {
        let inner = self.inner.clone();
        let containers = Arc::clone(&self.containers);
        async move {
            inner.delete_container(name.clone()).await?;
            containers.lock().expect("containers").remove(&name);
            Ok(())
        }
        .boxed()
    }

    fn container_exists(&self, name: String) -> FutureResult<bool> {
        self.inner.container_exists(name)
    }
}

#[derive(Clone, Debug)]
pub struct Storage {
    keyvalue: KeyValueDefault,
    blobstore: TrackedBlobStore,
}

impl Storage {
    #[must_use]
    pub fn from_backends(backends: &Backends) -> Self {
        Self {
            keyvalue: backends.keyvalue.clone(),
            blobstore: TrackedBlobStore::new(backends.blobstore.clone()),
        }
    }

    #[must_use]
    pub fn keyvalue(&self) -> KeyValueDefault {
        self.keyvalue.clone()
    }

    #[must_use]
    pub fn blobstore(&self) -> TrackedBlobStore {
        self.blobstore.clone()
    }

    pub async fn insert_state(&self, key: &str, value: &[u8]) {
        let bucket = self.open_bucket().await;
        bucket
            .set(key.to_owned(), value.to_vec(), Lifetime::Keep(None), None)
            .await
            .expect("write state")
            .expect("written");
    }

    pub async fn insert_object(&self, container: &str, name: &str, value: &[u8]) {
        let container =
            self.blobstore.create_container(container.to_owned()).await.expect("create container");
        container
            .write_data(name.to_owned(), value.to_vec().into(), None)
            .await
            .expect("write object")
            .expect("an unconditional write lands");
    }

    pub async fn state(&self, key: &str) -> Option<Vec<u8>> {
        let bucket = self.open_bucket().await;
        bucket.get(key.to_owned()).await.expect("read state").map(|entry| entry.value)
    }

    pub async fn list_objects(&self, container: &str) -> Vec<String> {
        if !self.blobstore.container_exists(container.to_owned()).await.unwrap_or(false) {
            return Vec::new();
        }
        let container =
            self.blobstore.get_container(container.to_owned()).await.expect("open container");
        let page = container.list_objects(String::new(), None).await.expect("list objects");
        page.objects.into_iter().map(|object| object.name).collect()
    }

    pub async fn object(&self, container: &str, name: &str) -> Option<Vec<u8>> {
        if !self.blobstore.container_exists(container.to_owned()).await.unwrap_or(false) {
            return None;
        }
        let container = self.blobstore.get_container(container.to_owned()).await.ok()?;
        container
            .get_data(name.to_owned(), 0..u64::MAX)
            .await
            .ok()
            .flatten()
            .map(|bytes| bytes.to_vec())
    }

    pub async fn snapshot(&self) -> Snapshot {
        let mut snap = Snapshot::default();
        let bucket = self.open_bucket().await;
        for key in bucket.keys().await.expect("list state keys") {
            if let Some(entry) = bucket.get(key.clone()).await.expect("read state") {
                snap.state.insert(key, entry.value);
            }
        }

        let mut containers = self.blobstore.containers();
        containers.insert(STAGED_CONTAINER.to_owned());
        containers.insert(ADAPTERS_CONTAINER.to_owned());
        for key in snap.state.keys() {
            if let Some((prefix, _)) = key.rsplit_once('/') {
                containers.insert(format!("{prefix}/{STAGED_CONTAINER}"));
                containers.insert(format!("{prefix}/{ADAPTERS_CONTAINER}"));
            }
        }
        for name in containers {
            if !self.blobstore.container_exists(name.clone()).await.unwrap_or(false) {
                continue;
            }
            snap.containers.insert(name.clone());
            let container =
                self.blobstore.get_container(name.clone()).await.expect("open container");
            let mut after = None;
            loop {
                let page = container
                    .list_objects(String::new(), after.clone())
                    .await
                    .expect("list objects");
                for object in page.objects {
                    if let Some(bytes) =
                        container.get_data(object.name.clone(), 0..u64::MAX).await.ok().flatten()
                    {
                        snap.objects.insert(format!("{name}/{}", object.name), bytes.to_vec());
                    }
                }
                match page.next {
                    Some(cursor) => after = Some(cursor),
                    None => break,
                }
            }
        }
        snap
    }

    async fn open_bucket(&self) -> Arc<dyn omnia_wasi_keyvalue::Bucket> {
        self.keyvalue.open_bucket(STATE_BUCKET.to_owned()).await.expect("open default bucket")
    }
}

// The record of the proposal staged for `target`, `None` when nothing is
// eligible.
pub async fn staged(storage: &Storage, target: &str) -> Option<Value> {
    staged_at(storage, &format!("{STAGED_KEY}.{target}")).await
}

async fn staged_at(storage: &Storage, key: &str) -> Option<Value> {
    let raw = storage.state(key).await?;
    let record: Value = serde_json::from_slice(&raw).expect("staged record JSON");
    (record["state"] == "ready").then_some(record)
}

// The record of the proposal staged for `target` in the project scoped as
// `project`.
pub async fn project_staged(storage: &Storage, project: &str, target: &str) -> Option<Value> {
    staged_at(storage, &format!("{project}/{STAGED_KEY}.{target}")).await
}

// One document of the proposal `id`, as the latest run that staged it
// wrote it.
pub async fn staged_document(storage: &Storage, id: &str, name: &str) -> Vec<u8> {
    let prefix = format!("{id}/");
    let suffix = format!("/{name}");
    let (_, latest) = storage
        .list_objects(STAGED_CONTAINER)
        .await
        .into_iter()
        .filter_map(|object| {
            let run = object.strip_prefix(&prefix)?.strip_suffix(&suffix)?;
            Some((run.parse::<u64>().ok()?, object))
        })
        .max()
        .unwrap_or_else(|| panic!("proposal `{id}` holds no `{name}`"));
    storage.object(STAGED_CONTAINER, &latest).await.expect("the listed document")
}

pub async fn container_empty(storage: &Storage, container: &str) -> bool {
    if !storage.blobstore.container_exists(container.to_owned()).await.unwrap_or(false) {
        return true;
    }
    storage.list_objects(container).await.is_empty()
}
