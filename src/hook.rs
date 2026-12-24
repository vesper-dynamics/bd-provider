//! Test-only duplex hook for deterministic in-process provider replay.
//! Compiled only when the `test-hook` feature is explicitly enabled.
use anyhow::Result;
use std::{future::Future, pin::Pin, sync::OnceLock};
use tokio::io::DuplexStream;

/// Future driving the synthetic server half of a duplex stream.
pub type ServerFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

/// Factory invoked before opening a loopback TCP socket in tests.
pub type Connector = fn(u16) -> Result<Option<(DuplexStream, ServerFuture)>>;

static HOOK: OnceLock<Connector> = OnceLock::new();

/// Register the process-wide duplex replay connector for tests.
pub fn install(connector: Connector) {
    let _ = HOOK.set(connector);
}

pub(crate) fn connect(port: u16) -> Result<Option<(DuplexStream, ServerFuture)>> {
    match HOOK.get() {
        Some(factory) => factory(port),
        None => Ok(None),
    }
}
