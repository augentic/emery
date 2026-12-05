//! A keyvalue view that fails the reads, or rejects the conditional deletes, of chosen keys.

use std::collections::BTreeSet;
use std::fmt::Debug;
use std::sync::{Arc, Mutex};

use omnia::futures::FutureExt;
use omnia_wasi_keyvalue::{
    Bucket, Entry, FutureResult, KeyValueClient, Lifetime, Precondition, Revision,
};

// The keys whose reads fail and whose conditional deletes another writer
// wins, shared by every run of one provider.
#[derive(Clone, Debug, Default)]
pub struct Faults(Arc<Mutex<Set>>);

#[derive(Debug, Default)]
struct Set {
    reads: BTreeSet<String>,
    deletes: BTreeSet<String>,
}

impl Faults {
    // A read of `key` fails, as an unreachable store does.
    pub fn fail_read(&self, key: &str) {
        self.0.lock().expect("faults").reads.insert(key.to_owned());
    }

    // A delete of `key` conditional on a revision is rejected, as when
    // another writer changed the entry first.
    pub fn reject_delete(&self, key: &str) {
        self.0.lock().expect("faults").deletes.insert(key.to_owned());
    }

    fn reads(&self, key: &str) -> bool {
        self.0.lock().expect("faults").reads.contains(key)
    }

    fn deletes(&self, key: &str) -> bool {
        self.0.lock().expect("faults").deletes.contains(key)
    }
}

#[derive(Clone, Debug)]
pub struct FaultyKeyValue<K> {
    faults: Faults,
    inner: K,
}

impl<K> FaultyKeyValue<K> {
    pub const fn new(faults: Faults, inner: K) -> Self {
        Self { faults, inner }
    }
}

impl<K: KeyValueClient + Clone + Debug + Send + Sync + 'static> KeyValueClient
    for FaultyKeyValue<K>
{
    fn open_bucket(&self, identifier: String) -> FutureResult<Arc<dyn Bucket>> {
        let inner = self.inner.clone();
        let faults = self.faults.clone();
        async move {
            let bucket = inner.open_bucket(identifier).await?;
            Ok(Arc::new(FaultyBucket {
                faults,
                inner: bucket,
            }) as Arc<dyn Bucket>)
        }
        .boxed()
    }
}

#[derive(Debug)]
struct FaultyBucket {
    faults: Faults,
    inner: Arc<dyn Bucket>,
}

impl Bucket for FaultyBucket {
    fn get(&self, key: String) -> FutureResult<Option<Entry>> {
        if self.faults.reads(&key) {
            return async move { Err(anyhow::anyhow!("the store is unreachable reading `{key}`")) }
                .boxed();
        }
        self.inner.get(key)
    }

    fn set(
        &self, key: String, value: Vec<u8>, lifetime: Lifetime, when: Option<Precondition>,
    ) -> FutureResult<std::result::Result<Revision, Option<Entry>>> {
        self.inner.set(key, value, lifetime, when)
    }

    fn delete(
        &self, key: String, when: Option<Revision>,
    ) -> FutureResult<std::result::Result<(), Option<Entry>>> {
        if when.is_some() && self.faults.deletes(&key) {
            return async move { Ok(Err(None)) }.boxed();
        }
        self.inner.delete(key, when)
    }

    fn exists(&self, key: String) -> FutureResult<bool> {
        self.inner.exists(key)
    }

    fn keys(&self) -> FutureResult<Vec<String>> {
        self.inner.keys()
    }

    fn increment(
        &self, key: String, delta: i64, ttl: Option<std::time::Duration>,
    ) -> FutureResult<i64> {
        self.inner.increment(key, delta, ttl)
    }
}
