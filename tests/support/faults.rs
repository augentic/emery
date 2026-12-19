//! A keyvalue view that injects faults at chosen keys:
//!
//! - failed reads;
//! - rejected or interrupted conditional writes;
//! - two writers held at publication;
//! - a later run's claim in between.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::sync::{Arc, Mutex};

use omnia::futures::FutureExt;
use omnia_wasi_keyvalue::{
    Bucket, Entry, FutureResult, KeyValueClient, Lifetime, Precondition, Revision,
};

// Shared by every run of one provider.
#[derive(Clone, Debug, Default)]
pub struct Faults(Arc<Mutex<Set>>);

#[derive(Debug, Default)]
struct Set {
    reads: BTreeSet<String>,
    writes: BTreeSet<String>,
    interrupt: BTreeSet<String>,
    race: BTreeMap<String, Arc<tokio::sync::Barrier>>,
    after_write: BTreeMap<String, Vec<u8>>,
    after_read: BTreeMap<String, (usize, Vec<u8>)>,
    after_nth_write: BTreeMap<String, Overwrite>,
}

// What replaces another key once a trigger key's conditional writes run
// out.
#[derive(Debug)]
struct Overwrite {
    writes_left: usize,
    key: String,
    record: Vec<u8>,
}

impl Faults {
    // Fail the next conditional write before it reaches storage.
    pub fn interrupt(&self, key: &str) {
        self.0.lock().expect("faults").interrupt.insert(key.to_owned());
    }

    // Hold both writers at publication, after they have read the same version.
    pub fn race(&self, key: &str) {
        self.0
            .lock()
            .expect("faults")
            .race
            .insert(key.to_owned(), Arc::new(tokio::sync::Barrier::new(2)));
    }

    // A read of `key` fails, as an unreachable store does.
    pub fn fail_read(&self, key: &str) {
        self.0.lock().expect("faults").reads.insert(key.to_owned());
    }

    // Every conditional write of `key` is rejected, as when another writer
    // changed the entry first.
    pub fn reject_write(&self, key: &str) {
        self.0.lock().expect("faults").writes.insert(key.to_owned());
    }

    // Once a conditional write of `key` lands, `record` replaces it, as a
    // later run's claim does.
    pub fn after_write(&self, key: &str, record: impl Into<Vec<u8>>) {
        self.0.lock().expect("faults").after_write.insert(key.to_owned(), record.into());
    }

    // Once the `nth` read of `key` answers, `record` replaces it, as a later
    // run's claim does.
    pub fn after_nth_read(&self, key: &str, nth: usize, record: impl Into<Vec<u8>>) {
        assert!(nth > 0, "reads are counted from the first");
        self.0.lock().expect("faults").after_read.insert(key.to_owned(), (nth, record.into()));
    }

    // Once the `nth` conditional write of `trigger` lands, `record`
    // replaces `key`, as another run writing between two steps does.
    pub fn after_nth_write(
        &self, trigger: &str, nth: usize, key: &str, record: impl Into<Vec<u8>>,
    ) {
        assert!(nth > 0, "writes are counted from the first");
        let overwrite = Overwrite {
            writes_left: nth,
            key: key.to_owned(),
            record: record.into(),
        };
        self.0.lock().expect("faults").after_nth_write.insert(trigger.to_owned(), overwrite);
    }

    fn take_after_nth_write(&self, trigger: &str) -> Option<Overwrite> {
        let mut set = self.0.lock().expect("faults");
        let overwrite = set.after_nth_write.get_mut(trigger)?;
        overwrite.writes_left -= 1;
        if overwrite.writes_left > 0 {
            return None;
        }
        set.after_nth_write.remove(trigger)
    }

    fn reads(&self, key: &str) -> bool {
        self.0.lock().expect("faults").reads.contains(key)
    }

    fn writes(&self, key: &str) -> bool {
        self.0.lock().expect("faults").writes.contains(key)
    }

    fn take_after_write(&self, key: &str) -> Option<Vec<u8>> {
        self.0.lock().expect("faults").after_write.remove(key)
    }

    fn take_after_read(&self, key: &str) -> Option<Vec<u8>> {
        let mut set = self.0.lock().expect("faults");
        let (reads_left, _) = set.after_read.get_mut(key)?;
        *reads_left -= 1;
        if *reads_left > 0 {
            return None;
        }
        set.after_read.remove(key).map(|(_, record)| record)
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
        let inner = Arc::clone(&self.inner);
        let faults = self.faults.clone();
        async move {
            let entry = inner.get(key.clone()).await?;
            if let Some(record) = faults.take_after_read(&key) {
                inner.set(key, record, Lifetime::Keep(None), None).await?.expect("unconditional");
            }
            Ok(entry)
        }
        .boxed()
    }

    fn set(
        &self, key: String, value: Vec<u8>, lifetime: Lifetime, when: Option<Precondition>,
    ) -> FutureResult<std::result::Result<Revision, Option<Entry>>> {
        if when.is_some() && self.faults.writes(&key) {
            return async move { Ok(Err(None)) }.boxed();
        }
        let inner = Arc::clone(&self.inner);
        let faults = self.faults.clone();
        async move {
            let conditional = when.is_some();
            if conditional {
                let race = {
                    let mut set = faults.0.lock().expect("faults");
                    if set.interrupt.remove(&key) {
                        anyhow::bail!("interrupted writing `{key}`");
                    }
                    set.race.get(&key).cloned()
                };
                if let Some(barrier) = race {
                    barrier.wait().await;
                    faults.0.lock().expect("faults").race.remove(&key);
                }
            }
            let written = inner.set(key.clone(), value, lifetime, when).await?;
            if conditional
                && written.is_ok()
                && let Some(record) = faults.take_after_write(&key)
            {
                inner
                    .set(key.clone(), record, Lifetime::Keep(None), None)
                    .await?
                    .expect("unconditional");
            }
            if conditional
                && written.is_ok()
                && let Some(Overwrite { key, record, .. }) = faults.take_after_nth_write(&key)
            {
                inner.set(key, record, Lifetime::Keep(None), None).await?.expect("unconditional");
            }
            Ok(written)
        }
        .boxed()
    }

    fn delete(
        &self, key: String, when: Option<Revision>,
    ) -> FutureResult<std::result::Result<(), Option<Entry>>> {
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
