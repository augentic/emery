use std::env;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use tempfile::NamedTempFile;

use crate::delta::Binding;

pub struct Outbox {
    dir: PathBuf,
    _lock: File,
}

impl Outbox {
    pub fn open(thread: &str) -> Result<Self> {
        let root = env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| env::home_dir().map(|p| p.join(".local/state")))
            .context("no user state directory")?;
        ensure!(root.is_absolute(), "user state directory must be absolute");
        let dir = root.join("emery-delta").join(hex::encode(Sha256::digest(thread.as_bytes())));
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir)?;
        let lock =
            File::options().create(true).truncate(false).write(true).open(dir.join("lock"))?;
        lock.try_lock().context("another companion is using this thread's outbox")?;
        Ok(Self { dir, _lock: lock })
    }

    pub fn pending(&self) -> Result<Option<Review>> {
        let path = self.dir.join("pending.json");
        match File::open(&path) {
            Ok(file) => serde_json::from_reader(file).map(Some).with_context(|| {
                format!("unreadable pending review at {}; move it to a private backup before requesting a new review", path.display())
            }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, review: &Review) -> Result<()> {
        let temp = NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer(temp.as_file(), review)?;
        temp.as_file().sync_all()?;
        temp.persist(self.dir.join("pending.json"))?;
        self.sync()
    }

    pub fn clear(&self) -> Result<()> {
        fs::remove_file(self.dir.join("pending.json"))?;
        self.sync()
    }

    fn sync(&self) -> Result<()> {
        #[cfg(unix)]
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
pub struct Review {
    pub external_id: String,
    pub checkout: Binding,
    pub line: String,
    pub exit: u8,
}

impl Review {
    const MAX_LINE: usize = 16 * 1024 * 1024;

    pub fn new(external_id: String, checkout: Binding, exit: u8, text: &str) -> Result<Self> {
        let mut line = serde_json::to_string(&json!({
            "schemaVersion": 1, "sequence": 1,
            "update": {
                "sessionUpdate":"agent_message", "messageId": external_id,
                "content":[{"type":"text","text":text}]
            }
        }))?;
        line.push('\n');
        ensure!(
            line.len() <= Self::MAX_LINE,
            "review exceeds Delta's 16 MiB JSONL record limit; nothing was sent"
        );
        Ok(Self {
            external_id,
            checkout,
            line,
            exit,
        })
    }
}
