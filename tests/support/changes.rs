//! Runs the change store and authoring probes with the shipped host grants and local storage.

use emery_change_github::{Github, HeaderValue, Transport};
use emery_change_host::Handle;
use emery_change_host::store::{Access, Failure};
use omnia::futures::future::BoxFuture;
use omnia::{HostCtx, ManifestSource, Provides};
use omnia_filesystem::Client;
use omnia_test::host::{Backends, Deployment, ScriptedModel};
use omnia_wasi_blobstore::BlobStoreClient;
use omnia_wasi_keyvalue::KeyValueClient;
use serde_json::{Value, json};
use test_programs::{RUNTIME_AUTHOR, RUNTIME_STORE};

use super::production::change::{self, ChangeClient, WasiChange};
use super::{Roots, assert_ok, production};

#[path = "faults.rs"]
#[expect(
    dead_code,
    reason = "the store and build scenarios need only the read failure, write interruption and race"
)]
pub mod faults;
use faults::{Faults, FaultyKeyValue};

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

pub struct Changes {
    pub roots: Roots,
    pub faults: Faults,
    pub storage: Client,
}

impl Changes {
    pub fn new() -> Self {
        let roots = Roots::new();
        let storage = Client::open(roots.project.path().join(".emery/storage")).unwrap();
        Self {
            roots,
            storage,
            faults: Faults::default(),
        }
    }

    fn deployment(&self, guest: &str, operations: &Value, adapter: bool) -> Deployment {
        let mut manifest = production::manifest().into_manifest().unwrap();
        manifest.guests[0].source = omnia_test::host::precompiled(guest).unwrap();
        if adapter {
            manifest.guests[0].grants = manifest.plugins.as_ref().unwrap().grants.clone();
        }
        Deployment::from(ManifestSource::Inline(manifest))
            .mount(self.roots.project.mount(true))
            .store(self.roots.store.path())
            .args([operations.to_string()])
    }

    pub async fn adapter(&self) {
        let error = self
            .deployment(RUNTIME_STORE, &json!([]), true)
            .captured()
            .run(self.roots.backends().await, <production::Hooks as omnia::Wiring<_>>::link)
            .await
            .expect_err("adapter grants refuse the import");
        assert!(format!("{error:#}").contains("emery:change"), "{error:#}");
    }

    // Both edits must reach publication before either wins.
    pub async fn race(&self, id: u64, version: &Value, first: &Value, second: &Value) -> Value {
        self.faults.race(&format!("change.{id}"));
        let update = |request: &Value| Box::pin(self.run(json!([{"Update":[id,version,request]}])));
        let (a, b) = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            tokio::join!(update(first), update(second))
        })
        .await
        .expect("both writers reached publication");
        let conflict = json!({"Err":"Conflict"});
        let (mut winner, loser, request) =
            if a[0] == conflict { (b, a, second) } else { (a, b, first) };
        assert_eq!(loser[0], conflict);
        assert_eq!(&winner[0]["Ok"]["entry"]["request"], request);
        winner[0].take()
    }

    pub async fn run(&self, operations: Value) -> Value {
        self.probe(RUNTIME_STORE, operations, &ScriptedModel::default()).await
    }

    // Authoring runs over this storage, the model answering each turn in order.
    pub async fn author(&self, operations: Value, model: &ScriptedModel) -> Value {
        self.probe(RUNTIME_AUTHOR, operations, model).await
    }

    async fn probe(&self, guest: &str, operations: Value, model: &ScriptedModel) -> Value {
        let keys = FaultyKeyValue::new(self.faults.clone(), self.storage.clone());
        let backends = self
            .roots
            .backends()
            .await
            .keyvalue(keys)
            .blobstore(self.storage.clone())
            .model(model.clone());
        let run = self
            .deployment(guest, &operations, false)
            .captured()
            .run(backends, <production::Hooks as omnia::Wiring<_>>::link)
            .await
            .unwrap();
        assert_ok(&run);
        serde_json::from_str(&run.stdout).expect("probe response")
    }
}
