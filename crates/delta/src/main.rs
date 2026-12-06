//! Records an explicitly requested amendment review in an existing Delta thread.

#[cfg(not(target_arch = "wasm32"))]
mod companion;
#[cfg(not(target_arch = "wasm32"))]
mod delta;
#[cfg(not(target_arch = "wasm32"))]
mod outbox;

#[cfg(not(target_arch = "wasm32"))]
#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<std::process::ExitCode> {
    companion::run().await
}

#[cfg(target_arch = "wasm32")]
fn main() {}
