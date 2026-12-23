//! Native host of `emery:toolchain`: a target adapter's commands, run in the
//! working copy lent to its call.
//!
//! [`WasiToolchain`] admits a call no wider than a model completion admits
//! its worker, then runs the program in the same kernel sandbox:
//!
//! - The call's one lent preopen must be `workspace`, at or beneath
//!   [`SHELL_ROOT`] of the project mount, so only a build or a verification
//!   runs. An init is lent under another name.
//! - The grant the call states keeps a worker grant's shape, and its egress
//!   is covered by the adapter's own grants.
//! - The sandbox denies credential stores and reserved variables, and the
//!   program inherits nothing of the host beyond the sandbox's defaults.
//! - Where the kernel sandbox is unavailable, no program runs.

#![cfg(not(target_arch = "wasm32"))]

mod admit;

mod bindings {
    #![allow(missing_docs, reason = "generated bindings include undocumented helpers")]

    omnia::wasmtime::component::bindgen!({
        path: "../../wit/toolchain",
        world: "emery:toolchain/imports",
        wasmtime_crate: ::omnia::wasmtime,
    });
}

use std::marker::PhantomData;
use std::os::fd::AsFd as _;
use std::sync::Arc;

pub use bindings::emery::toolchain::runner;
use omnia::wasmtime::component::{Accessor, HasData, Linker, ResourceTable};
use omnia::{Backends, Connect, Grants, Host, HostCtx, NoOptions, StoreCtx};
use omnia_sandbox::{Access, Denied, Lend, Options, Sandbox, TimedOut};
use runner::{Command, Error, Exit};

const LEND: &str = "workspace";

/// The directory beneath the project a lent working copy must stand in.
///
/// A model's worker gets a shell beneath the same directory.
pub const SHELL_ROOT: &str = ".emery/vcs/worktrees";

// The standing mount the shell root is resolved beneath.
const PROJECT: &str = ".";

// The pinned Cursor and GenAI backends keep their INHERIT and REFUSED
// lists private. Reserve both sets without inheriting their values.
const REFUSED: &[&str] = &[
    "SHELL",
    "USER",
    "LOGNAME",
    "CURSOR_WEBSITE_URL",
    "CURSOR_DATA_DIR",
    "CURSOR_RIPGREP_PATH",
    "CURSOR_TREE_SITTER_VENDOR_DIR",
    "CURSOR_SDK_BRIDGE_LOG",
    "CURSOR_SDK_BRIDGE_DEBUG_STARTUP",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "CURSOR_API_KEY",
    "CURSOR_BACKEND_URL",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "GROQ_API_KEY",
    "XAI_API_KEY",
    "DEEPSEEK_API_KEY",
    "COHERE_API_KEY",
    "MISTRAL_API_KEY",
    "OLLAMA_API_KEY",
    "GITHUB_TOKEN",
];

// The longest a program may run.
const MAX_TIMEOUT_MS: u32 = 60 * 60 * 1000;

// The most of each stream that comes back, from its end.
const TAIL_BYTES: usize = 64 * 1024;

/// The native host for `emery:toolchain/runner`.
///
/// It holds no backend: each call is admitted from the calling store's own
/// mounts and grants, and connects its sandbox afresh.
#[derive(Clone, Copy, Debug, Default)]
pub struct WasiToolchain;

impl Connect for WasiToolchain {
    type ConnectOptions = NoOptions;

    fn connect_with(_options: NoOptions) -> impl Future<Output = omnia::anyhow::Result<Self>> {
        std::future::ready(Ok(Self))
    }
}

// The runner reads the store directly. This empty view lets `runtime!` wire
// it as a host without borrowing any backend state.
impl HasData for WasiToolchain {
    type Data<'a> = ();
}

impl HostCtx for WasiToolchain {
    type Borrow<'a> = &'a Self;

    fn view<'a>(_host: &'a Self, _table: &'a mut ResourceTable, _grants: &'a Arc<Grants>) {}
}

