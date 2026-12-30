//! Real engine, local adapter store and hermetic Git for repository-boundary scenarios.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use omnia::{Connect as _, Provides};
use omnia_git::{Client, ConnectOptions};
use omnia_test::host::{Backends, Deployment, Run, Scratch, ScriptedModel, scratch};
use omnia_wasi_blobstore::WasiBlobStore;
use omnia_wasi_keyvalue::WasiKeyValue;
use omnia_wasi_model::WasiModel;
use omnia_wasi_mounts::WasiMounts;
use omnia_wasi_otel::WasiOtel;
use omnia_wasi_vcs::WasiVcs;

#[path = "guest.rs"]
pub mod guest;

// Each suite names the change host its deployments link, so a suite that
// loads `src/main.rs` links the one its production wiring serves.
use crate::change_host::WasiChange;

pub type Bundle = <Backends<ScriptedModel> as Over<Client>>::Bundle;

// Replace only the VCS backend, retaining omnia-test's other type defaults.
pub trait Over<N> {
    type Bundle;
}

impl<M, K, B, D, S, V, G, I, O, C, N> Over<N> for Backends<M, K, B, D, S, V, G, I, O, C> {
    type Bundle = Backends<M, K, B, D, S, V, G, I, O, N>;
}

pub struct Git {
    pub root: Scratch,
}

impl Git {
    pub fn new() -> Self {
        let root = scratch();
        root.write(
            "gitconfig",
            "[user]\n\tname = Emery Test\n\temail = test@emery.invalid\n\
             [init]\n\tdefaultBranch = main\n\
             [commit]\n\tgpgsign = false\n\
             [core]\n\thooksPath = /dev/null\n",
        );
        let wrapper = root.path().join("git");
        fs::write(
            &wrapper,
            "#!/bin/sh\nunset $(git rev-parse --local-env-vars)\n\
             export GIT_CONFIG_GLOBAL=\"${0%/*}/gitconfig\" GIT_CONFIG_NOSYSTEM=1\nexec git \"$@\"\n",
        )
        .expect("writing the git wrapper");
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755))
            .expect("marking the wrapper executable");
        Self { root }
    }

    pub async fn backends(&self) -> Bundle {
        self.backends_over(&self.binary()).await
    }

    // Backends whose git is `binary`, a program that runs this hermetic git.
    pub async fn backends_over(&self, binary: &Path) -> Bundle {
        let client = Client::connect_with(ConnectOptions {
            binary: binary.to_str().expect("scratch path is UTF-8").to_owned(),
            unbounded: false,
            mirrors: None,
            timeout_secs: 600,
            max_output_bytes: 256 << 20,
        })
        .await
        .expect("connecting over the hermetic git");
        Backends::defaults().await.vcs(client).model(ScriptedModel::default())
    }

    pub fn run(&self, at: &Path, args: &[&str]) -> String {
        let output = self.output(at, args);
        assert!(
            output.status.success(),
            "git {args:?} at {}: {}",
            at.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    pub fn output(&self, at: &Path, args: &[&str]) -> Output {
        Command::new(self.binary()).arg("-C").arg(at).args(args).output().expect("running git")
    }

    pub fn binary(&self) -> PathBuf {
        self.root.path().join("git")
    }

    pub fn commit(&self, at: &Path, message: &str) -> String {
        if !at.join(".git").exists() {
            self.run(at, &["init", "--quiet"]);
        }
        self.run(at, &["add", "--all"]);
        self.run(at, &["commit", "--quiet", "--allow-empty", "--message", message]);
        self.run(at, &["rev-parse", "HEAD"])
    }
}

pub fn deployment(project: &Scratch, store: &Scratch, args: &[&str]) -> Deployment {
    Deployment::new()
        .guest("emery", guest::engine_guest())
        .command("emery")
        .mount(project.mount(true))
        .store(store.path())
        .args(args.iter().copied())
}

pub fn stored_name(reference: &str) -> String {
    let (package, version) = reference.split_once('@').expect("a versioned reference");
    format!("{}@{version}.wasm", package.replace(':', "_"))
}

pub async fn emery(deployment: Deployment, backends: &Bundle, model: &ScriptedModel) -> Run {
    deployment
        .captured()
        .run(backends.clone().model(model.clone()), link)
        .await
        .expect("the deployment assembles and the command runs")
}

pub fn link<B>(deployment: &mut omnia::Deployment<B>) -> anyhow::Result<()>
where
    B: Provides<WasiModel>
        + Provides<WasiKeyValue>
        + Provides<WasiBlobStore>
        + Provides<WasiOtel>
        + Provides<WasiVcs>
        + Provides<WasiChange>,
{
    deployment.host::<WasiModel>()?;
    deployment.host::<WasiKeyValue>()?;
    deployment.host::<WasiBlobStore>()?;
    deployment.host::<WasiOtel>()?;
    deployment.host::<WasiVcs>()?;
    deployment.host::<WasiChange>()?;
    deployment.host::<WasiMounts>()?;
    Ok(())
}
