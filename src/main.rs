//! Defines the shipped `emery` runtime binary.
//!
//! Embeds `EMERY_GUEST` with the current directory mounted writable as `.`,
//! adapters loaded from `~/.emery/adapters` or fetched from `augentic.io`
//! with `.` read-only and each target call lent its own working copy,
//! state under `.emery/storage`, version control via host `git`, and model
//! workers and a target adapter's toolchain confined to
//! `.emery/vcs/worktrees`, where every build and verification runs.
//! The model backend is Cursor, or, in a build with the `genai` feature, the
//! one `EMERY_MODEL` names (`genai` by default, or `cursor`).

#[cfg(not(target_arch = "wasm32"))]
#[path = "change.rs"]
pub mod change;

cfg_select! {
    not(target_arch = "wasm32") => {
        use change::WasiChange;
        // `SHELL_ROOT` is the one directory a model worker or a toolchain
        // program is given a shell beneath
        use emery_toolchain_host::{SHELL_ROOT, WasiToolchain};
        use omnia_cursor::{Client as Cursor, ConnectOptions as CursorOptions};
        use omnia_filesystem::{Client as Filesystem, ConnectOptions as FilesystemOptions};
        #[cfg(feature = "genai")]
        use omnia_genai::{Client as Genai, ConnectOptions as GenaiOptions};
        use omnia_git::Client as Git;
        use omnia_wasi_blobstore::WasiBlobStore;
        use omnia_wasi_keyvalue::WasiKeyValue;
        use omnia_wasi_model::WasiModel;
        use omnia_wasi_mounts::WasiMounts;
        use omnia_wasi_otel::{OtelDefault, WasiOtel};
        use omnia_wasi_vcs::WasiVcs;

        const STORAGE_ROOT: &str = ".emery/storage";

        // The model backend the runtime connects, read once at startup.
        enum ModelBackend {
            Cursor,
            #[cfg(feature = "genai")]
            Genai,
        }

        impl ModelBackend {
            #[cfg(feature = "genai")]
            const DEFAULT: Self = Self::Genai;
            #[cfg(not(feature = "genai"))]
            const DEFAULT: Self = Self::Cursor;
            const VAR: &str = "EMERY_MODEL";

            fn from_env() -> omnia::anyhow::Result<Self> {
                match std::env::var(Self::VAR).ok().as_deref() {
                    None | Some("") => Ok(Self::DEFAULT),
                    Some("cursor") => Ok(Self::Cursor),
                    #[cfg(feature = "genai")]
                    Some("genai") => Ok(Self::Genai),
                    #[cfg(not(feature = "genai"))]
                    Some("genai") => omnia::anyhow::bail!(
                        "`{}` names `genai`, which this build lacks: build with `--features genai`",
                        Self::VAR
                    ),
                    Some(other) => omnia::anyhow::bail!(
                        "`{}` names `{other}`, which is no model backend: use `cursor` or `genai`",
                        Self::VAR
                    ),
                }
            }
        }

        fn storage() -> FilesystemOptions {
            FilesystemOptions {
                root: STORAGE_ROOT.into(),
                buckets: vec!["default".into()],
            }
        }

        omnia::runtime!({
            mode: command,
            guests: [{
                // named, so the guest's build path is not kept in the binary
                name: "emery",
                path: env!("EMERY_GUEST"),
                command: true,
                grants: {
                    env: ["EMERY_*", "CURSOR_*", "GENAI_*", "OPENAI_API_KEY", "GIT_BINARY"],
                    // the engine keeps `.emery/`, claims each build's working copy, and
                    // lends it to the target adapter for one call
                    mounts: [{ name: ".", writable: true }],
                    // a source or target repository may be cloned from any host
                    hosts: ["*"],
                    // an adapter is any package the project names
                    guests: ["*"],
                    // an adapter reaches only what the engine does; the engine is
                    // lent no tree, so the host runs no `emery:toolchain` program
                    // for it
                    interfaces: [
                        "wasi:cli", "wasi:clocks", "wasi:random", "wasi:filesystem",
                        "wasi:io", "omnia:otel", "omnia:keyvalue", "omnia:blobstore",
                        "omnia:vcs", "omnia:plugins", "omnia:model", "omnia:mounts",
                        "emery:adapter", "emery:change", "emery:toolchain",
                    ],
                },
            }],
            plugins: {
                store: "~/.emery/adapters",
                registries: include_str!("wasm-pkg.toml"),
                grants: {
                    // the tree an adapter reads lies beneath the project; a target call
                    // writes only the working copy the engine lends it
                    mounts: ["."],
                    // a target adapter's worker grant names the hosts its toolchain reaches
                    hosts: ["*"],
                    // `emery:toolchain` runs a program only in a build's or a
                    // verification's lend
                    interfaces: [
                        "wasi:cli", "wasi:clocks", "wasi:random", "wasi:filesystem",
                        "wasi:io", "omnia:otel", "omnia:model", "emery:adapter",
                        "emery:toolchain",
                    ],
                },
            },
            mounts: [{ name: ".", path: ".", writable: true }],
            env: {
                inherit: [
                    "EMERY_*", "CURSOR_*", "GENAI_*", "OPENAI_API_KEY", "GIT_BINARY", "RUST_LOG",
                ],
            },
            hosts: {
                WasiOtel: OtelDefault,
                WasiModel: match ModelBackend::from_env()? {
                    ModelBackend::Cursor => Cursor(CursorOptions {
                        shell_roots: vec![SHELL_ROOT.into()],
                        ..CursorOptions::load_env()?
                    }),
                    #[cfg(feature = "genai")]
                    ModelBackend::Genai => Genai(GenaiOptions {
                        shell_roots: vec![SHELL_ROOT.into()],
                        ..GenaiOptions::load_env()?
                    }),
                },
                WasiKeyValue: Filesystem(storage()),
                WasiBlobStore: Filesystem(storage()),
                WasiChange: Filesystem(storage()),
                WasiMounts: WasiMounts,
                WasiToolchain: WasiToolchain,
                WasiVcs: Git,
            },
        });
    }
    _ => {
        // Host-only; empty so the workspace wasm32 lint pass compiles this binary.
        fn main() {}
    }
}