struct ToolchainData<B>(PhantomData<fn() -> B>);

struct View<'a, B>(&'a mut StoreCtx<B>);

impl<B: Backends> HasData for ToolchainData<B> {
    type Data<'a> = View<'a, B>;
}

impl<B: Backends> Host<B> for WasiToolchain {
    fn packages() -> &'static [&'static str] {
        &["emery:toolchain"]
    }

    fn add_to_linker(linker: &mut Linker<StoreCtx<B>>) -> omnia::anyhow::Result<()> {
        Ok(runner::add_to_linker::<_, ToolchainData<B>>(linker, |store| View(store))?)
    }
}

impl<B: Send> runner::Host for View<'_, B> {}

impl<B: Backends> runner::HostWithStore<StoreCtx<B>> for ToolchainData<B> {
    async fn run(accessor: &Accessor<StoreCtx<B>, Self>, command: Command) -> Result<Exit, Error> {
        let (reach, grants) = accessor.with(|mut access| {
            let store = &mut *access.get().0;
            (store.mounts(), store.grants())
        });

        // the command's own shape, then the lend it may run in
        let timeout = admit::timeout(command.timeout_ms)?;
        let grant = admit::grant(command.grant, &grants)?;
        let mount = admit::lend(&reach)?;
        let project = reach
            .entries()
            .iter()
            .find(|mount| !mount.is_lent() && mount.name == PROJECT)
            .ok_or_else(|| Error::Denied("the caller reaches no project mount".to_owned()))?;

        // the sandbox a model's worker runs in, over the lent tree
        let sandbox = Sandbox::connect(Options {
            shell_roots: vec![project.host_path.join(SHELL_ROOT)],
            inherit: &[],
            refused: REFUSED,
        })
        .await
        .map_err(|error| Error::Unavailable(format!("{error:#}")))?;
        let lent = Lend {
            dir: mount.dir.as_fd(),
            writable: mount.writable(),
        };
        require_shell(sandbox.access(Some(lent)).await.map_err(|error| other(&error))?)?;
        let session = sandbox.prepare(Some(lent), &grant).await.map_err(|error| {
            error
                .downcast_ref::<Denied>()
                .map_or_else(|| other(&error), |denied| Error::Denied(format!("grant: {denied}")))
        })?;
        require_shell(session.access())?;

        // one run, held to its timeout
        let mut process = session.command(&command.program).map_err(|error| other(&error))?;
        process.args(&command.args);
        let output = process.output(timeout).await.map_err(|error| {
            error
                .downcast_ref::<TimedOut>()
                .map_or_else(|| other(&error), |timed_out| Error::TimedOut(timed_out.to_string()))
        })?;

        let (stdout, cut_out) = tail(&output.stdout);
        let (stderr, cut_err) = tail(&output.stderr);
        let code = output.status.code();
        tracing::info!(program = %command.program, ?code, "ran a toolchain program");
        Ok(Exit {
            code,
            stdout,
            stderr,
            truncated: cut_out || cut_err,
        })
    }
}

// A directory can move between classifying the lend and preparing the session.
fn require_shell(access: Access) -> Result<(), Error> {
    if access != Access::Shell {
        return Err(Error::Denied(format!(
            "the lent `{LEND}` is not beneath the project's `{SHELL_ROOT}`"
        )));
    }
    Ok(())
}

fn other(error: &omnia::anyhow::Error) -> Error {
    Error::Other(format!("{error:#}"))
}

// Replacement characters can expand invalid UTF-8 beyond the byte limit.
fn tail(bytes: &[u8]) -> (String, bool) {
    let start = bytes.len().saturating_sub(TAIL_BYTES);
    let text = String::from_utf8_lossy(&bytes[start..]);
    if text.len() > TAIL_BYTES {
        let offset = text.ceil_char_boundary(text.len() - TAIL_BYTES);
        return (text[offset..].to_owned(), true);
    }
    (text.into_owned(), start > 0)
}
