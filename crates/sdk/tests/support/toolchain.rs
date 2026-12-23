//! A stand-in for the host's `emery:toolchain` runner that runs nothing and echoes each command.
//!
//! A program named [`DENIED`] is refused as the host refuses a call it does
//! not admit. Any other answers an exit whose code is its argument count,
//! whose stdout is the command as JSON, and whose stderr is [`ECHOED`], so a
//! suite reads back exactly what the SDK sent and how it decoded the answer.

use std::marker::PhantomData;

use emery_toolchain_host::runner::{self, Command, Error, Exit};
use omnia::wasmtime::component::{Accessor, HasData, Linker};
use omnia::{Backends, Host, StoreCtx};
use serde_json::json;

/// The program the stand-in refuses, as `denied`.
pub const DENIED: &str = "denied";

/// The stderr of every exit the stand-in answers.
pub const ECHOED: &str = "echoed";

pub struct EchoToolchain;

struct Data<B>(PhantomData<fn() -> B>);

struct View;

impl<B: Backends> HasData for Data<B> {
    type Data<'a> = View;
}

impl runner::Host for View {}

impl<B: Backends> Host<B> for EchoToolchain {
    fn packages() -> &'static [&'static str] {
        &["emery:toolchain"]
    }

    fn add_to_linker(linker: &mut Linker<StoreCtx<B>>) -> omnia::anyhow::Result<()> {
        Ok(runner::add_to_linker::<_, Data<B>>(linker, |_| View)?)
    }
}

impl<B: Backends> runner::HostWithStore<StoreCtx<B>> for Data<B> {
    fn run(
        _: &Accessor<StoreCtx<B>, Self>, command: Command,
    ) -> impl Future<Output = Result<Exit, Error>> {
        std::future::ready(echo(&command))
    }
}

fn echo(command: &Command) -> Result<Exit, Error> {
    if command.program == DENIED {
        return Err(Error::Denied("the call is lent no working copy".to_owned()));
    }
    let echoed = json!({
        "program": command.program,
        "args": command.args,
        "timeout-ms": command.timeout_ms,
        "grant": {
            "egress": command.grant.egress,
            "read": command.grant.read,
            "env": command.grant.env,
        },
    });
    Ok(Exit {
        code: Some(i32::try_from(command.args.len()).unwrap_or(i32::MAX)),
        stdout: echoed.to_string(),
        stderr: ECHOED.to_owned(),
        truncated: false,
    })
}
